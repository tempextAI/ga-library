//! CLI command handlers for single-binary Genesis OSM Edge (KO v6.0) integration.

use std::path::{Path, PathBuf};

use ga_library_core::{
    LibraryStore, MAX_DOCUMENT_READ_BYTES, OkfLifecycle, OkfObjectAttributes, OkfObjectKind,
    OsmEdgeBridge, OsmEdgeConfig, export_store_to_okf_bundle, export_store_to_osm_bundle,
    read_bytes_bounded, sha256_hex,
};
use serde_json::json;

use crate::adapters_cmd::OsmAction;
use crate::{Outcome, fail, ok};

fn resolve_osm_store(home: &Path, explicit: Option<&PathBuf>) -> PathBuf {
    explicit.cloned().unwrap_or_else(|| home.join("osm-edge"))
}

pub(crate) fn run_osm(home: &Path, action: &OsmAction, dry_run: bool) -> Outcome {
    match action {
        OsmAction::Init { store, partition } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_init(&path, *partition, dry_run)
        }
        OsmAction::Doctor { store, project } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_doctor(&path, project.as_deref())
        }
        OsmAction::ExportBundle { out_dir, partition } => {
            osm_export_bundle(home, out_dir, *partition, dry_run)
        }
        OsmAction::Sync {
            store,
            partition,
            save,
        } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_sync(home, &path, *partition, *save, dry_run)
        }
        OsmAction::CreateOkf(args) => {
            let store_path = resolve_osm_store(home, args.store.as_ref());
            osm_create_okf(
                &store_path,
                args.partition,
                &args.file,
                &args.kind,
                args.bundle_id.as_deref(),
                args.concept_id.as_deref(),
                &args.doc_type,
                args.path.as_deref(),
                args.profile.as_deref(),
                dry_run,
            )
        }
        OsmAction::Search {
            store,
            partition,
            limit,
            query,
        } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_search(&path, *partition, *limit, query)
        }
        OsmAction::Sparql { store, query } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_sparql(&path, query)
        }
        OsmAction::Status { store } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_status(&path)
        }
        OsmAction::IndexPages {
            store,
            partition,
            item,
            page_size,
            overlap,
        } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_index_pages(
                home,
                &path,
                *partition,
                item.as_deref(),
                *page_size,
                *overlap,
                dry_run,
            )
        }
        OsmAction::ListPages {
            store,
            partition,
            limit,
        } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_list_pages(&path, *partition, *limit)
        }
        OsmAction::GetPage {
            store,
            partition,
            page_uri,
        } => {
            let path = resolve_osm_store(home, store.as_ref());
            osm_get_page(&path, *partition, page_uri)
        }
        OsmAction::OkfImport(args) => {
            let path = resolve_osm_store(home, args.store.as_ref());
            osm_okf_import(
                home,
                &path,
                args.partition,
                args.dir.as_deref(),
                &args.name,
                &args.profile,
                !args.no_index_text,
                dry_run,
            )
        }
    }
}

fn osm_init(store: &Path, partition: u64, dry_run: bool) -> Outcome {
    if dry_run {
        return ok(
            "osm.init",
            json!({ "dry_run": true, "store": store, "partition": partition }),
            format!("Would initialize OSM Edge store at {}", store.display()),
        );
    }
    match OsmEdgeConfig::new(store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.init_store())
    {
        Ok(stdout) => ok(
            "osm.init",
            json!({ "store": store, "partition": partition, "stdout": stdout }),
            format!("Initialized OSM Edge store at {}", store.display()),
        ),
        Err(err) => fail("osm.init", err.to_string()),
    }
}

fn osm_doctor(store: &Path, project: Option<&Path>) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.doctor(project))
    {
        Ok(rep) => ok(
            "osm.doctor",
            json!(rep),
            format!(
                "genesis-osm doctor: status={} findings={} ready={}",
                rep.status, rep.finding_count, rep.ready_for_normal_use
            ),
        ),
        Err(err) => fail("osm.doctor", err.to_string()),
    }
}

