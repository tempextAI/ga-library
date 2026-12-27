//! Catalog read/write/sync, retrieval, `page://`, CAS, and Knowledge Graph tool handlers.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::bookshelf::{
    BookshelfCategory, BookshelfFilter, BookshelfSort, BookshelfStatus, filter_bookshelf,
};
use crate::error::LibraryError;
use crate::lc_catalog::build_lc_catalog_card;
use crate::lc_taxonomy::{discover_lc_docs_in_roots, lc_call_prefix, normalize_lc_section};
use crate::obsidian::{is_obsidian_vault_dir, sync_obsidian_vault_into_store};
use crate::okf::{is_okf_bundle_dir, sync_okf_bundle_into_store};
use crate::retrieval::{RetrievalEngine, RetrievalMode, RetrieveRequest};
use crate::store::{LibraryMetadataPatch, LibraryStore, LibrarySyncSource};

use super::{opt_str, req_str};

pub(super) fn dispatch_catalog_retrieval_tool(
    store: &LibraryStore,
    tool: &str,
    args: &Value,
) -> Option<Result<Value, LibraryError>> {
    match tool {
        "catalog.list" => Some(invoke_catalog_list(store, args)),
        "catalog.card" => Some(invoke_catalog_card(store, args)),
        "catalog.cover" => Some(invoke_catalog_cover(store, args)),
        "catalog.summary" => Some(
            store
                .summary()
                .map(|summary| json!({ "tool": "catalog.summary", "summary": summary })),
        ),
        "catalog.add" => Some(invoke_catalog_add(store, args)),
        "catalog.add_folder" => Some(invoke_catalog_add_folder(store, args)),
        "catalog.sync" => Some(invoke_catalog_sync(store, args)),
        "catalog.update" => Some(invoke_catalog_update(store, args)),
        "catalog.remove" => Some(invoke_catalog_remove(store, args)),
        "retrieval.search" | "retrieve" => Some(invoke_retrieval_search(store, args)),
        "retrieval.stats" => Some(
            RetrievalEngine::open_synced(store)
                .map(|engine| json!({ "tool": "retrieval.stats", "stats": engine.stats() })),
        ),
        "pages.list" => Some(invoke_pages_list(store, args)),
        "pages.get" => Some(invoke_pages_get(store, args)),
        "cas.lookup" => Some(invoke_cas_lookup(store, args)),
        "cas.verify" => Some(invoke_cas_verify(store, args)),
        "graph.neighbors" => Some(invoke_graph_neighbors(store, args)),
        "graph.path" => Some(invoke_graph_path(store, args)),
        _ => None,
    }
}

pub(super) fn invoke_catalog_list(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let entries = store.list_entries()?;
    let mut filter = BookshelfFilter::default();
    if let Some(q) = opt_str(args, "query") {
        filter.query = q.to_string();
    }
    if let Some(cat) = opt_str(args, "category")
        && let Some(parsed) = BookshelfCategory::parse_name(cat)
    {
        filter.category = parsed;
    }
    if let Some(st) = opt_str(args, "status")
        && let Some(parsed) = BookshelfStatus::parse_name(st)
    {
        filter.status = parsed;
    }
    if let Some(lc) = opt_str(args, "lc") {
        filter.lc_section = Some(lc.to_string());
    }
    if let Some(tag) = opt_str(args, "tag") {
        filter.tag = Some(tag.to_string());
    }
    if let Some(col) = opt_str(args, "collection") {
        filter.collection = Some(col.to_string());
    }
    if let Some(sort) = opt_str(args, "sort")
        && let Some(parsed) = BookshelfSort::parse_name(sort)
    {
        filter.sort = parsed;
    }
    let snap = filter_bookshelf(&entries, &filter);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(50, |v| (v as usize).clamp(1, 200));
    let sliced: Vec<_> = snap.entries.into_iter().take(limit).collect();
    Ok(json!({
        "tool": "catalog.list",
        "total_catalog": snap.total_books,
        "returned": sliced.len(),
        "entries": sliced,
    }))
}

pub(super) fn invoke_catalog_card(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let id = req_str(args, "item_id", "catalog.card")?;
    let entries = store.list_entries()?;
    let entry = entries
        .iter()
        .find(|e| e.book_id.as_str() == id || e.book_id.as_str().starts_with(id))
        .ok_or_else(|| LibraryError::InvalidInput {
            context: "catalog.card".to_string(),
            reason: format!("catalog item '{id}' not found"),
        })?;
    let card = build_lc_catalog_card(entry);
    Ok(json!({
        "tool": "catalog.card",
        "item_id": entry.book_id,
        "card": card,
        "card_text": card.render_text_card(),
    }))
}

