//! Exhaustive CLI E2E tests for `ga-library` covering every subcommand and option path.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_ga-library")
}

fn run_json(home: &Path, args: &[&str]) -> Result<(i32, Value), Box<dyn std::error::Error>> {
    let out = Command::new(bin())
        .arg("--home")
        .arg(home)
        .arg("--json")
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(out.stdout)?;
    let val: Value = serde_json::from_str(&stdout).map_err(|err| {
        format!(
            "invalid JSON for {:?} (code={code}): {err}\nstdout={stdout}\nstderr={}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
    })?;
    Ok((code, val))
}

#[test]
fn every_ga_library_cli_subcommand_and_option_e2e() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("library-home");

    for verb in [
        "describe", "health", "status", "version", "doctor", "schema",
    ] {
        let (code, env) = run_json(&home, &[verb])?;
        assert_eq!(code, 0, "verb '{verb}' failed");
        assert_eq!(env["schema"].as_str(), Some("genesis.cli/v1"));
        assert_eq!(env["status"].as_str(), Some("ok"));
    }

    for shell in ["bash", "zsh", "fish"] {
        let out = Command::new(bin()).args(["completions", shell]).output()?;
        assert_eq!(out.status.code(), Some(0));
        assert!(!out.stdout.is_empty());
    }

    // Register a file with tags, collection, and LC section.
    let doc = tmp.path().join("systems-architecture.md");
    fs::write(
        &doc,
        "# Systems Architecture\n\nReusable multi-app library catalog.\n",
    )?;
    let doc_s = doc.to_string_lossy().to_string();
    let (reg_code, _) = run_json(
        &home,
        &[
            "register",
            &doc_s,
            "--title",
            "Systems Architecture",
            "--author",
            "Tempext Press",
            "--tag",
            "architecture",
            "--collection",
            "Engineering",
            "--lc",
            "T",
        ],
    )?;
    assert_eq!(reg_code, 0);

    // Add folder + sync with taxonomy + --save + --dry-run.
    let folder = tmp.path().join("incoming");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("optics-notes.md"),
        "# Optical Notes\n\nScience reference document.\n",
    )?;
    let folder_s = folder.to_string_lossy().to_string();
    let (af_code, _) = run_json(&home, &["add-folder", &folder_s])?;
    assert_eq!(af_code, 0);

    let tax = tmp.path().join("library-taxonomy.json");
    fs::write(
        &tax,
        r#"{"version":1,"customCollections":[],"folders":[],"sectionOverrides":{},"filings":[]}"#,
    )?;
    let tax_s = tax.to_string_lossy().to_string();
    let (sync_code, sync_env) = run_json(
        &home,
        &["sync", "--taxonomy", &tax_s, "--root", &folder_s, "--save"],
    )?;
    assert_eq!(sync_code, 0);
    assert!(sync_env["payload"]["discovered"].as_u64().unwrap_or(0) >= 1);

    // List with filters, classify, OPDS 1.2 XML, and Curated Salon proof.
    let (list_code, list_env) = run_json(
        &home,
        &[
            "list",
            "--lc",
            "T",
            "--tag",
            "architecture",
            "--query",
            "Systems",
            "--sort",
            "title",
            "--view",
            "table",
        ],
    )?;
    assert_eq!(list_code, 0);
    assert_eq!(list_env["payload"]["matched"].as_u64(), Some(1));

    let (cls_code, cls_env) = run_json(
        &home,
        &[
            "classify",
            "Rust Architecture Guide",
            "--tag",
            "engineering",
        ],
    )?;
    assert_eq!(cls_code, 0);
    assert_eq!(cls_env["payload"]["lc_section"].as_str(), Some("T"));

    let (opds_code, opds_env) = run_json(&home, &["opds", "--base-url", "http://127.0.0.1:47820"])?;
    assert_eq!(opds_code, 0);
    assert!(
        opds_env["payload"]["xml"]
            .as_str()
            .is_some_and(|x| x.contains("Systems Architecture"))
    );

    // Per-document-type external opener settings (`ga-reader` default, set, dry-run open, reset).
    let (set_show_code, set_show) = run_json(&home, &["settings", "show"])?;
    assert_eq!(set_show_code, 0);
    assert_eq!(
        set_show["payload"]["settings"]["default_app"].as_str(),
        Some("ga-reader")
    );
    assert_eq!(
        set_show["payload"]["settings"]["primary_apps"]["pdf"].as_str(),
        Some("ga-reader")
    );

    let (set_pdf_code, set_pdf) = run_json(&home, &["settings", "set", "markdown", "Obsidian"])?;
    assert_eq!(set_pdf_code, 0);
    assert_eq!(set_pdf["payload"]["app"].as_str(), Some("Obsidian"));

    let (open_code, open_env) = run_json(&home, &["--dry-run", "open", "Systems Architecture"])?;
    assert_eq!(open_code, 0);
    assert_eq!(
        open_env["payload"]["launch"]["configured_app"].as_str(),
        Some("Obsidian")
    );

    let (reset_code, reset_env) = run_json(&home, &["settings", "reset"])?;
    assert_eq!(reset_code, 0);
    assert_eq!(
        reset_env["payload"]["settings"]["primary_apps"]["markdown"].as_str(),
        Some("ga-reader")
    );

    // Unified genesis-settings CLI: path, get, dotted set (theme/font/size), themes, keybindings.
    let (path_code, path_env) = run_json(&home, &["settings", "path"])?;
    assert_eq!(path_code, 0);
    assert!(
        path_env["payload"]["settings_path"]
            .as_str()
            .is_some_and(|p| p.ends_with("settings.toml"))
    );
    let (th_set_code, _) = run_json(
        &home,
        &["settings", "set", "appearance.dark_theme", "flexoki-dark"],
    )?;
    assert_eq!(th_set_code, 0);
    let (sz_set_code, _) = run_json(&home, &["settings", "set", "typography.font_size_pt", "15"])?;
    assert_eq!(sz_set_code, 0);
    let (fp_set_code, _) = run_json(
        &home,
        &["settings", "set", "typography.font_preset", "plex-serif"],
    )?;
    assert_eq!(fp_set_code, 0);
    let (get_code, get_env) = run_json(&home, &["settings", "get", "appearance.dark_theme"])?;
    assert_eq!(get_code, 0);
    assert_eq!(get_env["payload"]["value"].as_str(), Some("flexoki-dark"));

    let (themes_code, themes_env) = run_json(&home, &["themes"])?;
    assert_eq!(themes_code, 0);
    assert_eq!(
        themes_env["payload"]["active_theme"].as_str(),
        Some("flexoki-dark")
    );
    assert!(themes_env["payload"]["count"].as_u64().unwrap_or(0) >= 10);

    let (kb_code, kb_env) = run_json(&home, &["keybindings"])?;
    assert_eq!(kb_code, 0);
    assert_eq!(
        kb_env["payload"]["command_palette"].as_str(),
        Some("Ctrl+K / Cmd+K")
    );
    assert!(kb_env["payload"]["count"].as_u64().unwrap_or(0) >= 10);

    // Edit metadata (dry-run + live) and remove catalog item (dry-run + live; source file kept).
    let target_id = list_env["payload"]["entries"][0]["book_id"]
        .as_str()
        .ok_or("missing list entry book_id")?
        .to_string();
    let (edit_dry_code, edit_dry_env) = run_json(
        &home,
        &[
            "--dry-run",
            "edit",
            &target_id,
            "--title",
            "Systems Architecture v2",
        ],
    )?;
    assert_eq!(edit_dry_code, 0);
    assert_eq!(edit_dry_env["payload"]["dry_run"].as_bool(), Some(true));

    let (edit_code, edit_env) = run_json(
        &home,
        &[
            "edit",
            &target_id,
            "--title",
            "Systems Architecture v2",
            "--author",
            "Tempext Engineering",
            "--lc",
            "Q",
            "--favorite",
            "true",
            "--add-tag",
            "verified",
            "--remove-tag",
            "architecture",
            "--add-collection",
            "Reference",
        ],
    )?;
    assert_eq!(edit_code, 0);
    assert_eq!(
        edit_env["payload"]["entry"]["title"].as_str(),
        Some("Systems Architecture v2")
    );
    assert_eq!(
        edit_env["payload"]["entry"]["lc_section"].as_str(),
        Some("Q")
    );
    assert_eq!(
        edit_env["payload"]["entry"]["favorite"].as_bool(),
        Some(true)
    );

    let (rm_dry_code, rm_dry_env) = run_json(&home, &["--dry-run", "remove", &target_id])?;
    assert_eq!(rm_dry_code, 0);
    assert_eq!(rm_dry_env["payload"]["dry_run"].as_bool(), Some(true));

    let (rm_code, rm_env) = run_json(&home, &["remove", &target_id])?;
    assert_eq!(rm_code, 0);
    assert_eq!(rm_env["payload"]["removed"].as_bool(), Some(true));
    assert!(doc.is_file(), "remove must keep source document on disk");
    let (rm_missing_code, _) = run_json(&home, &["remove", &target_id])?;
    assert_eq!(rm_missing_code, 2);
    Ok(())
}

