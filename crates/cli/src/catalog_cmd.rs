//! Catalog sync, listing, registration, and folder onboarding commands for `ga-library` CLI.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ga_library_core::{
    AnnotationFilter, BookshelfCategory, BookshelfFilter, BookshelfSort, BookshelfStatus,
    BookshelfViewMode, LibraryMetadataPatch, LibraryStore, LibrarySyncSource,
    build_lc_catalog_card, configured_lc_document_roots, configured_lc_taxonomy_path,
    discover_lc_docs_in_roots, filter_bookshelf, is_obsidian_vault_dir, is_okf_bundle_dir,
    lc_call_prefix, load_lc_taxonomy, normalize_lc_section, sync_obsidian_vault_into_store,
    sync_okf_bundle_into_store,
};
use serde_json::json;

use crate::{Outcome, fail, ok};

const MAX_SYNC_ERRORS: usize = 16;

#[derive(Default)]
struct SyncCounters {
    saved_roots: usize,
    okf_synced: usize,
    obsidian_synced: usize,
    synced: usize,
    entries_retired: usize,
    metrics_refreshed: usize,
    covers_cached: usize,
    error_count: usize,
    errors: Vec<String>,
}

impl SyncCounters {
    fn record_error(&mut self, context: &str, err: impl std::fmt::Display) {
        self.error_count += 1;
        if self.errors.len() < MAX_SYNC_ERRORS {
            self.errors.push(format!("{context}: {err}"));
        }
    }
}

fn sync_extra_roots(
    store: &LibraryStore,
    extra_roots: &[PathBuf],
    save: bool,
    dry_run: bool,
    counters: &mut SyncCounters,
) -> Vec<PathBuf> {
    let mut plain_roots = Vec::new();
    for dir in extra_roots {
        if is_okf_bundle_dir(dir) {
            if !dry_run {
                match sync_okf_bundle_into_store(store, dir, save) {
                    Ok(rep) => {
                        counters.okf_synced += rep.concepts_indexed + rep.assets_indexed;
                        if rep.source_registered {
                            counters.saved_roots += 1;
                        }
                    }
                    Err(err) => counters.record_error(&format!("okf {}", dir.display()), err),
                }
            }
        } else if is_obsidian_vault_dir(dir) {
            if !dry_run {
                match sync_obsidian_vault_into_store(store, dir, save) {
                    Ok(rep) => {
                        counters.obsidian_synced +=
                            rep.notes_indexed + rep.canvases_indexed + rep.assets_indexed;
                        if rep.source_registered {
                            counters.saved_roots += 1;
                        }
                    }
                    Err(err) => counters.record_error(&format!("obsidian {}", dir.display()), err),
                }
            }
        } else {
            plain_roots.push(dir.clone());
            if save && !dry_run {
                match store.register_local_folder(dir) {
                    Ok(true) => counters.saved_roots += 1,
                    Ok(false) => {}
                    Err(err) => {
                        counters.record_error(&format!("register_folder {}", dir.display()), err);
                    }
                }
            }
        }
    }
    plain_roots
}

fn collect_configured_sync_sources(
    store: &LibraryStore,
    dry_run: bool,
    roots: &mut BTreeSet<PathBuf>,
    counters: &mut SyncCounters,
) {
    let sources = match store.list_sync_sources() {
        Ok(sources) => sources,
        Err(err) => {
            counters.record_error("list_sync_sources", err);
            return;
        }
    };
    for src in sources {
        match src {
            LibrarySyncSource::LocalFolder { path, .. }
            | LibrarySyncSource::CalibreLibrary { path, .. }
                if path.is_dir() =>
            {
                roots.insert(canon_or_self(path));
            }
            LibrarySyncSource::OkfBundle { path, .. } if path.is_dir() && !dry_run => {
                match sync_okf_bundle_into_store(store, &path, false) {
                    Ok(rep) => counters.okf_synced += rep.concepts_indexed + rep.assets_indexed,
                    Err(err) => counters.record_error(&format!("okf {}", path.display()), err),
                }
            }
            LibrarySyncSource::ObsidianVault { path, .. } if path.is_dir() && !dry_run => {
                match sync_obsidian_vault_into_store(store, &path, false) {
                    Ok(rep) => {
                        counters.obsidian_synced +=
                            rep.notes_indexed + rep.canvases_indexed + rep.assets_indexed;
                    }
                    Err(err) => counters.record_error(&format!("obsidian {}", path.display()), err),
                }
            }
            _ => {}
        }
    }
}

