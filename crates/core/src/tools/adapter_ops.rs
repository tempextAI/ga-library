//! Reading Bags, Annotations, OKF/Obsidian/Genesis OSM Edge v4.4.0, and Settings tool handlers.

use std::path::{Path, PathBuf};

use crate::menu_model::MenuPlatform;
use serde_json::{Value, json};

use crate::annotations::{AnnotationColor, AnnotationFilter, AnnotationInput, AnnotationKind};
use crate::error::LibraryError;
use crate::keybindings::{build_library_menu_spec, effective_keybindings};
use crate::obsidian::export_store_to_obsidian_vault;
use crate::okf::export_store_to_okf_bundle;
use crate::openers::PrimaryDocumentType;
use crate::osm_edge::{
    OSM_DEFAULT_PAGE_OVERLAP_CHARS, OSM_DEFAULT_PAGE_SIZE_CHARS, OSM_EDGE_DEFAULT_PARTITION,
    OsmEdgeBridge, OsmEdgeConfig, export_store_to_osm_bundle,
};
use crate::retrieval::RetrievalEngine;
use crate::settings::available_themes;
use crate::store::LibraryStore;

use super::{opt_str, req_str};

pub(super) fn dispatch_bag_export_tool(
    store: &LibraryStore,
    tool: &str,
    args: &Value,
) -> Option<Result<Value, LibraryError>> {
    match tool {
        "reading_bag.get" => Some(invoke_reading_bag_get(store, args)),
        "reading_bag.update" => Some(invoke_reading_bag_update(store, args)),
        "reading_bag.context_pack" => Some(invoke_reading_bag_context_pack(store, args)),
        "annotations.list" => Some(invoke_annotations_list(store, args)),
        "annotations.add" => Some(invoke_annotations_add(store, args)),
        "annotations.delete" => Some(invoke_annotations_delete(store, args)),
        "okf.export" => Some(invoke_okf_export(store, args)),
        "obsidian.export" => Some(invoke_obsidian_export(store, args)),
        "osm.export_bundle" => Some(invoke_osm_export(store, args)),
        "osm.index_pages" => Some(invoke_osm_index_pages(store, args)),
        "osm.list_pages" => Some(invoke_osm_list_pages(store, args)),
        "osm.get_page" => Some(invoke_osm_get_page(store, args)),
        "osm.okf_import" => Some(invoke_osm_okf_import(store, args)),
        "osm.sync" => Some(invoke_osm_sync(store, args)),
        "osm.search" => Some(invoke_osm_search(store, args)),
        "osm.sparql" => Some(invoke_osm_sparql(store, args)),
        "osm.doctor" => Some(invoke_osm_doctor(store, args)),
        _ => None,
    }
}

pub(super) fn dispatch_settings_ui_tool(
    store: &LibraryStore,
    tool: &str,
    args: &Value,
) -> Option<Result<Value, LibraryError>> {
    match tool {
        "settings.get" => Some(invoke_settings_get(store, args)),
        "settings.set" => Some(invoke_settings_set(store, args)),
        "themes.list" => Some(Ok(invoke_themes_list(store))),
        "keybindings.list" => Some(invoke_keybindings_list(store)),
        "openers.get" => Some(
            store
                .load_opener_settings()
                .map(|openers| json!({ "tool": "openers.get", "openers": openers })),
        ),
        "openers.set" => Some(invoke_openers_set(store, args)),
        _ => None,
    }
}

pub(super) fn invoke_reading_bag_get(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let (bag, entries) = store.resolve_reading_bag_entries(opt_str(args, "name"))?;
    Ok(json!({
        "tool": "reading_bag.get",
        "bag": bag,
        "count": entries.len(),
        "entries": entries,
    }))
}

pub(super) fn invoke_reading_bag_update(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let action = req_str(args, "action", "reading_bag.update")?;
    let name = opt_str(args, "name");
    let bag = match action {
        "add" => {
            let item_id = req_str(args, "item_id", "reading_bag.update(add)")?;
            store.add_to_reading_bag(name, item_id)?
        }
        "remove" => {
            let item_id = req_str(args, "item_id", "reading_bag.update(remove)")?;
            store.remove_from_reading_bag(name, item_id)?
        }
        "clear" => store.clear_reading_bag(name)?,
        other => {
            return Err(LibraryError::InvalidInput {
                context: "reading_bag.update".to_string(),
                reason: format!(
                    "unknown reading_bag action '{other}' (expected add, remove, clear)"
                ),
            });
        }
    };
    Ok(json!({ "tool": "reading_bag.update", "action": action, "bag": bag }))
}

