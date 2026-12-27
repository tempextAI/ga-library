use super::*;

struct TestError(String);

impl std::fmt::Debug for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::fmt::Display> From<E> for TestError {
    fn from(err: E) -> Self {
        Self(err.to_string())
    }
}

#[test]
fn watch_tick_catches_up_is_idempotent_and_detects_new_and_changed_files() -> Result<(), TestError>
{
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let watched = tmp.path().join("inbox");
    fs::create_dir_all(&watched)?;
    store.register_local_folder(&watched)?;

    // Already-cataloged file must not be re-ingested on the first tick.
    let known = watched.join("known.md");
    fs::write(&known, "# Known\n\nAlready cataloged.\n")?;
    store.register_file(&known, None, None)?;
    fs::write(
        watched.join("fresh.md"),
        "# Fresh\n\nDropped before watch.\n",
    )?;

    let (snap1, rep1) = store.watch_tick(&WatchSnapshot::default())?;
    assert_eq!(rep1.files_seen, 2);
    assert_eq!(rep1.files_ingested, 1);
    assert!(rep1.changed());
    assert!(rep1.retrieval_synced);
    assert_eq!(store.list_entries()?.len(), 2);

    let (snap2, rep2) = store.watch_tick(&snap1)?;
    assert_eq!(rep2.files_ingested, 0);
    assert!(!rep2.changed());
    assert!(!rep2.retrieval_synced);
    assert_eq!(snap1, snap2);

    fs::write(
        watched.join("later.md"),
        "# Later\n\nAdded while watching.\n",
    )?;
    fs::write(&known, "# Known\n\nAlready cataloged, then edited.\n")?;
    let (_snap3, rep3) = store.watch_tick(&snap2)?;
    assert_eq!(rep3.files_ingested, 2);
    assert_eq!(rep3.entries_retired, 1, "edited file retires its stale row");
    let entries = store.list_entries()?;
    assert_eq!(entries.len(), 3, "known, fresh, later: no stale duplicate");
    assert_eq!(entries.iter().filter(|e| e.title == "Known").count(), 1);
    assert!(entries.iter().any(|e| e.title == "Later"));
    Ok(())
}

#[test]
fn watch_tick_resyncs_changed_obsidian_vault_after_baseline() -> Result<(), TestError> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join(".obsidian"))?;
    fs::write(vault.join("Alpha.md"), "# Alpha\n\nLinks to [[Beta]].\n")?;
    sync_obsidian_vault_into_store(&store, &vault, true)?;
    let before = store.list_entries()?.len();

    let (base, rep_base) = store.watch_tick(&WatchSnapshot::default())?;
    assert_eq!(rep_base.bundles_resynced, 0, "first sight is a baseline");
    assert_eq!(base.bundles.len(), 1);

    // Hidden config churn must not trigger a re-sync.
    fs::write(vault.join(".obsidian").join("workspace.json"), "{}")?;
    let (base2, rep_hidden) = store.watch_tick(&base)?;
    assert_eq!(rep_hidden.bundles_resynced, 0);

    fs::write(vault.join("Beta.md"), "# Beta\n\nBacklinked note.\n")?;
    let (_next, rep) = store.watch_tick(&base2)?;
    assert_eq!(rep.bundles_resynced, 1);
    assert!(rep.changed());
    assert!(store.list_entries()?.len() > before);
    Ok(())
}

#[test]
fn watch_tick_defers_beyond_ingest_cap_and_rejects_corrupt_sources() -> Result<(), TestError> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let watched = tmp.path().join("bulk");
    fs::create_dir_all(&watched)?;
    store.register_local_folder(&watched)?;
    let total = 5;
    for idx in 0..total {
        fs::write(
            watched.join(format!("doc-{idx:04}.md")),
            format!("# Doc {idx}\n\nDocument number {idx}.\n"),
        )?;
    }
    let (snap, rep) = store.watch_tick_with_limit(&WatchSnapshot::default(), 3)?;
    assert_eq!(rep.files_ingested, 3);
    assert!(rep.deferred);
    assert_eq!(snap.files.len(), 3);
    let (_snap2, rep2) = store.watch_tick_with_limit(&snap, 0)?;
    assert_eq!(rep2.files_ingested, 1, "limit clamps to at least one");
    assert!(rep2.deferred);

    assert_eq!(clamp_watch_interval_secs(0), MIN_WATCH_INTERVAL_SECS);
    assert_eq!(clamp_watch_interval_secs(30), 30);
    assert_eq!(clamp_watch_interval_secs(u64::MAX), MAX_WATCH_INTERVAL_SECS);
    assert!(file_stamp(&watched).is_none());
    assert_eq!(bundle_stamp(&tmp.path().join("missing")).file_count, 0);

    fs::write(store.root_dir().join("sync.json"), "{bad")?;
    assert!(matches!(
        store.watch_tick(&WatchSnapshot::default()),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}

#[test]
fn retire_superseded_entries_keeps_current_row_and_rejects_corrupt_catalog() -> Result<(), TestError>
{
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let doc = tmp.path().join("note.md");
    fs::write(&doc, "# Note\n\nVersion one.\n")?;
    let first = store.register_file(&doc, None, None)?;
    assert_eq!(
        store.retire_superseded_entries(&first.source_path, &first.book_id)?,
        0
    );

    fs::write(&doc, "# Note\n\nVersion two, edited.\n")?;
    let second = store.register_file(&doc, None, None)?;
    assert_eq!(
        store.list_entries()?.len(),
        2,
        "content hash makes a new row"
    );
    assert_eq!(
        store.retire_superseded_entries(&second.source_path, &second.book_id)?,
        1
    );
    let left = store.list_entries()?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].book_id, second.book_id);

    fs::write(store.root_dir().join("library.json"), "{bad")?;
    assert!(matches!(
        store.retire_superseded_entries(&second.source_path, &second.book_id),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}
