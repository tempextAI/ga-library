//! CLI command handlers for Google OKF bundles, Obsidian Vaults, and optional
//! Library of Congress 3×5 Card Catalog rendering.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use ga_library_core::{
    LibraryStore, OSM_DEFAULT_PAGE_OVERLAP_CHARS, OSM_DEFAULT_PAGE_SIZE_CHARS,
    OSM_EDGE_DEFAULT_PARTITION, build_lc_catalog_card, export_store_to_obsidian_vault,
    export_store_to_okf_bundle, scan_obsidian_vault, scan_okf_bundle,
    sync_obsidian_vault_into_store, sync_okf_bundle_into_store,
};
use serde_json::json;

pub(crate) use crate::osm_cmd::run_osm;
use crate::{Outcome, fail, ok};

/// Boxed arguments for `osm create-okf` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct OsmCreateOkfArgs {
    #[arg(long)]
    pub(crate) store: Option<PathBuf>,
    #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
    pub(crate) partition: u64,
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[arg(long, default_value = "concept")]
    pub(crate) kind: String,
    #[arg(long)]
    pub(crate) bundle_id: Option<String>,
    #[arg(long)]
    pub(crate) concept_id: Option<String>,
    #[arg(long, default_value = "note")]
    pub(crate) doc_type: String,
    #[arg(long)]
    pub(crate) path: Option<String>,
    #[arg(long)]
    pub(crate) profile: Option<String>,
}

/// Boxed arguments for `osm okf-import` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct OsmOkfImportArgs {
    #[arg(long)]
    pub(crate) store: Option<PathBuf>,
    #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
    pub(crate) partition: u64,
    /// Optional existing OKF bundle directory (exports the current catalog when omitted).
    #[arg(long)]
    pub(crate) dir: Option<PathBuf>,
    /// Bundle display name when exporting from the current catalog.
    #[arg(long, default_value = "ga-library OKF Base")]
    pub(crate) name: String,
    /// Optional `class.okf.profile` version override (defaults to `"0.2"`).
    #[arg(long, default_value = "0.2")]
    pub(crate) profile: String,
    /// Skip Tantivy BM25 text indexing of imported concepts.
    #[arg(long)]
    pub(crate) no_index_text: bool,
}