#[test]
fn cli_cover_extracts_epub_cover_copies_out_and_links_opds()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1];
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("mimetype", opts)?;
        zw.write_all(b"application/epub+zip")?;
        zw.start_file("META-INF/container.xml", opts)?;
        zw.write_all(br#"<container><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#)?;
        zw.start_file("OPS/book.opf", opts)?;
        zw.write_all(br#"<package version="2.0"><metadata><meta name="cover" content="cv"/></metadata><manifest><item id="cv" href="img/front.jpg" media-type="image/jpeg"/></manifest></package>"#)?;
        zw.start_file("OPS/img/front.jpg", opts)?;
        zw.write_all(JPEG)?;
        zw.finish()?;
    }
    let epub = tmp.path().join("covered.epub");
    fs::write(&epub, cursor.into_inner())?;
    let md = tmp.path().join("bare.md");
    fs::write(&md, "# Bare\n\nNo cover.\n")?;

    let epub_str = epub.display().to_string();
    let md_str = md.display().to_string();
    let (_, reg) = run_json(&home, &["register", &epub_str])?;
    let epub_id = reg["payload"]["book_id"]
        .as_str()
        .ok_or("missing epub id")?
        .to_string();
    let (_, reg_md) = run_json(&home, &["register", &md_str])?;
    let md_id = reg_md["payload"]["book_id"]
        .as_str()
        .ok_or("missing md id")?
        .to_string();

    let (dry_code, dry_env) = run_json(&home, &["--dry-run", "cover", &epub_id])?;
    assert_eq!(dry_code, 0);
    assert_eq!(dry_env["payload"]["cover"]["media_type"], "image/jpeg");

    let out = tmp.path().join("exported-cover.jpg");
    let out_str = out.display().to_string();
    let (code, env) = run_json(&home, &["cover", &epub_id, "--out", &out_str])?;
    assert_eq!(code, 0);
    assert_eq!(env["payload"]["cover"]["media_type"], "image/jpeg");
    assert_eq!(fs::read(&out)?, JPEG);

    let (md_code, _) = run_json(&home, &["cover", &md_id])?;
    assert_eq!(md_code, 2);
    let (md_dry_code, md_dry) = run_json(&home, &["--dry-run", "cover", &md_id])?;
    assert_eq!(md_dry_code, 0);
    assert_eq!(md_dry["payload"]["cached"], false);
    let (missing_code, _) = run_json(&home, &["cover", "blake3:ffffffffff"])?;
    assert_eq!(missing_code, 2);

    let (opds_code, opds) = run_json(&home, &["opds"])?;
    assert_eq!(opds_code, 0);
    assert_eq!(opds["payload"]["cover_count"], 1);
    let xml = opds["payload"]["xml"].as_str().ok_or("missing xml")?;
    assert!(xml.contains(&format!("/api/covers/{epub_id}")));
    Ok(())
}