pub(super) fn invoke_reading_bag_context_pack(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let name = opt_str(args, "name");
    let query = opt_str(args, "query");
    let budget = args
        .get("budget_chars")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let mut engine = RetrievalEngine::open_synced(store)?;
    let pack = store.build_reading_bag_context_pack(&mut engine, name, query, budget)?;
    let markdown = pack.render_markdown();
    Ok(json!({
        "tool": "reading_bag.context_pack",
        "pack": pack,
        "markdown": markdown,
    }))
}

pub(super) fn invoke_annotations_list(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let kind = match opt_str(args, "kind") {
        Some(raw) => {
            Some(
                AnnotationKind::parse_name(raw).ok_or_else(|| LibraryError::InvalidInput {
                    context: "annotations.list".to_string(),
                    reason: format!("unknown annotation kind '{raw}'"),
                })?,
            )
        }
        None => None,
    };
    let filter = AnnotationFilter {
        item_id: opt_str(args, "item_id").map(str::to_owned),
        kind,
        tag: opt_str(args, "tag").map(str::to_owned),
        query: opt_str(args, "query").map(str::to_owned),
        reading_bag: opt_str(args, "reading_bag").map(str::to_owned),
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(100, |v| (v as usize).clamp(1, 200));
    let mut rows = store.list_annotations(&filter)?;
    let total = rows.len();
    rows.truncate(limit);
    Ok(json!({
        "tool": "annotations.list",
        "total": total,
        "returned": rows.len(),
        "annotations": rows,
    }))
}

pub(super) fn invoke_annotations_add(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let item_id = req_str(args, "item_id", "annotations.add")?.to_string();
    let kind = match opt_str(args, "kind") {
        Some(raw) => AnnotationKind::parse_name(raw).ok_or_else(|| LibraryError::InvalidInput {
            context: "annotations.add".to_string(),
            reason: format!("unknown annotation kind '{raw}'"),
        })?,
        None => AnnotationKind::Highlight,
    };
    let color = match opt_str(args, "color") {
        Some(raw) => {
            AnnotationColor::parse_name(raw).ok_or_else(|| LibraryError::InvalidInput {
                context: "annotations.add".to_string(),
                reason: format!("unknown annotation color '{raw}'"),
            })?
        }
        None => AnnotationColor::Amber,
    };
    let tags = args
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let record = store.add_annotation(AnnotationInput {
        item_id,
        kind,
        color,
        page_uri: opt_str(args, "page_uri").map(str::to_owned),
        page_number: args
            .get("page_number")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        cfi: opt_str(args, "cfi").map(str::to_owned),
        char_start: args
            .get("char_start")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        char_end: args
            .get("char_end")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        quote: opt_str(args, "quote").map(str::to_owned),
        note: opt_str(args, "note").map(str::to_owned),
        tags,
    })?;
    Ok(json!({ "tool": "annotations.add", "annotation": record }))
}

pub(super) fn invoke_annotations_delete(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let id = req_str(args, "annotation_id", "annotations.delete")?;
    let deleted = store.delete_annotation(id)?;
    Ok(json!({
        "tool": "annotations.delete",
        "annotation_id": id,
        "deleted": deleted,
    }))
}

pub(super) fn invoke_okf_export(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let out_dir = Path::new(req_str(args, "output_dir", "okf.export")?);
    let bundle_name = opt_str(args, "bundle_name");
    let report = if let Some(bag) = opt_str(args, "reading_bag") {
        store.export_reading_bag_to_okf(Some(bag), out_dir, bundle_name)?
    } else {
        export_store_to_okf_bundle(store, out_dir, bundle_name.unwrap_or("ga-library"))?
    };
    Ok(json!({ "tool": "okf.export", "report": report }))
}

pub(super) fn invoke_obsidian_export(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let out_dir = Path::new(req_str(args, "output_dir", "obsidian.export")?);
    let vault_name = opt_str(args, "vault_name");
    let report = if let Some(bag) = opt_str(args, "reading_bag") {
        store.export_reading_bag_to_obsidian(Some(bag), out_dir, vault_name)?
    } else {
        export_store_to_obsidian_vault(store, out_dir, vault_name.unwrap_or("ga-library"))?
    };
    Ok(json!({ "tool": "obsidian.export", "report": report }))
}

pub(super) fn invoke_osm_export(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let out_dir = Path::new(req_str(args, "output_dir", "osm.export_bundle")?);
    let partition = args.get("partition").and_then(Value::as_u64);
    let report = if let Some(bag) = opt_str(args, "reading_bag") {
        store.export_reading_bag_to_osm_bundle(Some(bag), out_dir, partition)?
    } else {
        export_store_to_osm_bundle(
            store,
            out_dir,
            partition.unwrap_or(OSM_EDGE_DEFAULT_PARTITION),
        )?
    };
    Ok(json!({ "tool": "osm.export_bundle", "report": report }))
}

pub(super) fn build_tool_osm_bridge(
    store: &LibraryStore,
    args: &Value,
) -> Result<OsmEdgeBridge, LibraryError> {
    let store_path = opt_str(args, "store_path")
        .map(PathBuf::from)
        .unwrap_or_else(|| store.root_dir().join("osm"));
    let partition = args
        .get("partition")
        .and_then(Value::as_u64)
        .unwrap_or(OSM_EDGE_DEFAULT_PARTITION);
    let config = if let Some(bin) = opt_str(args, "binary_path") {
        OsmEdgeConfig {
            binary_path: PathBuf::from(bin),
            store_path,
            partition_id: partition,
        }
    } else {
        OsmEdgeConfig::new(store_path)?.with_partition(partition)?
    };
    OsmEdgeBridge::new(config)
}

pub(super) fn invoke_osm_index_pages(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let bridge = build_tool_osm_bridge(store, args)?;
    let page_size = args
        .get("page_size")
        .and_then(Value::as_u64)
        .map_or(OSM_DEFAULT_PAGE_SIZE_CHARS, |v| v as usize);
    let overlap = args
        .get("overlap")
        .and_then(Value::as_u64)
        .map_or(OSM_DEFAULT_PAGE_OVERLAP_CHARS, |v| v as usize);
    let item_id = opt_str(args, "item_id");
    if !bridge.config().store_path.exists() {
        let _init_out = bridge.init_store()?;
    }
    let report = bridge.index_catalog_pages(store, item_id, page_size, overlap)?;
    Ok(json!({ "tool": "osm.index_pages", "report": report }))
}

pub(super) fn invoke_osm_list_pages(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let bridge = build_tool_osm_bridge(store, args)?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(100, |v| (v as usize).clamp(1, 500));
    let stdout = bridge.list_pages(limit)?;
    Ok(json!({
        "tool": "osm.list_pages",
        "store_path": bridge.config().store_path,
        "partition_id": bridge.config().partition_id,
        "limit": limit,
        "stdout": stdout,
    }))
}

pub(super) fn invoke_osm_get_page(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let page_uri = req_str(args, "page_uri", "osm.get_page")?;
    let bridge = build_tool_osm_bridge(store, args)?;
    let stdout = bridge.get_page(page_uri)?;
    Ok(json!({
        "tool": "osm.get_page",
        "store_path": bridge.config().store_path,
        "partition_id": bridge.config().partition_id,
        "page_uri": page_uri,
        "stdout": stdout,
    }))
}

pub(super) fn invoke_osm_okf_import(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let bridge = build_tool_osm_bridge(store, args)?;
    let profile = opt_str(args, "profile").unwrap_or("0.2");
    let index_text = args
        .get("index_text")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !bridge.config().store_path.exists() {
        let _init_out = bridge.init_store()?;
    }
    let report = if let Some(okf_dir) = opt_str(args, "okf_dir") {
        bridge.okf_import(Path::new(okf_dir), Some(profile), None, index_text)?
    } else {
        let name = opt_str(args, "bundle_name").unwrap_or("ga-library OKF Base");
        let staging = store.root_dir().join("osm-okf-import-staging");
        let exported = export_store_to_okf_bundle(store, &staging, name)?;
        bridge.okf_import(&exported.output_dir, Some(profile), None, index_text)?
    };
    Ok(json!({ "tool": "osm.okf_import", "report": report }))
}

pub(super) fn invoke_osm_sync(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let bridge = build_tool_osm_bridge(store, args)?;
    if !bridge.config().store_path.exists() {
        let _init_out = bridge.init_store()?;
    }
    let staging = store.root_dir().join("osm-sync-staging");
    let report = bridge.bundle_load_catalog(store, &staging)?;
    Ok(json!({ "tool": "osm.sync", "report": report }))
}

pub(super) fn invoke_osm_search(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let query = req_str(args, "query", "osm.search")?;
    let bridge = build_tool_osm_bridge(store, args)?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(10, |v| (v as usize).clamp(1, 200));
    let stdout = bridge.search(query, limit)?;
    Ok(json!({
        "tool": "osm.search",
        "store_path": bridge.config().store_path,
        "partition_id": bridge.config().partition_id,
        "query": query,
        "limit": limit,
        "stdout": stdout,
    }))
}

pub(super) fn invoke_osm_sparql(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let query = req_str(args, "query", "osm.sparql")?;
    let bridge = build_tool_osm_bridge(store, args)?;
    let stdout = bridge.sparql(query)?;
    Ok(json!({
        "tool": "osm.sparql",
        "store_path": bridge.config().store_path,
        "partition_id": bridge.config().partition_id,
        "query": query,
        "stdout": stdout,
    }))
}

pub(super) fn invoke_osm_doctor(store: &LibraryStore, args: &Value) -> Result<Value, LibraryError> {
    let bridge = build_tool_osm_bridge(store, args)?;
    let project_path = opt_str(args, "project_path").map(Path::new);
    let report = bridge.doctor(project_path)?;
    Ok(json!({
        "tool": "osm.doctor",
        "store_path": bridge.config().store_path,
        "report": report,
    }))
}

fn invoke_themes_list(store: &LibraryStore) -> Value {
    let active = store
        .load_app_settings()
        .map(|s| s.active_theme_name(true).to_string())
        .unwrap_or_else(|_| "espresso-oak".to_string());
    let themes = available_themes();
    json!({
        "active_theme": active,
        "count": themes.len(),
        "themes": themes,
    })
}

pub(super) fn invoke_keybindings_list(store: &LibraryStore) -> Result<Value, LibraryError> {
    let settings = store.load_app_settings()?;
    let bindings = effective_keybindings(&settings);
    let menu = build_library_menu_spec(MenuPlatform::current(), &settings);
    let sections: Vec<Value> = menu
        .sections
        .iter()
        .map(|sec| json!({ "title": sec.title, "item_count": sec.items.len() }))
        .collect();
    Ok(json!({
        "command_palette": "Ctrl+K / Cmd+K",
        "count": bindings.len(),
        "keybindings": bindings,
        "menu_sections": sections,
    }))
}

pub(super) fn invoke_settings_get(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let settings = store.load_app_settings()?;
    if let Some(key) = opt_str(args, "key") {
        let val = settings
            .get_key(key)
            .map_err(|err| LibraryError::InvalidInput {
                context: "settings.get".to_string(),
                reason: err.to_string(),
            })?;
        Ok(json!({ "tool": "settings.get", "key": key, "value": val }))
    } else {
        Ok(json!({
            "tool": "settings.get",
            "settings_path": store.app_settings_path(),
            "settings": settings,
        }))
    }
}

pub(super) fn invoke_settings_set(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let key = req_str(args, "key", "settings.set")?;
    let val = args
        .get("value")
        .ok_or_else(|| LibraryError::InvalidInput {
            context: "settings.set".to_string(),
            reason: "settings.set requires args.value".to_string(),
        })?;
    let raw = match val {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let current = store.load_app_settings()?;
    let updated = current
        .set_key(key, &raw)
        .map_err(|err| LibraryError::InvalidInput {
            context: "settings.set".to_string(),
            reason: err.to_string(),
        })?;
    store.save_app_settings(&updated)?;
    Ok(json!({
        "key": key,
        "settings_path": store.app_settings_path(),
        "active_theme": updated.active_theme_name(true),
        "settings": updated,
    }))
}

pub(super) fn invoke_openers_set(
    store: &LibraryStore,
    args: &Value,
) -> Result<Value, LibraryError> {
    let doc_raw = req_str(args, "doc_type", "openers.set")?;
    let app = req_str(args, "app", "openers.set")?;
    let doc_type =
        PrimaryDocumentType::parse_name(doc_raw).ok_or_else(|| LibraryError::InvalidInput {
            context: "openers.set".to_string(),
            reason: format!("unknown primary document type '{doc_raw}'"),
        })?;
    let mut settings = store.load_app_settings()?;
    settings.openers.set_app_for_type(doc_type, app)?;
    store.save_app_settings(&settings)?;
    Ok(json!({
        "tool": "openers.set",
        "doc_type": doc_type.wire_name(),
        "app": settings.openers.app_for_type(doc_type),
        "openers": settings.openers,
    }))
}