/// Single-binary Genesis OSM Edge (`genesis-osm`) & KO v6.0 subcommands.
///
/// Zero-config default: omitting `--store` uses `<library_root>/osm-edge` and
/// auto-initializes the Edge store on first `sync` or `create-okf`.
#[derive(Debug, Subcommand)]
pub(crate) enum OsmAction {
    /// Initialize a local Genesis OSM Edge store and application partition (`0x10000`).
    Init {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
    },
    /// Run `genesis-osm doctor --context downstream --json` against the store/project.
    Doctor {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Export the catalog to a `genesis-osm-ko-bundle` (`manifest.json` + `kos.jsonl`) without running OSM.
    ExportBundle {
        out_dir: PathBuf,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
    },
    /// Export the catalog as KO v6.0 records + graph edges and load durably via `genesis-osm bundle-load`.
    Sync {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
        /// Persist the OSM Edge store target in `sync.json`.
        #[arg(long)]
        save: bool,
    },
    /// Store one validated `object.class=okf` payload using `genesis-osm create` (`object_id = 0`).
    CreateOkf(Box<OsmCreateOkfArgs>),
    /// Run full-text search on a Genesis OSM Edge store (`genesis-osm search`).
    Search {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        query: String,
    },
    /// Execute a SPARQL SELECT query on a Genesis OSM Edge store (`genesis-osm sparql`).
    Sparql {
        #[arg(long)]
        store: Option<PathBuf>,
        query: String,
    },
    /// Show status of a Genesis OSM Edge store (`genesis-osm status`).
    Status {
        #[arg(long)]
        store: Option<PathBuf>,
    },
    /// Chunk and index catalog items (Markdown, HTML, EPUB, PDF) into Knowledge pages (`genesis-osm index-pages`).
    IndexPages {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
        /// Optional item ID (`blake3:...`), prefix, or exact title (indexes entire catalog when omitted).
        #[arg(long)]
        item: Option<String>,
        /// Approximate Unicode characters per page (`>= 64`).
        #[arg(long, default_value_t = OSM_DEFAULT_PAGE_SIZE_CHARS)]
        page_size: usize,
        /// Overlap in Unicode characters between consecutive pages.
        #[arg(long, default_value_t = OSM_DEFAULT_PAGE_OVERLAP_CHARS)]
        overlap: usize,
    },
    /// List objects carrying a `page_uri` attribute in the Edge store (`genesis-osm list-pages`).
    ListPages {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Open one Knowledge page by exact `page://<doc>/p<N>` URI (`genesis-osm get-page`).
    GetPage {
        #[arg(long)]
        store: Option<PathBuf>,
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
        /// Exact `page://<doc>/p<N>` URI.
        page_uri: String,
    },
    /// Import an OKF directory bundle (or export the current catalog to OKF v0.2 and import it) via `genesis-osm okf-import`.
    OkfImport(Box<OsmOkfImportArgs>),
}

/// Google Open Knowledge Format (OKF) subcommands.
#[derive(Debug, Subcommand)]
pub(crate) enum OkfAction {
    /// Scan and validate an OKF bundle (`okf-base.yaml`) without mutating the catalog.
    Scan { dir: PathBuf },
    /// Validate an OKF bundle and exit non-zero on error-severity compliance diagnostics.
    Validate { dir: PathBuf },
    /// Sync an OKF bundle or `okf-vault.json` into the local library catalog.
    Sync {
        dir: PathBuf,
        /// Persist the OKF bundle in `sync.json`.
        #[arg(long)]
        save: bool,
    },
    /// Export the local catalog into a compliant Google OKF bundle (`okflint`-clean).
    Export {
        out_dir: PathBuf,
        #[arg(long, default_value = "ga-library OKF Base")]
        name: String,
    },
}

/// Obsidian Vault subcommands.
#[derive(Debug, Subcommand)]
pub(crate) enum ObsidianAction {
    /// Scan an Obsidian vault (`.obsidian/`, YAML properties, `#tags`, `[[wikilinks]]`, backlinks, `.canvas`).
    Scan { vault: PathBuf },
    /// Sync an Obsidian vault into the local library catalog.
    Sync {
        vault: PathBuf,
        /// Persist the Obsidian vault in `sync.json`.
        #[arg(long)]
        save: bool,
    },
    /// Export the local catalog into a ready-to-open Obsidian Vault with `Home.md` MOC.
    Export {
        out_dir: PathBuf,
        #[arg(long, default_value = "ga-library Vault")]
        name: String,
    },
}

pub(crate) fn run_card(home: &Path, id: &str) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("card", err.to_string()),
    };
    let entries = match store.list_entries() {
        Ok(e) => e,
        Err(err) => return fail("card", err.to_string()),
    };
    let needle = id.trim();
    let Some(entry) = entries.iter().find(|e| {
        e.book_id.as_str() == needle
            || e.book_id.as_str().starts_with(needle)
            || e.title.eq_ignore_ascii_case(needle)
    }) else {
        return fail("card", format!("catalog entry not found: {needle}"));
    };
    let card = build_lc_catalog_card(entry);
    let rendered = card.render_text_card();
    ok(
        "card",
        json!({
            "card": card,
            "text": rendered,
            "publishing": entry.publishing,
            "provenance": entry.provenance,
        }),
        rendered,
    )
}