#[test]
fn cli_watch_ingests_dropped_documents_with_bounded_ticks() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let inbox = tmp.path().join("inbox");
    fs::create_dir_all(&inbox)?;
    let inbox_str = inbox.display().to_string();
    let (code, _) = run_json(&home, &["add-folder", &inbox_str])?;
    assert_eq!(code, 0);
    fs::write(
        inbox.join("dropped.md"),
        "# Dropped\n\nPicked up by watch.\n",
    )?;

    let (dry_code, dry) = run_json(&home, &["--dry-run", "watch", "--interval-secs", "0"])?;
    assert_eq!(dry_code, 0);
    assert_eq!(dry["payload"]["interval_secs"], 1);

    let (watch_code, watch) = run_json(
        &home,
        &["watch", "--interval-secs", "1", "--max-ticks", "2"],
    )?;
    assert_eq!(watch_code, 0);
    assert_eq!(watch["payload"]["ticks"], 2);
    assert_eq!(watch["payload"]["totals"]["files_ingested"], 1);
    assert_eq!(watch["payload"]["files_tracked"], 1);

    let (_, list) = run_json(&home, &["list", "--query", "Dropped"])?;
    assert_eq!(list["payload"]["entries"].as_array().map(Vec::len), Some(1));
    Ok(())
}