pub(super) fn invoke_catalog_cover(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let id = req_str(args, "item_id", "catalog.cover")?;
    let item_id = store.resolve_entry_id(id)?;
    let cover = store.cover_for_item(item_id.as_str())?;
    Ok(json!({
        "tool": "catalog.cover",
        "item_id": item_id,
        "has_cover": cover.is_some(),
        "cover": cover,
    }))
}

pub(super) fn invoke_catalog_add(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let raw_path = req_str(args, "path", "catalog.add")?;
    let path = Path::new(raw_path);
    let title = opt_str(args, "title");
    let author = opt_str(args, "author");
    let mut entry = store.register_file(path, title, author)?;
    if let Some(raw_lc) = opt_str(args, "lc_section") {
        let Some(sec) = normalize_lc_section(raw_lc) else {
            return Err(LibraryError::InvalidInput {
                context: "catalog.add".to_string(),
                reason: format!("invalid LC section '{raw_lc}'"),
            });
        };
        entry.lc_section = Some(sec.to_string());
        entry.call_number = Some(format!("{}.1", lc_call_prefix(sec)));
        store.upsert_entry(entry.clone())?;
    }
    if let Some(tags) = args.get("tags").and_then(Value::as_array) {
        for tag in tags.iter().filter_map(Value::as_str) {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                let _tagged = store.mutate_tag(&entry.book_id, trimmed, false)?;
            }
        }
    }
    if let Some(cols) = args.get("collections").and_then(Value::as_array) {
        for col in cols.iter().filter_map(Value::as_str) {
            let trimmed = col.trim();
            if !trimmed.is_empty() {
                let _collected = store.mutate_collection(&entry.book_id, trimmed, false)?;
            }
        }
    }
    let refreshed = store
        .list_entries()?
        .into_iter()
        .find(|e| e.book_id == entry.book_id)
        .unwrap_or(entry);
    Ok(json!({
        "tool": "catalog.add",
        "entry": refreshed,
    }))
}

pub(super) fn invoke_catalog_add_folder(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let raw_dir = req_str(args, "dir", "catalog.add_folder")?;
    let dir = Path::new(raw_dir);
    if !dir.is_dir() {
        return Err(LibraryError::InvalidInput {
            context: "catalog.add_folder".to_string(),
            reason: format!("directory not found: {}", dir.display()),
        });
    }
    let sync_now = args
        .get("sync_now")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if is_okf_bundle_dir(dir) {
        let report = sync_okf_bundle_into_store(store, dir, true)?;
        return Ok(json!({
            "tool": "catalog.add_folder",
            "detected": "okf_bundle",
            "dir": dir,
            "source_registered": report.source_registered,
            "items_indexed": report.concepts_indexed + report.assets_indexed,
            "report": report,
        }));
    }
    if is_obsidian_vault_dir(dir) {
        let report = sync_obsidian_vault_into_store(store, dir, true)?;
        return Ok(json!({
            "tool": "catalog.add_folder",
            "detected": "obsidian_vault",
            "dir": dir,
            "source_registered": report.source_registered,
            "items_indexed": report.notes_indexed + report.canvases_indexed + report.assets_indexed,
            "report": report,
        }));
    }
    let source_registered = store.register_local_folder(dir)?;
    let mut items_indexed = 0usize;
    if sync_now {
        let docs = discover_lc_docs_in_roots(&[dir.to_path_buf()], None);
        for doc in &docs {
            if let Ok(mut entry) = store.register_file(&doc.path, None, None) {
                entry.lc_section = Some(doc.lc_section.clone());
                entry.call_number = Some(doc.call_number.clone());
                let source_path = entry.source_path.clone();
                let book_id = entry.book_id.clone();
                if store.upsert_entry(entry).is_ok() {
                    items_indexed += 1;
                    if store
                        .retire_superseded_entries(&source_path, &book_id)
                        .is_err()
                    {
                        // Retirement is best-effort after registering the new entry.
                    }
                }
            }
        }
    }
    Ok(json!({
        "tool": "catalog.add_folder",
        "detected": "local_folder",
        "dir": dir,
        "source_registered": source_registered,
        "sync_now": sync_now,
        "items_indexed": items_indexed,
    }))
}

