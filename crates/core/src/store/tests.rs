use super::*;
use crate::openers::OpenerSettings;
use crate::settings::LibraryAppSettings;

#[test]
fn store_persists_entries_curation_folders_progress_and_rejects_invalid()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(LibraryStore::open("").is_err());
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;

    let sample = dir.path().join("architecture-guide.md");
    fs::write(&sample, "# Architecture\n\nReusable local library store.\n")?;
    let entry = store.register_file(&sample, Some("Architecture Guide"), Some("Tempext Press"))?;
    assert!(store.set_favorite(&entry.book_id, Some(true))?);
    assert_eq!(
        store.mutate_tag(&entry.book_id, "rust", false)?,
        vec!["rust"]
    );
    assert_eq!(
        store.mutate_collection(&entry.book_id, "Engineering", false)?,
        vec!["Engineering"]
    );

    let saved = SavedItemState {
        book_id: entry.book_id.clone(),
        current_page: 2,
        total_pages: 5,
        progress_anchor: Some("cfi:/6/2".to_string()),
        skin_id: "atelier-folio".to_string(),
        bookmark_count: 1,
        highlight_count: 2,
        app_state: serde_json::json!({ "font_scale": 1.1 }),
        updated_epoch_secs: 1_700_000_000,
    };
    store.save_item_state(&saved)?;
    assert_eq!(store.load_item_state(&entry.book_id), Some(saved.clone()));

    let watch_dir = tempfile::tempdir()?;
    assert!(store.register_local_folder(watch_dir.path())?);
    assert!(!store.register_local_folder(watch_dir.path())?);
    assert!(
        store
            .register_local_folder(&dir.path().join("missing"))
            .is_err()
    );

    let summary = store.summary()?;
    assert_eq!(summary.item_count, 1);
    assert_eq!(summary.total_bookmarks, 1);
    assert_eq!(summary.total_highlights, 2);

    let mut insights = store.load_insights()?;
    insights.record_activity(1_700_000_000, 12, 3_000, true);
    store.save_insights(&insights)?;
    assert_eq!(store.load_insights()?.books_completed, 1);

    // Exercise remaining public methods & direct Err witnesses for every Result helper.
    assert!(!LibraryStore::default_root_dir().as_os_str().is_empty());
    assert_eq!(store.root_dir(), dir.path());
    store.upsert_entry(entry.clone())?;
    assert_eq!(store.list_entries()?.len(), 1);
    assert!(!store.list_sync_sources()?.is_empty());
    let sideloaded = store.sideload_file(&sample)?;
    assert!(sideloaded.is_file());
    assert!(!store.scan_directory(dir.path(), 3)?.is_empty());

    let missing_id = ItemId::from_bytes(b"missing-item");
    assert!(matches!(
        store.register_file(&dir.path().join("nope.md"), None, None),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.set_favorite(&missing_id, Some(true)),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.mutate_tag(&missing_id, "", false),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.mutate_collection(&missing_id, "", false),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.sideload_file(&dir.path().join("nope.md")),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.scan_directory(&dir.path().join("nope-dir"), 2),
        Err(LibraryError::InvalidInput { .. })
    ));

    let corrupt = dir.path().join("corrupt.json");
    fs::write(&corrupt, "{bad json")?;
    assert!(matches!(
        read_json_or_default::<BTreeMap<String, LibraryEntry>>(&corrupt),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        write_json_atomic(&dir.path().join("no-such-parent").join("x.json"), &1u32),
        Err(LibraryError::Storage { .. })
    ));

    let broken_store = LibraryStore {
        root_dir: dir.path().join("no-such-root"),
        write_lock: Arc::new(Mutex::new(())),
    };
    assert!(matches!(
        broken_store.lock_write("test_missing_root"),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        broken_store.save_item_state(&saved),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        broken_store.upsert_entry(entry.clone()),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        broken_store.save_insights(&insights),
        Err(LibraryError::Storage { .. })
    ));
    assert_eq!(store.settings_path(), dir.path().join("settings.json"));
    assert_eq!(store.app_settings_path(), dir.path().join("settings.toml"));
    assert_eq!(
        resolve_default_root_dir(Some("/custom/lib"), Some("/r"), Some("/xdg"), Some("/home")),
        PathBuf::from("/custom/lib")
    );
    assert_eq!(
        resolve_default_root_dir(
            Some("  "),
            Some("/custom/reader"),
            Some("/xdg"),
            Some("/home")
        ),
        PathBuf::from("/custom/reader")
    );
    assert_eq!(
        resolve_default_root_dir(None, None, Some("/var/xdg-data"), Some("/home")),
        PathBuf::from("/var/xdg-data/ga-library")
    );
    assert_eq!(
        resolve_default_root_dir(None, None, Some(" "), Some("/home/example")),
        PathBuf::from("/home/example/.local/share/ga-library")
    );
    assert_eq!(
        resolve_default_root_dir(None, None, None, None),
        PathBuf::from(".ga-library")
    );
    let ro_missing = dir.path().join("readonly-missing-root");
    let ro_store = LibraryStore::open_readonly(&ro_missing)?;
    assert!(!ro_missing.exists(), "open_readonly must not create root");
    assert!(ro_store.list_entries()?.is_empty());
    assert_eq!(ro_store.list_sync_sources()?.len(), 1);
    assert!(
        !ro_missing.exists(),
        "read-only queries must not create root"
    );
    assert!(matches!(
        LibraryStore::open_readonly(""),
        Err(LibraryError::InvalidInput { .. })
    ));
    let ro_file = dir.path().join("readonly-file");
    fs::write(&ro_file, "x")?;
    assert!(matches!(
        LibraryStore::open_readonly(&ro_file),
        Err(LibraryError::Storage { .. })
    ));
    let mut app_cfg = store.load_app_settings()?;
    app_cfg.typography.font_size_pt = 15.0;
    store.save_app_settings(&app_cfg)?;
    assert!((store.load_app_settings()?.typography.font_size_pt - 15.0).abs() < 0.01);
    assert!(matches!(
        broken_store.save_opener_settings(&OpenerSettings::default()),
        Err(LibraryError::Storage { .. })
    ));
    let file_backed_root = dir.path().join("not-a-directory");
    fs::write(&file_backed_root, "file")?;
    let file_store = LibraryStore {
        root_dir: file_backed_root,
        write_lock: Arc::new(Mutex::new(())),
    };
    assert!(matches!(
        file_store.save_app_settings(&LibraryAppSettings::default()),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        file_store.save_app_settings_unlocked(&LibraryAppSettings::default()),
        Err(LibraryError::Storage { .. })
    ));
    let corrupt_root = dir.path().join("corrupt-store");
    let corrupt_store = LibraryStore::open(&corrupt_root)?;
    fs::write(corrupt_root.join("library.json"), "{bad")?;
    fs::write(corrupt_root.join("sync.json"), "{bad")?;
    fs::write(corrupt_root.join("insights.json"), "{bad")?;
    fs::write(corrupt_store.settings_path(), "{bad")?;
    assert!(matches!(
        corrupt_store.load_opener_settings(),
        Err(LibraryError::Format { .. })
    ));
    fs::write(corrupt_store.app_settings_path(), "appearance = [bad")?;
    assert!(matches!(
        corrupt_store.load_app_settings(),
        Err(LibraryError::Format { .. })
    ));
    // Saving opener settings when settings.toml is corrupt must fail BEFORE mutating settings.json.
    let valid_json_before = serde_json::to_string_pretty(&OpenerSettings::default())?;
    fs::write(corrupt_store.settings_path(), &valid_json_before)?;
    let mut updated_openers = OpenerSettings::default();
    updated_openers.set_app_for_type(crate::openers::PrimaryDocumentType::Pdf, "Preview")?;
    assert!(matches!(
        corrupt_store.save_opener_settings(&updated_openers),
        Err(LibraryError::Format { .. })
    ));
    assert_eq!(
        fs::read_to_string(corrupt_store.settings_path())?,
        valid_json_before,
        "corrupt settings.toml must not leave settings.json partially overwritten"
    );
    assert!(matches!(
        corrupt_store.list_entries(),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        corrupt_store.list_sync_sources(),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        corrupt_store.load_insights(),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}

#[test]
fn store_update_metadata_and_remove_entry_clean_sidecars_and_reject_invalid()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::annotations::{AnnotationInput, AnnotationKind};
    use crate::retrieval::RetrievalEngine;

    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path().join("lib"))?;
    let doc_a = dir.path().join("alpha.md");
    let doc_b = dir.path().join("beta.md");
    fs::write(&doc_a, "# Alpha\n\nPrimary research notes.\n")?;
    fs::write(&doc_b, "# Beta\n\nSecondary essay.\n")?;

    let entry_a = store.register_file(&doc_a, Some("Alpha Draft"), Some("Author One"))?;
    let entry_b = store.register_file(&doc_b, Some("Beta Draft"), Some("Author Two"))?;

    // Prefix resolution and metadata patching.
    let prefix = &entry_a.book_id.as_str()[..16];
    assert_eq!(store.resolve_entry_id(prefix)?, entry_a.book_id);
    assert_eq!(
        store.resolve_entry_id(&entry_a.provenance.source_blake3[..12])?,
        entry_a.book_id
    );

    let patched = store.update_metadata(
        &entry_a.book_id,
        &LibraryMetadataPatch {
            title: Some("Alpha Revised".to_string()),
            authors: Some(vec!["Ada Lovelace".to_string(), "Grace Hopper".to_string()]),
            lc_section: Some("Q".to_string()),
            call_number: None,
            favorite: Some(true),
            add_tags: vec!["science".to_string(), "archive".to_string()],
            remove_tags: Vec::new(),
            add_collections: vec!["Core".to_string()],
            remove_collections: Vec::new(),
        },
    )?;
    assert_eq!(patched.title, "Alpha Revised");
    assert_eq!(patched.authors, vec!["Ada Lovelace", "Grace Hopper"]);
    assert_eq!(patched.lc_section.as_deref(), Some("Q"));
    assert!(
        patched
            .call_number
            .as_deref()
            .is_some_and(|c| c.starts_with('Q'))
    );
    assert!(patched.favorite);
    assert!(patched.tags.contains(&"science".to_string()));
    assert!(patched.collections.contains(&"Core".to_string()));

    let pruned_meta = store.update_metadata(
        &entry_a.book_id,
        &LibraryMetadataPatch {
            call_number: Some("QA76.9".to_string()),
            remove_tags: vec!["archive".to_string()],
            remove_collections: vec!["Core".to_string()],
            ..LibraryMetadataPatch::default()
        },
    )?;
    assert_eq!(pruned_meta.call_number.as_deref(), Some("QA76.9"));
    assert!(!pruned_meta.tags.contains(&"archive".to_string()));
    assert!(pruned_meta.collections.is_empty());

    // Populate progress, Reading Bag, annotation, and retrieval index before removing entry_a.
    store.save_item_state(&SavedItemState {
        book_id: entry_a.book_id.clone(),
        current_page: 1,
        total_pages: 4,
        progress_anchor: None,
        skin_id: "atelier-folio".to_string(),
        bookmark_count: 0,
        highlight_count: 1,
        app_state: serde_json::Value::Null,
        updated_epoch_secs: 1_700_000_010,
    })?;
    let _bag = store.add_to_reading_bag(None, entry_a.book_id.as_str())?;
    let _ann = store.add_annotation(AnnotationInput {
        item_id: entry_a.book_id.as_str().to_string(),
        kind: AnnotationKind::Note,
        note: Some("Remove me with the parent item.".to_string()),
        ..AnnotationInput::default()
    })?;
    let engine_before = RetrievalEngine::open_synced(&store)?;
    assert_eq!(engine_before.stats().cas_documents, 2);

    let report = store.remove_entry(&entry_a.book_id)?;
    assert!(report.removed);
    assert!(report.progress_removed);
    assert_eq!(report.bags_updated, 1);
    assert_eq!(report.annotations_removed, 1);
    assert!(report.retrieval_synced);
    assert!(
        doc_a.is_file(),
        "removing catalog entry must keep source file on disk"
    );
    assert!(store.load_item_state(&entry_a.book_id).is_none());
    assert!(store.load_reading_bag(None)?.item_ids.is_empty());
    assert!(store.list_annotations(&Default::default())?.is_empty());
    assert_eq!(store.list_entries()?.len(), 1);
    assert_eq!(store.list_entries()?[0].book_id, entry_b.book_id);

    let engine_after = RetrievalEngine::open_synced(&store)?;
    assert_eq!(engine_after.stats().cas_documents, 1);

    // Idempotent second removal returns removed == false.
    let second = store.remove_entry(&entry_a.book_id)?;
    assert!(!second.removed);

    // Direct typed negative-path witnesses for resolve_entry_id, update_metadata, apply_metadata_patch, remove_entry.
    assert!(matches!(
        store.resolve_entry_id(""),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        store.resolve_entry_id("blake3:doesnotexist"),
        Err(LibraryError::InvalidInput { .. })
    ));
    let doc_c = dir.path().join("gamma.md");
    fs::write(&doc_c, "# Gamma\n\nAnother item.\n")?;
    let _entry_c = store.register_file(&doc_c, Some("Gamma"), None)?;
    assert!(matches!(
        store.resolve_entry_id("blake3:"),
        Err(LibraryError::InvalidInput { .. })
    ));

    let missing_id = ItemId::from_bytes(b"absent-id");
    assert!(matches!(
        store.update_metadata(&missing_id, &LibraryMetadataPatch::default()),
        Err(LibraryError::InvalidInput { .. })
    ));
    let mut scratch_entry = entry_b.clone();
    assert!(matches!(
        mutations::apply_metadata_patch(
            &mut scratch_entry,
            &LibraryMetadataPatch {
                title: Some("   ".to_string()),
                ..LibraryMetadataPatch::default()
            }
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        mutations::apply_metadata_patch(
            &mut scratch_entry,
            &LibraryMetadataPatch {
                lc_section: Some("999".to_string()),
                ..LibraryMetadataPatch::default()
            }
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        mutations::apply_metadata_patch(
            &mut scratch_entry,
            &LibraryMetadataPatch {
                call_number: Some("   ".to_string()),
                ..LibraryMetadataPatch::default()
            }
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    let corrupt_dir = dir.path().join("corrupt-rm");
    let corrupt_store = LibraryStore::open(&corrupt_dir)?;
    fs::write(corrupt_dir.join("library.json"), "{bad")?;
    assert!(matches!(
        corrupt_store.remove_entry(&entry_b.book_id),
        Err(LibraryError::Format { .. })
    ));

    // Direct negative-path witnesses for prepare_entry_from_file and register_files_batch.
    assert!(matches!(
        prepare_entry_from_file(&dir.path().join("does-not-exist.md"), None, None),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        prepare_entry_from_file(dir.path(), None, None),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(corrupt_store.register_files_batch(&[])?.is_empty());
    assert!(
        corrupt_store
            .register_files_batch(&[dir.path().join("does-not-exist.md")])?
            .is_empty()
    );
    assert!(matches!(
        corrupt_store.register_files_batch(&[doc_c]),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}

#[test]
fn store_serializes_concurrent_catalog_sync_annotation_and_bag_writes()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use crate::annotations::{AnnotationFilter, AnnotationInput, AnnotationKind};

    let dir = tempfile::tempdir()?;
    let root = dir.path().join("lib");
    let store = Arc::new(LibraryStore::open(&root)?);

    let seed_doc = dir.path().join("seed.md");
    fs::write(
        &seed_doc,
        "# Seed\n\nShared document for concurrent edits.\n",
    )?;
    let seed = store.register_file(&seed_doc, Some("Seed"), Some("Tempext"))?;

    let mut drop_files = Vec::new();
    for idx in 0..8usize {
        let p = dir.path().join(format!("doc-{idx}.md"));
        fs::write(&p, format!("# Doc {idx}\n\nUnique payload number {idx}.\n"))?;
        drop_files.push(p);
    }
    let mut extra_dirs = Vec::new();
    for idx in 0..6usize {
        let d = dir.path().join(format!("folder-{idx}"));
        fs::create_dir_all(&d)?;
        extra_dirs.push(d);
    }

    // 1. Concurrent mutations across shared Arc<LibraryStore> and separate LibraryStore::open handles:
    //    catalog register_file + mutate_tag, annotations add_annotation, reading_bag add, sync.json register_local_folder.
    let worker_count = 8usize;
    let barrier = Arc::new(Barrier::new(worker_count));
    let mut handles = Vec::new();
    for (worker, drop_file) in drop_files.iter().enumerate() {
        let shared = Arc::clone(&store);
        let root_clone = root.clone();
        let seed_id = seed.book_id.clone();
        let file_path = drop_file.clone();
        let folder_path = extra_dirs.get(worker).cloned();
        let gate = Arc::clone(&barrier);
        handles.push(thread::spawn(move || -> Result<(), String> {
            // Mix shared Arc handle (even workers) with independent LibraryStore::open (odd workers)
            // to prove both in-process and cross-handle serialization.
            let handle = if worker % 2 == 0 {
                (*shared).clone()
            } else {
                LibraryStore::open(&root_clone).map_err(|e| format!("open({worker}): {e}"))?
            };
            gate.wait();
            let added = handle
                .register_file(&file_path, None, None)
                .map_err(|e| format!("register_file({worker}): {e}"))?;
            for round in 0..4usize {
                handle
                    .mutate_tag(&seed_id, &format!("tag-w{worker}-r{round}"), false)
                    .map_err(|e| format!("mutate_tag({worker},{round}): {e}"))?;
                handle
                    .add_annotation(AnnotationInput {
                        item_id: seed_id.as_str().to_string(),
                        kind: AnnotationKind::Note,
                        note: Some(format!("note-w{worker}-r{round}")),
                        ..AnnotationInput::default()
                    })
                    .map_err(|e| format!("add_annotation({worker},{round}): {e}"))?;
            }
            handle
                .add_to_reading_bag(None, added.book_id.as_str())
                .map_err(|e| format!("add_to_reading_bag({worker}): {e}"))?;
            if let Some(folder) = folder_path {
                handle
                    .register_local_folder(&folder)
                    .map_err(|e| format!("register_local_folder({worker}): {e}"))?;
            }
            Ok(())
        }));
    }

    for handle in handles {
        let res = handle
            .join()
            .map_err(|_| io::Error::other("worker thread panicked"))?;
        res.map_err(io::Error::other)?;
    }

    // Every catalog entry, tag, annotation, reading-bag item, and sync folder must survive intact.
    let entries = store.list_entries()?;
    assert_eq!(entries.len(), 1 + worker_count);
    let refreshed_seed = entries
        .iter()
        .find(|e| e.book_id == seed.book_id)
        .ok_or("seed entry missing after concurrent writes")?;
    assert_eq!(refreshed_seed.tags.len(), worker_count * 4);

    let annotations = store.list_annotations(&AnnotationFilter::default())?;
    assert_eq!(annotations.len(), worker_count * 4);

    let bag = store.load_reading_bag(None)?;
    assert_eq!(bag.item_ids.len(), worker_count);

    let sources = store.list_sync_sources()?;
    // 1 managed books dir + 6 registered local folders.
    assert_eq!(sources.len(), 1 + extra_dirs.len());
    Ok(())
}