fn sync_lc_documents(
    store: &LibraryStore,
    docs: &[ga_library_core::LcDiscoveredDoc],
    dry_run: bool,
    counters: &mut SyncCounters,
) -> BTreeMap<String, usize> {
    let mut lc_counts: BTreeMap<String, usize> = BTreeMap::new();
    for doc in docs {
        *lc_counts.entry(doc.lc_section.clone()).or_insert(0) += 1;
        if dry_run {
            continue;
        }
        match store.register_file(&doc.path, None, None) {
            Ok(mut entry) => {
                entry.lc_section = Some(doc.lc_section.clone());
                entry.call_number = Some(doc.call_number.clone());
                entry.source_origin = Some("lc-archive".to_string());
                let source_path = entry.source_path.clone();
                let book_id = entry.book_id.clone();
                match store.upsert_entry(entry) {
                    Ok(()) => {
                        counters.synced += 1;
                        match store.retire_superseded_entries(&source_path, &book_id) {
                            Ok(retired) => counters.entries_retired += retired,
                            Err(err) => counters
                                .record_error(&format!("retire {}", source_path.display()), err),
                        }
                    }
                    Err(err) => {
                        counters.record_error(&format!("upsert {}", source_path.display()), err);
                    }
                }
            }
            Err(err) => counters.record_error(&format!("register {}", doc.path.display()), err),
        }
    }
    lc_counts
}

pub(crate) fn cmd_sync(
    home: &Path,
    taxonomy: Option<&Path>,
    extra_roots: &[PathBuf],
    save: bool,
    dry_run: bool,
) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("sync", err.to_string()),
    };
    let mut counters = SyncCounters::default();
    let plain_roots = sync_extra_roots(&store, extra_roots, save, dry_run, &mut counters);
    let tax_path = taxonomy
        .map(Path::to_path_buf)
        .or_else(configured_lc_taxonomy_path);
    let tax_store = match tax_path.as_deref() {
        Some(path) => match load_lc_taxonomy(path) {
            Ok(opt) => opt,
            Err(err) => return fail("sync", err.to_string()),
        },
        None => None,
    };

    let mut roots: BTreeSet<PathBuf> = configured_lc_document_roots()
        .into_iter()
        .map(canon_or_self)
        .collect();
    for dir in &plain_roots {
        roots.insert(canon_or_self(dir.clone()));
    }
    collect_configured_sync_sources(&store, dry_run, &mut roots, &mut counters);
    let root_vec: Vec<PathBuf> = roots.into_iter().collect();
    let docs = discover_lc_docs_in_roots(&root_vec, tax_store.as_ref());
    let lc_counts = sync_lc_documents(&store, &docs, dry_run, &mut counters);
    if !dry_run {
        match store.refresh_missing_metrics() {
            Ok(n) => counters.metrics_refreshed = n,
            Err(err) => counters.record_error("refresh_missing_metrics", err),
        }
        match store.refresh_missing_covers() {
            Ok(n) => counters.covers_cached = n,
            Err(err) => counters.record_error("refresh_missing_covers", err),
        }
    }
    let human = if counters.error_count == 0 {
        format!(
            "Discovered {} LC items (synced {}), OKF synced {}, Obsidian synced {}",
            docs.len(),
            counters.synced,
            counters.okf_synced,
            counters.obsidian_synced
        )
    } else {
        format!(
            "Discovered {} LC items (synced {}), OKF synced {}, Obsidian synced {}, {} error(s)",
            docs.len(),
            counters.synced,
            counters.okf_synced,
            counters.obsidian_synced,
            counters.error_count
        )
    };
    ok(
        "sync",
        json!({
            "discovered": docs.len(),
            "synced": counters.synced,
            "entries_retired": counters.entries_retired,
            "metrics_refreshed": counters.metrics_refreshed,
            "covers_cached": counters.covers_cached,
            "okf_synced": counters.okf_synced,
            "obsidian_synced": counters.obsidian_synced,
            "saved_roots": counters.saved_roots,
            "taxonomy_loaded": tax_store.is_some(),
            "lc_counts": lc_counts,
            "roots": root_vec,
            "error_count": counters.error_count,
            "errors": counters.errors,
        }),
        human,
    )
}