pub(super) fn invoke_catalog_sync(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
    let mut okf_synced = 0usize;
    let mut obsidian_synced = 0usize;

    if let Some(extra_dir) = opt_str(args, "dir") {
        let path = PathBuf::from(extra_dir);
        if !path.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "catalog.sync".to_string(),
                reason: format!("directory not found: {}", path.display()),
            });
        }
        if is_okf_bundle_dir(&path) {
            let rep = sync_okf_bundle_into_store(store, &path, false)?;
            okf_synced += rep.concepts_indexed + rep.assets_indexed;
        } else if is_obsidian_vault_dir(&path) {
            let rep = sync_obsidian_vault_into_store(store, &path, false)?;
            obsidian_synced += rep.notes_indexed + rep.canvases_indexed + rep.assets_indexed;
        } else {
            roots.insert(path);
        }
    }

    for src in store.list_sync_sources()? {
        match src {
            LibrarySyncSource::LocalFolder { path, .. }
            | LibrarySyncSource::CalibreLibrary { path, .. }
                if path.is_dir() =>
            {
                roots.insert(path);
            }
            LibrarySyncSource::OkfBundle { path, .. } if path.is_dir() => {
                if let Ok(rep) = sync_okf_bundle_into_store(store, &path, false) {
                    okf_synced += rep.concepts_indexed + rep.assets_indexed;
                }
            }
            LibrarySyncSource::ObsidianVault { path, .. } if path.is_dir() => {
                if let Ok(rep) = sync_obsidian_vault_into_store(store, &path, false) {
                    obsidian_synced +=
                        rep.notes_indexed + rep.canvases_indexed + rep.assets_indexed;
                }
            }
            _ => {}
        }
    }

    let root_vec: Vec<PathBuf> = roots.into_iter().collect();
    let docs = discover_lc_docs_in_roots(&root_vec, None);
    let mut synced = 0usize;
    let mut entries_retired = 0usize;
    for doc in &docs {
        if let Ok(mut entry) = store.register_file(&doc.path, None, None) {
            entry.lc_section = Some(doc.lc_section.clone());
            entry.call_number = Some(doc.call_number.clone());
            let source_path = entry.source_path.clone();
            let book_id = entry.book_id.clone();
            if store.upsert_entry(entry).is_ok() {
                synced += 1;
                entries_retired += store
                    .retire_superseded_entries(&source_path, &book_id)
                    .unwrap_or(0);
            }
        }
    }
    let metrics_refreshed = store.refresh_missing_metrics()?;
    let engine = RetrievalEngine::open_synced(store)?;
    Ok(json!({
        "tool": "catalog.sync",
        "discovered": docs.len(),
        "synced": synced,
        "entries_retired": entries_retired,
        "metrics_refreshed": metrics_refreshed,
        "okf_synced": okf_synced,
        "obsidian_synced": obsidian_synced,
        "retrieval_stats": engine.stats(),
    }))
}