fn osm_export_bundle(home: &Path, out_dir: &Path, partition: u64, dry_run: bool) -> Outcome {
    if dry_run {
        return ok(
            "osm.export-bundle",
            json!({ "dry_run": true, "out_dir": out_dir, "partition": partition }),
            format!("Would export KO v6.0 bundle to {}", out_dir.display()),
        );
    }
    match LibraryStore::open(home).and_then(|s| export_store_to_osm_bundle(&s, out_dir, partition))
    {
        Ok(rep) => ok(
            "osm.export-bundle",
            json!(rep),
            format!(
                "Exported {} KO v6.0 objects ({} edges) to {}",
                rep.node_count,
                rep.edge_count,
                rep.bundle_dir.display()
            ),
        ),
        Err(err) => fail("osm.export-bundle", err.to_string()),
    }
}

fn osm_sync(home: &Path, osm_store: &Path, partition: u64, save: bool, dry_run: bool) -> Outcome {
    if dry_run {
        return ok(
            "osm.sync",
            json!({ "dry_run": true, "store": osm_store, "partition": partition }),
            format!("Would bundle-load catalog into {}", osm_store.display()),
        );
    }
    let lib = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("osm.sync", err.to_string()),
    };
    let staging = lib.root_dir().join("osm-ko-bundle-staging");
    let result = OsmEdgeConfig::new(osm_store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| {
            if !osm_store.exists() {
                let _init_out = b.init_store()?;
            }
            b.bundle_load_catalog(&lib, &staging)
        });
    match result {
        Ok(rep) => {
            let registered = if save {
                lib.register_osm_edge_store(osm_store, partition)
                    .unwrap_or(false)
            } else {
                false
            };
            ok(
                "osm.sync",
                json!({ "report": rep, "source_registered": registered }),
                format!(
                    "Loaded {} KO v6.0 objects ({} edges) into {}",
                    rep.node_count,
                    rep.edge_count,
                    rep.store_path.display()
                ),
            )
        }
        Err(err) => fail("osm.sync", err.to_string()),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Maps CLI flags onto OkfObjectAttributes"
)]
fn osm_create_okf(
    osm_store: &Path,
    partition: u64,
    file: &Path,
    kind: &str,
    bundle_id: Option<&str>,
    concept_id: Option<&str>,
    doc_type: &str,
    path: Option<&str>,
    profile: Option<&str>,
    dry_run: bool,
) -> Outcome {
    let Some(okf_kind) = OkfObjectKind::parse(kind) else {
        return fail(
            "osm.create-okf",
            format!("unsupported OKF kind '{kind}' (expected bundle|concept|asset|receipt)"),
        );
    };
    let bytes = match read_bytes_bounded(file, MAX_DOCUMENT_READ_BYTES, "osm.create-okf") {
        Ok(b) => b,
        Err(err) => return fail("osm.create-okf", err.to_string()),
    };
    let content_hash = matches!(okf_kind, OkfObjectKind::Concept | OkfObjectKind::Asset)
        .then(|| sha256_hex(&bytes));
    let attrs = OkfObjectAttributes {
        kind: okf_kind,
        lifecycle: OkfLifecycle::Active,
        bundle_id: bundle_id.map(str::to_owned),
        concept_id: concept_id.map(str::to_owned),
        doc_type: (okf_kind == OkfObjectKind::Concept).then(|| doc_type.to_string()),
        path: path.map(str::to_owned),
        profile: profile.map(str::to_owned),
        content_hash,
    };
    if dry_run {
        return match attrs.to_attr_pairs() {
            Ok(pairs) => ok(
                "osm.create-okf",
                json!({ "dry_run": true, "attributes": pairs }),
                "Validated OKF attributes (dry-run)",
            ),
            Err(err) => fail("osm.create-okf", err.to_string()),
        };
    }
    match OsmEdgeConfig::new(osm_store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.create_okf_object(&attrs, file))
    {
        Ok(stdout) => ok(
            "osm.create-okf",
            json!({ "kind": okf_kind.as_str(), "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.create-okf", err.to_string()),
    }
}

fn osm_search(store: &Path, partition: u64, limit: usize, query: &str) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.search(query, limit))
    {
        Ok(stdout) => ok(
            "osm.search",
            json!({ "query": query, "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.search", err.to_string()),
    }
}

fn osm_sparql(store: &Path, query: &str) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.sparql(query))
    {
        Ok(stdout) => ok(
            "osm.sparql",
            json!({ "query": query, "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.sparql", err.to_string()),
    }
}

fn osm_status(store: &Path) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.status())
    {
        Ok(stdout) => ok(
            "osm.status",
            json!({ "store": store, "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.status", err.to_string()),
    }
}

fn osm_index_pages(
    home: &Path,
    osm_store: &Path,
    partition: u64,
    item: Option<&str>,
    page_size: usize,
    overlap: usize,
    dry_run: bool,
) -> Outcome {
    if dry_run {
        return ok(
            "osm.index-pages",
            json!({
                "dry_run": true,
                "store": osm_store,
                "partition": partition,
                "item": item,
                "page_size": page_size,
                "overlap": overlap,
            }),
            format!(
                "Would index catalog pages into {} (partition {partition})",
                osm_store.display()
            ),
        );
    }
    let lib = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("osm.index-pages", err.to_string()),
    };
    let result = OsmEdgeConfig::new(osm_store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| {
            if !osm_store.exists() {
                let _init_out = b.init_store()?;
            }
            b.index_catalog_pages(&lib, item, page_size, overlap)
        });
    match result {
        Ok(rep) => ok(
            "osm.index-pages",
            json!(rep),
            format!(
                "Indexed {} page(s) across {} document(s) into {} ({} skipped)",
                rep.pages_indexed,
                rep.documents_indexed,
                rep.store_path.display(),
                rep.skipped_empty
            ),
        ),
        Err(err) => fail("osm.index-pages", err.to_string()),
    }
}

fn osm_list_pages(store: &Path, partition: u64, limit: usize) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.list_pages(limit))
    {
        Ok(stdout) => ok(
            "osm.list-pages",
            json!({ "store": store, "partition": partition, "limit": limit, "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.list-pages", err.to_string()),
    }
}

fn osm_get_page(store: &Path, partition: u64, page_uri: &str) -> Outcome {
    match OsmEdgeConfig::new(store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| b.get_page(page_uri))
    {
        Ok(stdout) => ok(
            "osm.get-page",
            json!({ "store": store, "partition": partition, "page_uri": page_uri, "stdout": stdout }),
            stdout.trim().to_string(),
        ),
        Err(err) => fail("osm.get-page", err.to_string()),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "CLI osm okf-import forwards store, partition, optional bundle dir, name, profile, index flag, and dry-run"
)]
fn osm_okf_import(
    home: &Path,
    osm_store: &Path,
    partition: u64,
    dir: Option<&Path>,
    name: &str,
    profile: &str,
    index_text: bool,
    dry_run: bool,
) -> Outcome {
    if dry_run {
        return ok(
            "osm.okf-import",
            json!({
                "dry_run": true,
                "store": osm_store,
                "partition": partition,
                "dir": dir,
                "name": name,
                "profile": profile,
                "index_text": index_text,
            }),
            format!(
                "Would import OKF v{profile} bundle into {}",
                osm_store.display()
            ),
        );
    }
    let result = OsmEdgeConfig::new(osm_store)
        .and_then(|c| c.with_partition(partition))
        .and_then(OsmEdgeBridge::new)
        .and_then(|b| {
            if !osm_store.exists() {
                let _init_out = b.init_store()?;
            }
            if let Some(bundle_dir) = dir {
                b.okf_import(bundle_dir, Some(profile), None, index_text)
            } else {
                let lib = LibraryStore::open(home)?;
                let staging = lib.root_dir().join("osm-okf-import-staging");
                let exported = export_store_to_okf_bundle(&lib, &staging, name)?;
                b.okf_import(&exported.output_dir, Some(profile), None, index_text)
            }
        });
    match result {
        Ok(rep) => ok(
            "osm.okf-import",
            json!(rep),
            format!(
                "Imported OKF '{}' (profile {}): {} concept(s), {} asset(s), {} graph edge(s)",
                rep.bundle_id,
                rep.profile,
                rep.concepts_imported,
                rep.assets_imported,
                rep.graph_edges_added
            ),
        ),
        Err(err) => fail("osm.okf-import", err.to_string()),
    }
}