#[expect(clippy::too_many_arguments, reason = "CLI filter option mapping")]
pub(crate) fn cmd_list(
    home: &Path,
    category: Option<&str>,
    status: Option<&str>,
    lc: Option<&str>,
    tag: Option<&str>,
    collection: Option<&str>,
    query: &str,
    sort: Option<&str>,
    view: Option<&str>,
    page: usize,
) -> Outcome {
    let store = match LibraryStore::open_readonly(home) {
        Ok(s) => s,
        Err(err) => return fail("list", err.to_string()),
    };
    let entries = match store.list_entries() {
        Ok(e) => e,
        Err(err) => return fail("list", err.to_string()),
    };
    let mut filter = BookshelfFilter {
        query: query.to_string(),
        shelf_page: page,
        ..BookshelfFilter::default()
    };
    if let Some(c) = category.and_then(BookshelfCategory::parse_name) {
        filter.category = c;
    }
    if let Some(s) = status.and_then(BookshelfStatus::parse_name) {
        filter.status = s;
    }
    if let Some(s) = sort.and_then(BookshelfSort::parse_name) {
        filter.sort = s;
    }
    if let Some(v) = view.and_then(BookshelfViewMode::parse_name) {
        filter.view_mode = v;
    }
    filter.lc_section = lc.and_then(normalize_lc_section).map(str::to_owned);
    filter.tag = tag.map(str::to_owned);
    filter.collection = collection.map(str::to_owned);

    let snapshot = filter_bookshelf(&entries, &filter);
    if filter.view_mode == BookshelfViewMode::CardCatalog {
        let cards: Vec<_> = snapshot.entries.iter().map(build_lc_catalog_card).collect();
        let human_cards = if cards.is_empty() {
            format!("Matched 0 of {} items (LC Card Catalog)", entries.len())
        } else {
            cards
                .iter()
                .map(|c| c.render_text_card())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        return ok(
            "list",
            json!({
                "view_mode": "card_catalog",
                "total": entries.len(),
                "matched": snapshot.entries.len(),
                "cards": cards,
                "entries": snapshot.entries,
                "lc_counts": snapshot.lc_counts,
            }),
            human_cards,
        );
    }
    ok(
        "list",
        json!({ "view_mode": filter.view_mode.wire_name(), "total": entries.len(), "matched": snapshot.entries.len(), "entries": snapshot.entries, "lc_counts": snapshot.lc_counts }),
        format!(
            "Matched {} of {} items",
            snapshot.entries.len(),
            entries.len()
        ),
    )
}

#[expect(clippy::too_many_arguments, reason = "CLI register metadata flags")]
pub(crate) fn cmd_register(
    home: &Path,
    file: &Path,
    title: Option<&str>,
    author: Option<&str>,
    tags: &[String],
    collections: &[String],
    lc: Option<&str>,
    dry_run: bool,
) -> Outcome {
    if !file.is_file() {
        return fail("register", format!("file not found: {}", file.display()));
    }
    if dry_run {
        return ok(
            "register",
            json!({ "dry_run": true, "file": file }),
            format!("Would register {}", file.display()),
        );
    }
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("register", err.to_string()),
    };
    let mut entry = match store.register_file(file, title, author) {
        Ok(e) => e,
        Err(err) => return fail("register", err.to_string()),
    };
    if let Some(sec) = lc.and_then(normalize_lc_section) {
        entry.lc_section = Some(sec.to_string());
        entry.call_number = Some(format!("{}.1", lc_call_prefix(sec)));
        if let Err(err) = store.upsert_entry(entry.clone()) {
            return fail("register", err.to_string());
        }
    }
    for t in tags {
        if let Err(err) = store.mutate_tag(&entry.book_id, t, false) {
            return fail("register", err.to_string());
        }
    }
    for c in collections {
        if let Err(err) = store.mutate_collection(&entry.book_id, c, false) {
            return fail("register", err.to_string());
        }
    }
    ok(
        "register",
        json!({ "book_id": entry.book_id, "title": entry.title }),
        format!("Registered {}", entry.title),
    )
}

#[expect(clippy::too_many_arguments, reason = "CLI edit metadata flags")]
pub(crate) fn cmd_edit(
    home: &Path,
    id: &str,
    title: Option<&str>,
    authors: &[String],
    lc: Option<&str>,
    call_number: Option<&str>,
    favorite: Option<bool>,
    add_tags: &[String],
    remove_tags: &[String],
    add_collections: &[String],
    remove_collections: &[String],
    dry_run: bool,
) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("edit", err.to_string()),
    };
    let item_id = match store.resolve_entry_id(id) {
        Ok(found) => found,
        Err(err) => return fail("edit", err.to_string()),
    };
    let patch = LibraryMetadataPatch {
        title: title.map(str::to_owned),
        authors: (!authors.is_empty()).then(|| authors.to_vec()),
        lc_section: lc.map(str::to_owned),
        call_number: call_number.map(str::to_owned),
        favorite,
        add_tags: add_tags.to_vec(),
        remove_tags: remove_tags.to_vec(),
        add_collections: add_collections.to_vec(),
        remove_collections: remove_collections.to_vec(),
    };
    if dry_run {
        return ok(
            "edit",
            json!({ "dry_run": true, "item_id": item_id, "patch": patch }),
            format!("Would update metadata for {}", item_id.as_str()),
        );
    }
    match store.update_metadata(&item_id, &patch) {
        Ok(updated) => ok(
            "edit",
            json!({ "entry": updated }),
            format!("Updated {} ({})", updated.title, updated.book_id.as_str()),
        ),
        Err(err) => fail("edit", err.to_string()),
    }
}

