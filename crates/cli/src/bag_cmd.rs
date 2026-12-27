//! CLI subcommands for persistent **Reading Table Bags** (`ga-library bag`):
//! `show`, `list`, `add`, `remove`, `clear`, `export-okf`, `export-obsidian`,
//! `export-osm`, and `context-pack`.

use std::fs;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use ga_library_core::{
    DEFAULT_CONTEXT_PACK_BUDGET_CHARS, LibraryStore, OSM_EDGE_DEFAULT_PARTITION, RetrievalEngine,
};
use serde_json::json;

use crate::{Outcome, fail, ok};

#[derive(Debug, Subcommand)]
pub(crate) enum BagAction {
    /// Inspect one Reading Bag (default `"default"`) with resolved catalog entries.
    Show {
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
    },
    /// List all persisted Reading Bags.
    List,
    /// Add one cataloged item ID (or unambiguous prefix) to a Reading Bag.
    Add {
        /// Catalog item ID (`blake3:...`) or prefix.
        item_id: String,
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove one cataloged item ID (or prefix) from a Reading Bag.
    Remove {
        /// Catalog item ID (`blake3:...`) or prefix.
        item_id: String,
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove all items from a Reading Bag.
    Clear {
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
    },
    /// Export a Reading Bag to a dual-conformant Google OKF v0.2 bundle.
    ExportOkf {
        /// Destination bundle directory.
        out_dir: PathBuf,
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
        /// Optional OKF bundle title.
        #[arg(long)]
        bundle_name: Option<String>,
    },
    /// Export a Reading Bag to an Obsidian Vault with `Home.md` MOC.
    ExportObsidian {
        /// Destination vault directory.
        out_dir: PathBuf,
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
        /// Optional Obsidian vault title.
        #[arg(long)]
        vault_name: Option<String>,
    },
    /// Export a Reading Bag to a Genesis OSM Edge KO v6.0 bundle.
    ExportOsm {
        /// Destination bundle directory.
        out_dir: PathBuf,
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
        /// Partition ID (`>= 0x10000`).
        #[arg(long, default_value_t = OSM_EDGE_DEFAULT_PARTITION)]
        partition: u64,
    },
    /// Build a provenance-verified budgeted Agent Context Pack from a Reading Bag.
    ContextPack {
        /// Optional bag name (defaults to `"default"`).
        #[arg(long)]
        name: Option<String>,
        /// Optional focus query to rank passages via pure RRF.
        #[arg(long)]
        query: Option<String>,
        /// Character budget across packed passages.
        #[arg(long, default_value_t = DEFAULT_CONTEXT_PACK_BUDGET_CHARS)]
        budget_chars: usize,
        /// Optional Markdown output file path.
        #[arg(long)]
        out_md: Option<PathBuf>,
    },
}

pub(crate) fn run_bag(home: &Path, action: &BagAction) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("bag", err.to_string()),
    };
    match action {
        BagAction::Show { name } => match store.resolve_reading_bag_entries(name.as_deref()) {
            Ok((bag, entries)) => ok(
                "bag show",
                json!({ "bag": bag, "count": entries.len(), "entries": entries }),
                format!("Reading Bag '{}' holds {} item(s)", bag.name, entries.len()),
            ),
            Err(err) => fail("bag show", err.to_string()),
        },
        BagAction::List => match store.list_reading_bags() {
            Ok(bags) => ok(
                "bag list",
                json!({ "count": bags.len(), "bags": bags }),
                format!("{} persisted Reading Bag(s)", bags.len()),
            ),
            Err(err) => fail("bag list", err.to_string()),
        },
        BagAction::Add { item_id, name } => {
            match store.add_to_reading_bag(name.as_deref(), item_id) {
                Ok(bag) => ok(
                    "bag add",
                    json!({ "bag": bag }),
                    format!(
                        "Reading Bag '{}' now holds {} item(s)",
                        bag.name,
                        bag.item_ids.len()
                    ),
                ),
                Err(err) => fail("bag add", err.to_string()),
            }
        }
        BagAction::Remove { item_id, name } => {
            match store.remove_from_reading_bag(name.as_deref(), item_id) {
                Ok(bag) => ok(
                    "bag remove",
                    json!({ "bag": bag }),
                    format!(
                        "Reading Bag '{}' now holds {} item(s)",
                        bag.name,
                        bag.item_ids.len()
                    ),
                ),
                Err(err) => fail("bag remove", err.to_string()),
            }
        }
        BagAction::Clear { name } => match store.clear_reading_bag(name.as_deref()) {
            Ok(bag) => ok(
                "bag clear",
                json!({ "bag": bag }),
                format!("Cleared Reading Bag '{}'", bag.name),
            ),
            Err(err) => fail("bag clear", err.to_string()),
        },
        BagAction::ExportOkf {
            out_dir,
            name,
            bundle_name,
        } => {
            match store.export_reading_bag_to_okf(name.as_deref(), out_dir, bundle_name.as_deref())
            {
                Ok(rep) => ok(
                    "bag export-okf",
                    json!(rep),
                    format!(
                        "Exported {} OKF v0.2 concept(s) to {}",
                        rep.concepts_written,
                        rep.output_dir.display()
                    ),
                ),
                Err(err) => fail("bag export-okf", err.to_string()),
            }
        }
        BagAction::ExportObsidian {
            out_dir,
            name,
            vault_name,
        } => match store.export_reading_bag_to_obsidian(
            name.as_deref(),
            out_dir,
            vault_name.as_deref(),
        ) {
            Ok(rep) => ok(
                "bag export-obsidian",
                json!(rep),
                format!(
                    "Exported {} Obsidian note(s) to {}",
                    rep.notes_written,
                    rep.output_dir.display()
                ),
            ),
            Err(err) => fail("bag export-obsidian", err.to_string()),
        },
        BagAction::ExportOsm {
            out_dir,
            name,
            partition,
        } => {
            match store.export_reading_bag_to_osm_bundle(name.as_deref(), out_dir, Some(*partition))
            {
                Ok(rep) => ok(
                    "bag export-osm",
                    json!(rep),
                    format!(
                        "Exported {} KO v6.0 node(s) ({} edges) to {}",
                        rep.node_count,
                        rep.edge_count,
                        rep.bundle_dir.display()
                    ),
                ),
                Err(err) => fail("bag export-osm", err.to_string()),
            }
        }
        BagAction::ContextPack {
            name,
            query,
            budget_chars,
            out_md,
        } => {
            let mut engine = match RetrievalEngine::open_synced(&store) {
                Ok(e) => e,
                Err(err) => return fail("bag context-pack", err.to_string()),
            };
            let pack = match store.build_reading_bag_context_pack(
                &mut engine,
                name.as_deref(),
                query.as_deref(),
                Some(*budget_chars),
            ) {
                Ok(p) => p,
                Err(err) => return fail("bag context-pack", err.to_string()),
            };
            let markdown = pack.render_markdown();
            if let Some(md_path) = out_md {
                if let Some(parent) = md_path.parent()
                    && !parent.as_os_str().is_empty()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    return fail("bag context-pack", err.to_string());
                }
                if let Err(err) = fs::write(md_path, markdown.as_bytes()) {
                    return fail("bag context-pack", err.to_string());
                }
            }
            let summary = format!(
                "Built Context Pack '{}' ({} source(s), {} passage(s), {}/{} chars)",
                pack.bag_name,
                pack.sources.len(),
                pack.passages.len(),
                pack.budget_chars_used,
                pack.budget_chars
            );
            ok(
                "bag context-pack",
                json!({ "pack": pack, "markdown": markdown, "out_md": out_md }),
                summary,
            )
        }
    }
}
