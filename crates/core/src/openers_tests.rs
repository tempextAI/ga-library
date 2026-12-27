use std::path::Path;

use super::macos::build_macos_launch_spec_with_sources;
use super::*;
use crate::store::LibraryStore;

#[test]
fn opener_settings_defaults_to_ga_reader_and_persists_per_primary_type()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path())?;

    // Fresh store returns zero-config defaults with ga-reader for every primary type.
    let mut settings = store.load_opener_settings()?;
    assert_eq!(settings.default_app, DEFAULT_OPENER_APP);
    for doc_type in PrimaryDocumentType::ALL {
        assert_eq!(settings.app_for_type(doc_type), DEFAULT_OPENER_APP);
    }
    assert_eq!(settings.app_for_format(MediaFormat::Epub), "ga-reader");
    assert_eq!(settings.app_for_format(MediaFormat::Pdf), "ga-reader");
    assert_eq!(settings.app_for_format(MediaFormat::Okf), "ga-reader");
    assert_eq!(settings.app_for_format(MediaFormat::Cbz), "ga-reader");
    assert_eq!(settings.app_for_format(MediaFormat::Audiobook), "ga-reader");
    assert_eq!(settings.app_for_format(MediaFormat::Html), "ga-reader");

    // Customize per primary document type and verify persistence round-trip.
    settings.set_app_for_type(PrimaryDocumentType::Pdf, "Preview")?;
    settings.set_app_for_type(PrimaryDocumentType::Markdown, "Obsidian")?;
    settings.set_app_for_type(PrimaryDocumentType::Document, SYSTEM_DEFAULT_OPENER)?;
    store.save_opener_settings(&settings)?;

    let reloaded = store.load_opener_settings()?;
    assert_eq!(reloaded.app_for_format(MediaFormat::Epub), "ga-reader");
    assert_eq!(reloaded.app_for_format(MediaFormat::Pdf), "Preview");
    assert_eq!(
        reloaded.app_for_format(MediaFormat::ObsidianNote),
        "Obsidian"
    );
    assert_eq!(reloaded.app_for_format(MediaFormat::Docx), "system");

    let spec_ebook = reloaded.build_launch_spec(MediaFormat::Epub, Path::new("/tmp/sample.epub"));
    assert_eq!(spec_ebook.doc_type, PrimaryDocumentType::Ebook);
    assert_eq!(spec_ebook.configured_app, "ga-reader");
    #[cfg(target_os = "macos")]
    {
        if spec_ebook.program == "open" {
            assert_eq!(spec_ebook.args.len(), 6);
            assert_eq!(spec_ebook.args[0], "-n");
            assert_eq!(spec_ebook.args[1], "-a");
            assert!(
                spec_ebook.args[2] == "ga-reader" || spec_ebook.args[2].ends_with("ga-reader.app"),
                "unexpected ga-reader target: {}",
                spec_ebook.args[2]
            );
            assert_eq!(spec_ebook.args[3], "--args");
            assert_eq!(spec_ebook.args[4], "gui");
            assert_eq!(spec_ebook.args[5], "/tmp/sample.epub");
        } else {
            assert!(
                spec_ebook.program.ends_with("ga-reader"),
                "unexpected direct ga-reader program: {}",
                spec_ebook.program
            );
            assert_eq!(spec_ebook.args, vec!["gui", "/tmp/sample.epub"]);
        }
        let spec_preview =
            reloaded.build_launch_spec(MediaFormat::Pdf, Path::new("/tmp/paper.pdf"));
        assert_eq!(spec_preview.program, "open");
        assert_eq!(spec_preview.args, vec!["-a", "Preview", "/tmp/paper.pdf"]);
        let spec_sys = reloaded.build_launch_spec(MediaFormat::Docx, Path::new("/tmp/draft.docx"));
        assert_eq!(spec_sys.program, "open");
        assert_eq!(spec_sys.args, vec!["/tmp/draft.docx"]);

        let mut bundle_settings = OpenerSettings::default();
        bundle_settings
            .set_app_for_type(PrimaryDocumentType::Pdf, "/tmp/Genesis-Apps/ga-reader.app")?;
        let spec_bundle =
            bundle_settings.build_launch_spec(MediaFormat::Pdf, Path::new("/tmp/doc.pdf"));
        assert_eq!(spec_bundle.program, "open");
        assert_eq!(
            spec_bundle.args,
            vec![
                "-n",
                "-a",
                "/tmp/Genesis-Apps/ga-reader.app",
                "--args",
                "gui",
                "/tmp/doc.pdf"
            ]
        );
    }

    // Negative controls: direct witnesses for validate_app_name and setters.
    assert!(matches!(
        validate_app_name("   ".to_string(), "test.app"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        validate_app_name("bad\napp".to_string(), "test.app"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        settings.set_app_for_type(PrimaryDocumentType::Pdf, "   "),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        settings.set_default_app("bad\0app"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert_eq!(
        PrimaryDocumentType::from_media_format(MediaFormat::Epub),
        PrimaryDocumentType::Ebook
    );
    assert!(!PrimaryDocumentType::Pdf.extensions_summary().is_empty());
    assert_eq!(
        PrimaryDocumentType::parse_name("epub"),
        Some(PrimaryDocumentType::Ebook)
    );
    assert_eq!(
        PrimaryDocumentType::parse_name("magazines"),
        Some(PrimaryDocumentType::Pdf)
    );
    assert_eq!(PrimaryDocumentType::parse_name("nope"), None);

    // Cycle, default_app, normalize & reset semantics.
    let mut cycled = OpenerSettings::default();
    assert_eq!(
        cycled.cycle_app_for_type(PrimaryDocumentType::Pdf),
        "Preview"
    );
    assert_eq!(
        cycled.cycle_app_for_type(PrimaryDocumentType::Pdf),
        "Obsidian"
    );
    cycled.reset_type(PrimaryDocumentType::Pdf);
    assert_eq!(cycled.app_for_type(PrimaryDocumentType::Pdf), "ga-reader");
    cycled.set_default_app("Preview")?;
    cycled.primary_apps.clear();
    cycled.normalize();
    assert_eq!(cycled.app_for_type(PrimaryDocumentType::Ebook), "Preview");
    cycled.reset_all();
    assert_eq!(cycled.default_app, DEFAULT_OPENER_APP);
    assert_eq!(cycled.app_for_type(PrimaryDocumentType::Ebook), "ga-reader");
    Ok(())
}

#[test]
fn macos_four_tier_bundle_resolution_enforces_precedence_and_fallbacks()
-> Result<(), Box<dyn std::error::Error>> {
    // Positive and negative controls for bundle IDs, env keys, and canonical root.
    assert!(is_valid_bundle_id(GA_READER_BUNDLE_ID));
    assert!(is_valid_bundle_id("com.tempext.genesis.quiet-notes"));
    assert!(!is_valid_bundle_id(""));
    assert!(!is_valid_bundle_id("ga-reader"));
    assert!(!is_valid_bundle_id(".com.tempext.bad"));
    assert!(!is_valid_bundle_id("com.tempext.bad."));
    assert!(!is_valid_bundle_id("com.tempext..bad"));
    assert!(!is_valid_bundle_id("com.tempext.bad\" || true"));
    assert!(!is_valid_bundle_id("com/tempext.bad"));

    assert_eq!(
        known_macos_bundle_id("ga-reader"),
        Some(GA_READER_BUNDLE_ID)
    );
    assert_eq!(
        known_macos_bundle_id("GA-LIBRARY"),
        Some(GA_LIBRARY_BUNDLE_ID)
    );
    assert_eq!(
        known_macos_bundle_id("Genesis Quiet Notes"),
        Some(QUIET_NOTES_BUNDLE_ID)
    );
    assert_eq!(
        known_macos_bundle_id("com.example.custom-reader"),
        Some("com.example.custom-reader")
    );
    assert_eq!(known_macos_bundle_id("Preview"), None);
    assert_eq!(known_macos_bundle_id("/tmp/ga-reader.app"), None);
    assert_eq!(known_macos_bundle_id("ga-reader.app"), None);

    assert_eq!(
        macos_app_env_keys("ga-reader"),
        vec!["GA_READER_APP", "GENESIS_APP_GA_READER"]
    );
    assert_eq!(
        macos_app_env_keys("ga-library"),
        vec!["GA_LIBRARY_APP", "GENESIS_APP_GA_LIBRARY"]
    );
    assert_eq!(
        macos_app_env_keys("Genesis Quiet Notes"),
        vec!["GENESIS_APP_GENESIS_QUIET_NOTES"]
    );
    assert!(macos_app_env_keys("---").is_empty());

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let custom_apps = tmp.path().join("custom-genesis-apps");
    let default_apps = home.join(DEFAULT_GENESIS_APPS_DIR_NAME);
    let user_legacy_apps = home.join("Applications");
    let sys_legacy_apps = tmp.path().join("sys-Applications");
    let override_bundle = tmp.path().join("override/ga-reader.app");
    let override_bin = tmp.path().join("override/ga-reader-bin");
    let ls_preferred = custom_apps.join("ga-reader.app");
    let ls_legacy = sys_legacy_apps.join("ga-reader.app");
    let user_legacy_bundle = user_legacy_apps.join("ga-reader.app");
    let quiet_notes_bundle = default_apps.join("Genesis Quiet Notes.app");
    let local_bin = home.join(".local/bin/ga-reader");

    std::fs::create_dir_all(&override_bundle)?;
    std::fs::write(&override_bin, b"#!/bin/sh\n")?;
    std::fs::create_dir_all(&ls_preferred)?;
    std::fs::create_dir_all(&ls_legacy)?;
    std::fs::create_dir_all(&user_legacy_bundle)?;
    std::fs::create_dir_all(&quiet_notes_bundle)?;
    if let Some(parent) = local_bin.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&local_bin, b"#!/bin/sh\n")?;

    assert_eq!(
        default_genesis_apps_dir_from(Some(&custom_apps), Some(&home)),
        Some(custom_apps.clone())
    );
    assert_eq!(
        default_genesis_apps_dir_from(Some(Path::new("")), Some(&home)),
        Some(default_apps.clone())
    );
    assert_eq!(default_genesis_apps_dir_from(None, None), None);

    // Blank app name returns None.
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "   ",
            None,
            |_| vec![ls_preferred.clone()],
            Some(&custom_apps),
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        None
    );

    // Tier 1: explicit env override wins over LaunchServices, GENESIS_APPS_DIR, and fallbacks.
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "ga-reader",
            Some(&override_bundle),
            |_| vec![ls_preferred.clone()],
            Some(&custom_apps),
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        Some(override_bundle.clone())
    );

    // Tier 1 negative control: explicit override set to missing path fails closed.
    let missing_override = tmp.path().join("does-not-exist.app");
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "ga-reader",
            Some(&missing_override),
            |_| vec![ls_preferred.clone()],
            Some(&custom_apps),
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        None
    );

    // Tier 2: LaunchServices CFBundleIdentifier prefers $GENESIS_APPS_DIR over legacy copies.
    let mut queried_id = String::new();
    let ls_hit = resolve_macos_app_bundle_with_sources(
        "ga-reader",
        None,
        |id| {
            queried_id = id.to_string();
            vec![ls_legacy.clone(), ls_preferred.clone()]
        },
        Some(&custom_apps),
        Some(&home),
        &[sys_legacy_apps.as_path()],
    );
    assert_eq!(queried_id, GA_READER_BUNDLE_ID);
    assert_eq!(ls_hit, Some(ls_preferred.clone()));

    // Tier 3: ${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}/<App>.app wins over legacy roots.
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "ga-reader",
            None,
            |_| Vec::new(),
            Some(&custom_apps),
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        Some(ls_preferred.clone())
    );
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "Genesis Quiet Notes",
            None,
            |_| Vec::new(),
            None,
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        Some(quiet_notes_bundle.clone())
    );

    // Tier 4: migration fallback resolves ~/Applications before /Applications when Tier 1-3 miss.
    let empty_apps_dir = tmp.path().join("empty-apps-dir");
    std::fs::create_dir_all(&empty_apps_dir)?;
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "ga-reader",
            None,
            |_| Vec::new(),
            Some(&empty_apps_dir),
            Some(&home),
            &[sys_legacy_apps.as_path()],
        ),
        Some(user_legacy_bundle.clone())
    );
    let empty_home = tmp.path().join("empty-home");
    std::fs::create_dir_all(&empty_home)?;
    assert_eq!(
        resolve_macos_app_bundle_with_sources(
            "ga-reader",
            None,
            |_| Vec::new(),
            Some(&empty_apps_dir),
            Some(&empty_home),
            &[sys_legacy_apps.as_path()],
        ),
        Some(ls_legacy.clone())
    );

    // Launch spec behavior across all tiers and fallbacks.
    let spec_bin_override = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Pdf,
        "ga-reader".to_string(),
        "/tmp/book.pdf".to_string(),
        Some(&override_bin),
        |_| Vec::new(),
        Some(&custom_apps),
        Some(&home),
        &[sys_legacy_apps.as_path()],
    );
    assert_eq!(
        spec_bin_override.program,
        override_bin.display().to_string()
    );
    assert_eq!(spec_bin_override.args, vec!["gui", "/tmp/book.pdf"]);

    let spec_fleet_bundle = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Ebook,
        "ga-reader".to_string(),
        "/tmp/book.epub".to_string(),
        None,
        |_| Vec::new(),
        Some(&custom_apps),
        Some(&home),
        &[sys_legacy_apps.as_path()],
    );
    assert_eq!(spec_fleet_bundle.program, "open");
    assert_eq!(
        spec_fleet_bundle.args,
        vec![
            "-n",
            "-a",
            &ls_preferred.display().to_string(),
            "--args",
            "gui",
            "/tmp/book.epub"
        ]
    );

    let spec_quiet_notes = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Markdown,
        "Genesis Quiet Notes".to_string(),
        "/tmp/note.md".to_string(),
        None,
        |_| Vec::new(),
        None,
        Some(&home),
        &[sys_legacy_apps.as_path()],
    );
    assert_eq!(spec_quiet_notes.program, "open");
    assert_eq!(
        spec_quiet_notes.args,
        vec![
            "-a",
            &quiet_notes_bundle.display().to_string(),
            "/tmp/note.md"
        ]
    );

    // Direct ~/.local/bin/ga-reader fallback activates only when Tiers 1-4 all miss.
    let empty_sys = tmp.path().join("empty-sys");
    std::fs::create_dir_all(&empty_sys)?;
    let bin_only_home = tmp.path().join("bin-only-home");
    let bin_only_reader = bin_only_home.join(".local/bin/ga-reader");
    if let Some(parent) = bin_only_reader.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&bin_only_reader, b"#!/bin/sh\n")?;
    let spec_local_bin = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Pdf,
        "ga-reader".to_string(),
        "/tmp/paper.pdf".to_string(),
        None,
        |_| Vec::new(),
        Some(&empty_apps_dir),
        Some(&bin_only_home),
        &[empty_sys.as_path()],
    );
    assert_eq!(
        spec_local_bin.program,
        bin_only_reader.display().to_string()
    );
    assert_eq!(spec_local_bin.args, vec!["gui", "/tmp/paper.pdf"]);

    // Missing explicit override fails closed onto the requested path rather than silently falling back.
    let spec_missing_override = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Pdf,
        "ga-reader".to_string(),
        "/tmp/paper.pdf".to_string(),
        Some(&missing_override),
        |_| Vec::new(),
        Some(&empty_apps_dir),
        Some(&bin_only_home),
        &[empty_sys.as_path()],
    );
    assert_eq!(spec_missing_override.program, "open");
    assert_eq!(
        spec_missing_override.args,
        vec![
            "-n",
            "-a",
            &missing_override.display().to_string(),
            "--args",
            "gui",
            "/tmp/paper.pdf"
        ]
    );

    // Non-fleet macOS app name falls through to `open -a <Name>`.
    let spec_preview = build_macos_launch_spec_with_sources(
        PrimaryDocumentType::Pdf,
        "Preview".to_string(),
        "/tmp/paper.pdf".to_string(),
        None,
        |_| Vec::new(),
        Some(&empty_apps_dir),
        Some(&empty_home),
        &[empty_sys.as_path()],
    );
    assert_eq!(spec_preview.program, "open");
    assert_eq!(spec_preview.args, vec!["-a", "Preview", "/tmp/paper.pdf"]);

    // Negative controls on live helpers: invalid bundle ID returns empty, empty name returns None.
    assert!(lookup_launch_services_bundles("bad\"id").is_empty());
    assert_eq!(resolve_macos_app_bundle("   "), None);
    Ok(())
}