pub(super) fn invoke_catalog_update(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let raw_id = req_str(args, "item_id", "catalog.update")?;
    let item_id = store.resolve_entry_id(raw_id)?;
    let str_vec = |field: &str| -> Vec<String> {
        args.get(field)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let authors = match args.get("authors") {
        Some(Value::Array(arr)) => Some(
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        ),
        Some(Value::Null) | None => None,
        Some(_) => {
            return Err(LibraryError::InvalidInput {
                context: "catalog.update".to_string(),
                reason: "authors must be a JSON array of strings".to_string(),
            });
        }
    };
    let patch = LibraryMetadataPatch {
        title: args.get("title").and_then(Value::as_str).map(str::to_owned),
        authors,
        lc_section: args
            .get("lc_section")
            .and_then(Value::as_str)
            .map(str::to_owned),
        call_number: args
            .get("call_number")
            .and_then(Value::as_str)
            .map(str::to_owned),
        favorite: args.get("favorite").and_then(Value::as_bool),
        add_tags: str_vec("add_tags"),
        remove_tags: str_vec("remove_tags"),
        add_collections: str_vec("add_collections"),
        remove_collections: str_vec("remove_collections"),
    };
    let updated = store.update_metadata(&item_id, &patch)?;
    Ok(json!({
        "tool": "catalog.update",
        "entry": updated,
    }))
}

pub(super) fn invoke_catalog_remove(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let raw_id = req_str(args, "item_id", "catalog.remove")?;
    let item_id = store.resolve_entry_id(raw_id)?;
    let report = store.remove_entry(&item_id)?;
    Ok(json!({
        "tool": "catalog.remove",
        "report": report,
    }))
}

pub(super) fn invoke_retrieval_search(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let mode = match opt_str(args, "mode") {
        Some(raw) => RetrievalMode::parse_name(raw).ok_or_else(|| LibraryError::InvalidInput {
            context: "retrieval.search".to_string(),
            reason: format!("unknown retrieval mode '{raw}'"),
        })?,
        None => RetrievalMode::Auto,
    };
    let query_vector = match args.get("query_vector") {
        Some(Value::Array(arr)) => {
            let mut vec = Vec::with_capacity(arr.len());
            for v in arr {
                let n = v.as_f64().ok_or_else(|| LibraryError::InvalidInput {
                    context: "retrieval.search".to_string(),
                    reason: "query_vector entries must be finite numbers".to_string(),
                })?;
                vec.push(n as f32);
            }
            Some(vec)
        }
        Some(Value::Null) | None => None,
        Some(_) => {
            return Err(LibraryError::InvalidInput {
                context: "retrieval.search".to_string(),
                reason: "query_vector must be a JSON array of numbers".to_string(),
            });
        }
    };
    let item_ids = args.get("item_ids").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    let req = RetrieveRequest {
        query: opt_str(args, "query").unwrap_or("").to_string(),
        mode,
        query_vector,
        embedding_model: opt_str(args, "embedding_model").map(str::to_owned),
        limit: args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(10, |v| (v as usize).clamp(1, 100)),
        budget_chars: args
            .get("budget_chars")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        lc_section: opt_str(args, "lc_section").map(str::to_owned),
        tag: opt_str(args, "tag").map(str::to_owned),
        collection: opt_str(args, "collection").map(str::to_owned),
        item_ids,
        reading_bag: opt_str(args, "reading_bag").map(str::to_owned),
        ..RetrieveRequest::default()
    };
    let mut engine = RetrievalEngine::open_synced(store)?;
    let resp = engine.retrieve(store, &req)?;
    Ok(json!({ "tool": "retrieval.search", "response": resp }))
}

pub(super) fn invoke_pages_list(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let item_id = req_str(args, "item_id", "pages.list")?;
    let engine = RetrievalEngine::open_synced(store)?;
    let pages = engine.page_index.list_pages(item_id);
    Ok(json!({
        "tool": "pages.list",
        "item_id": item_id,
        "count": pages.len(),
        "pages": pages,
    }))
}

pub(super) fn invoke_pages_get(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let uri = req_str(args, "page_uri", "pages.get")?;
    let engine = RetrievalEngine::open_synced(store)?;
    let page = engine.page_index.get_page(uri)?;
    Ok(json!({ "tool": "pages.get", "page": page }))
}

pub(super) fn invoke_cas_lookup(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let hash = req_str(args, "hash", "cas.lookup")?;
    let engine = RetrievalEngine::open_synced(store)?;
    let entry = engine
        .cas
        .lookup(hash)
        .ok_or_else(|| LibraryError::InvalidInput {
            context: "cas.lookup".to_string(),
            reason: format!("CAS entry '{hash}' not found"),
        })?;
    let verification = engine.cas.verify_item(&entry.blake3)?;
    Ok(json!({
        "tool": "cas.lookup",
        "entry": entry,
        "verification": verification,
    }))
}

pub(super) fn invoke_cas_verify(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let engine = RetrievalEngine::open_synced(store)?;
    let reports = if let Some(item) = opt_str(args, "item_id") {
        vec![engine.cas.verify_item(item)?]
    } else {
        engine.cas.verify_all()?
    };
    Ok(json!({
        "tool": "cas.verify",
        "count": reports.len(),
        "reports": reports,
    }))
}

pub(super) fn invoke_graph_neighbors(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let node_id = req_str(args, "node_id", "graph.neighbors")?;
    let depth = args
        .get("depth")
        .and_then(Value::as_u64)
        .map_or(2, |d| (d as usize).clamp(1, 6));
    let rel = opt_str(args, "rel");
    let engine = RetrievalEngine::open_synced(store)?;
    let neighbors = engine.graph.neighbors(node_id, depth, rel)?;
    let backlinks = engine.graph.backlinks(node_id).unwrap_or_default();
    Ok(json!({
        "tool": "graph.neighbors",
        "node_id": node_id,
        "depth": depth,
        "neighbors": neighbors,
        "backlinks": backlinks,
    }))
}

pub(super) fn invoke_graph_path(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let from = req_str(args, "from", "graph.path")?;
    let to = req_str(args, "to", "graph.path")?;
    let max_depth = args
        .get("max_depth")
        .and_then(Value::as_u64)
        .map_or(4, |d| (d as usize).clamp(1, 8));
    let engine = RetrievalEngine::open_synced(store)?;
    let path = engine.graph.shortest_path(from, to, max_depth)?;
    Ok(json!({
        "tool": "graph.path",
        "from": from,
        "to": to,
        "found": path.is_some(),
        "path": path,
    }))
}