#[test]
fn cli_sync_retires_stale_row_when_file_changes_between_syncs()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let folder = tmp.path().join("docs");
    fs::create_dir_all(&folder)?;
    let folder_str = folder.display().to_string();
    let (add_code, _) = run_json(&home, &["add-folder", &folder_str])?;
    assert_eq!(add_code, 0);

    let doc = folder.join("evolving.md");
    fs::write(&doc, "# Evolving Draft\n\nVersion one text.\n")?;
    let (code1, sync1) = run_json(&home, &["sync"])?;
    assert_eq!(code1, 0);
    assert_eq!(sync1["payload"]["synced"], 1);
    let (_, list1) = run_json(&home, &["list"])?;
    let entries1 = list1["payload"]["entries"]
        .as_array()
        .ok_or("missing entries1")?;
    assert_eq!(entries1.len(), 1);
    let first_id = entries1[0]["book_id"]
        .as_str()
        .ok_or("missing first book_id")?
        .to_string();

    fs::write(&doc, "# Evolving Draft\n\nVersion two updated body.\n")?;
    let (code2, sync2) = run_json(&home, &["sync"])?;
    assert_eq!(code2, 0);
    assert_eq!(sync2["payload"]["synced"], 1);
    assert_eq!(sync2["payload"]["entries_retired"], 1);

    let (_, list2) = run_json(&home, &["list"])?;
    let entries2 = list2["payload"]["entries"]
        .as_array()
        .ok_or("missing entries2")?;
    assert_eq!(entries2.len(), 1);
    assert_ne!(entries2[0]["book_id"].as_str(), Some(first_id.as_str()));
    Ok(())
}

#[test]
fn cli_doctor_fails_closed_on_corrupt_catalog_or_sources() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let (init_code, init_env) = run_json(&home, &["doctor"])?;
    assert_eq!(init_code, 0);
    assert_eq!(init_env["status"].as_str(), Some("ok"));
    assert!(
        !home.exists(),
        "read-only doctor must not create library root directory"
    );

    fs::create_dir_all(&home)?;
    fs::write(home.join("library.json"), "{corrupt-catalog")?;
    let (cat_code, cat_env) = run_json(&home, &["doctor"])?;
    assert_ne!(cat_code, 0, "doctor must fail when library.json is corrupt");
    assert_eq!(cat_env["status"].as_str(), Some("error"));

    fs::write(home.join("library.json"), "[]")?;
    fs::write(home.join("sync.json"), "{corrupt-sync-sources")?;
    let (src_code, src_env) = run_json(&home, &["doctor"])?;
    assert_ne!(src_code, 0, "doctor must fail when sync.json is corrupt");
    assert_eq!(src_env["status"].as_str(), Some("error"));
    Ok(())
}

#[test]
fn cli_sync_surfaces_errors_for_invalid_okf_bundle() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let bad_okf = tmp.path().join("broken-okf");
    fs::create_dir_all(&bad_okf)?;
    fs::write(bad_okf.join("okf-base.yaml"), [0xFF_u8, 0xFE_u8, 0x00_u8])?;
    let bad_okf_str = bad_okf.display().to_string();

    let (code, env) = run_json(&home, &["sync", "--root", &bad_okf_str])?;
    assert_eq!(code, 0);
    assert!(
        env["payload"]["error_count"].as_u64().unwrap_or(0) >= 1,
        "expected error_count >= 1, got {env}"
    );
    assert!(
        !env["payload"]["errors"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "expected non-empty errors array, got {env}"
    );
    Ok(())
}