pub(crate) fn run_okf(home: &Path, action: &OkfAction, dry_run: bool) -> Outcome {
    match action {
        OkfAction::Scan { dir } => match scan_okf_bundle(dir) {
            Ok(scan) => {
                let msg = format!(
                    "OKF '{}': {} concepts, {} assets, {} diagnostics (valid={})",
                    scan.bundle_id,
                    scan.concepts.len(),
                    scan.assets.len(),
                    scan.diagnostics.len(),
                    scan.is_valid()
                );
                ok("okf.scan", json!(scan), msg)
            }
            Err(err) => fail("okf.scan", err.to_string()),
        },
        OkfAction::Validate { dir } => match scan_okf_bundle(dir) {
            Ok(scan) if scan.is_valid() => ok(
                "okf.validate",
                json!({ "valid": true, "bundle_id": scan.bundle_id, "concepts": scan.concepts.len(), "diagnostics": scan.diagnostics }),
                format!(
                    "OKF '{}' valid ({} concepts)",
                    scan.bundle_id,
                    scan.concepts.len()
                ),
            ),
            Ok(scan) => fail(
                "okf.validate",
                format!(
                    "OKF '{}' failed validation with {} diagnostics",
                    scan.bundle_id,
                    scan.diagnostics.len()
                ),
            ),
            Err(err) => fail("okf.validate", err.to_string()),
        },
        OkfAction::Sync { dir, save } => {
            if dry_run {
                return ok(
                    "okf.sync",
                    json!({ "dry_run": true, "dir": dir, "save": save }),
                    format!("Would sync OKF bundle {}", dir.display()),
                );
            }
            match LibraryStore::open(home).and_then(|s| sync_okf_bundle_into_store(&s, dir, *save))
            {
                Ok(rep) => ok(
                    "okf.sync",
                    json!(rep),
                    format!(
                        "Synced OKF '{}': {} concepts ({} verified SHA-256), {} assets",
                        rep.bundle_id,
                        rep.concepts_indexed,
                        rep.verified_hashes,
                        rep.assets_indexed
                    ),
                ),
                Err(err) => fail("okf.sync", err.to_string()),
            }
        }
        OkfAction::Export { out_dir, name } => {
            if dry_run {
                return ok(
                    "okf.export",
                    json!({ "dry_run": true, "out_dir": out_dir, "name": name }),
                    format!("Would export OKF bundle to {}", out_dir.display()),
                );
            }
            match LibraryStore::open(home)
                .and_then(|s| export_store_to_okf_bundle(&s, out_dir, name))
            {
                Ok(rep) => ok(
                    "okf.export",
                    json!(rep),
                    format!(
                        "Exported {} OKF concepts to {}",
                        rep.concepts_written,
                        rep.output_dir.display()
                    ),
                ),
                Err(err) => fail("okf.export", err.to_string()),
            }
        }
    }
}

pub(crate) fn run_obsidian(home: &Path, action: &ObsidianAction, dry_run: bool) -> Outcome {
    match action {
        ObsidianAction::Scan { vault } => match scan_obsidian_vault(vault) {
            Ok(scan) => {
                let msg = format!(
                    "Obsidian '{}': {} notes, {} canvases, {} unresolved links",
                    scan.info.vault_name,
                    scan.notes.len(),
                    scan.canvases.len(),
                    scan.unresolved_links.len()
                );
                ok("obsidian.scan", json!(scan), msg)
            }
            Err(err) => fail("obsidian.scan", err.to_string()),
        },
        ObsidianAction::Sync { vault, save } => {
            if dry_run {
                return ok(
                    "obsidian.sync",
                    json!({ "dry_run": true, "vault": vault, "save": save }),
                    format!("Would sync Obsidian vault {}", vault.display()),
                );
            }
            match LibraryStore::open(home)
                .and_then(|s| sync_obsidian_vault_into_store(&s, vault, *save))
            {
                Ok(rep) => ok(
                    "obsidian.sync",
                    json!(rep),
                    format!(
                        "Synced Obsidian '{}': {} notes, {} canvases, {} resolved backlinks",
                        rep.vault_name, rep.notes_indexed, rep.canvases_indexed, rep.resolved_links
                    ),
                ),
                Err(err) => fail("obsidian.sync", err.to_string()),
            }
        }
        ObsidianAction::Export { out_dir, name } => {
            if dry_run {
                return ok(
                    "obsidian.export",
                    json!({ "dry_run": true, "out_dir": out_dir, "name": name }),
                    format!("Would export Obsidian vault to {}", out_dir.display()),
                );
            }
            match LibraryStore::open(home)
                .and_then(|s| export_store_to_obsidian_vault(&s, out_dir, name))
            {
                Ok(rep) => ok(
                    "obsidian.export",
                    json!(rep),
                    format!(
                        "Exported {} Obsidian notes to {}",
                        rep.notes_written,
                        rep.output_dir.display()
                    ),
                ),
                Err(err) => fail("obsidian.export", err.to_string()),
            }
        }
    }
}