pub(crate) fn cmd_remove(home: &Path, id: &str, dry_run: bool) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("remove", err.to_string()),
    };
    let item_id = match store.resolve_entry_id(id) {
        Ok(found) => found,
        Err(err) => return fail("remove", err.to_string()),
    };
    if dry_run {
        let bags_matching = store
            .list_reading_bags()
            .map(|bags| bags.iter().filter(|b| b.contains(item_id.as_str())).count())
            .unwrap_or(0);
        let annotations_matching = store
            .list_annotations(&AnnotationFilter {
                item_id: Some(item_id.as_str().to_string()),
                ..AnnotationFilter::default()
            })
            .map(|rows| rows.len())
            .unwrap_or(0);
        return ok(
            "remove",
            json!({
                "dry_run": true,
                "item_id": item_id,
                "bags_matching": bags_matching,
                "annotations_matching": annotations_matching,
            }),
            format!(
                "Would remove {} ({bags_matching} bag(s), {annotations_matching} annotation(s); source file kept)",
                item_id.as_str()
            ),
        );
    }
    match store.remove_entry(&item_id) {
        Ok(report) => ok(
            "remove",
            json!(report),
            format!(
                "Removed {} from catalog ({} bag(s) updated, {} annotation(s) removed; source file kept)",
                report.item_id, report.bags_updated, report.annotations_removed
            ),
        ),
        Err(err) => fail("remove", err.to_string()),
    }
}

pub(crate) fn cmd_add_folder(home: &Path, dir: &Path, dry_run: bool) -> Outcome {
    if !dir.is_dir() {
        return fail(
            "add-folder",
            format!("directory not found: {}", dir.display()),
        );
    }
    let detected = if is_okf_bundle_dir(dir) {
        "okf_bundle"
    } else if is_obsidian_vault_dir(dir) {
        "obsidian_vault"
    } else {
        "local_folder"
    };
    if dry_run {
        return ok(
            "add-folder",
            json!({ "dry_run": true, "dir": dir, "detected": detected }),
            format!("Would add {detected} {}", dir.display()),
        );
    }
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("add-folder", err.to_string()),
    };
    let result = match detected {
        "okf_bundle" => sync_okf_bundle_into_store(&store, dir, true).map(|r| r.source_registered),
        "obsidian_vault" => {
            sync_obsidian_vault_into_store(&store, dir, true).map(|r| r.source_registered)
        }
        _ => store.register_local_folder(dir),
    };
    match result {
        Ok(added) => ok(
            "add-folder",
            json!({ "added": added, "detected": detected, "dir": canon_or_self(dir.to_path_buf()) }),
            if added {
                format!("Registered {detected}")
            } else {
                format!("{detected} already registered")
            },
        ),
        Err(err) => fail("add-folder", err.to_string()),
    }
}

fn canon_or_self(p: PathBuf) -> PathBuf {
    fs::canonicalize(&p).unwrap_or(p)
}

/// Extract (or read from cache) the embedded EPUB/CBZ cover for one catalog item.
///
/// With `dry_run`, only reports an existing cached cover and writes nothing.
pub(crate) fn cmd_cover(home: &Path, id: &str, out: Option<&Path>, dry_run: bool) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("cover", err.to_string()),
    };
    let item_id = match store.resolve_entry_id(id) {
        Ok(found) => found,
        Err(err) => return fail("cover", err.to_string()),
    };
    let lookup = if dry_run {
        store.cached_cover(&item_id)
    } else {
        store.cover_for_item(item_id.as_str())
    };
    let cover = match lookup {
        Ok(Some(c)) => c,
        Ok(None) if dry_run => {
            return ok(
                "cover",
                json!({ "dry_run": true, "item_id": item_id, "cached": false }),
                format!("No cached cover for {} (dry run)", item_id.as_str()),
            );
        }
        Ok(None) => {
            return fail(
                "cover",
                format!("item {} has no embedded cover", item_id.as_str()),
            );
        }
        Err(err) => return fail("cover", err.to_string()),
    };
    let mut written: Option<PathBuf> = None;
    if let Some(dest) = out
        && !dry_run
    {
        if let Err(err) = fs::copy(&cover.path, dest) {
            return fail("cover", format!("cannot write {}: {err}", dest.display()));
        }
        written = Some(dest.to_path_buf());
    }
    let msg = format!(
        "{} cover ({} bytes) at {}",
        cover.media_type,
        cover.byte_len,
        written.as_deref().unwrap_or(&cover.path).display()
    );
    ok(
        "cover",
        json!({ "dry_run": dry_run, "cover": cover, "written_to": written }),
        msg,
    )
}
