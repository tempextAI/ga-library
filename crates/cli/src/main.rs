//! `ga-library` CLI with canonical `genesis.cli/v1` JSON envelope and exit codes `0..=2`.

mod adapters_cmd;
mod bag_cmd;
mod catalog_cmd;
mod cli_args;
mod embed_provider;
mod mcp_cmd;
mod note_cmd;
mod osm_cmd;
mod retrieval_cmd;
mod settings_cmd;
mod watch_cmd;

use std::io;
use std::path::Path;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use clap_complete::generate;
use ga_library_core::{
    CANONICAL_LOC_SECTIONS, LibraryStore, build_opds_feed_with_covers, classify_lc_section,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::adapters_cmd::{run_card, run_obsidian, run_okf, run_osm};
use crate::bag_cmd::run_bag;
use crate::catalog_cmd::{
    cmd_add_folder, cmd_cover, cmd_edit, cmd_list, cmd_register, cmd_remove, cmd_sync,
};
use crate::cli_args::{Cli, Commands, OutputFormat};
use crate::note_cmd::run_note;
use crate::retrieval_cmd::{
    run_cas, run_embed, run_graph, run_index, run_page, run_pages, run_retrieve,
};
use crate::settings_cmd::{
    SettingsAction, run_keybindings, run_open_item, run_settings, run_themes,
};

const EXIT_OK: u8 = 0;
const EXIT_ERROR: u8 = 2;

#[derive(Debug, Serialize)]
struct CliEnvelope {
    schema: &'static str,
    tool: &'static str,
    version: &'static str,
    command: String,
    status: &'static str,
    exit_code: u8,
    payload: Value,
    errors: Vec<String>,
}

pub(crate) struct Outcome {
    command: String,
    exit_code: u8,
    payload: Value,
    human: String,
    errors: Vec<String>,
}

fn main() -> ExitCode {
    let filtered_args: Vec<std::ffi::OsString> = std::env::args_os()
        .enumerate()
        .filter(|(idx, arg)| *idx == 0 || !arg.to_string_lossy().starts_with("-psn_"))
        .map(|(_, arg)| arg)
        .collect();
    let cli = Cli::parse_from(filtered_args);
    let Some(command) = cli.command.as_ref() else {
        let mut cmd = Cli::command();
        if let Err(err) = cmd.print_help() {
            eprintln!("ga-library: {err}");
            return ExitCode::from(EXIT_ERROR);
        }
        println!();
        return ExitCode::from(EXIT_OK);
    };
    if let Commands::Completions { shell } = command {
        let mut cmd = Cli::command();
        generate(*shell, &mut cmd, "ga-library", &mut io::stdout());
        return ExitCode::from(EXIT_OK);
    }
    if matches!(command, Commands::Mcp) {
        let root = cli
            .home
            .clone()
            .unwrap_or_else(LibraryStore::default_root_dir);
        let outcome = mcp_cmd::run_mcp_stdio(&root);
        if outcome.exit_code != EXIT_OK {
            for err in &outcome.errors {
                eprintln!("ga-library mcp: {err}");
            }
        }
        return ExitCode::from(outcome.exit_code);
    }
    let outcome = run(&cli, command);
    let as_json = cli.json || cli.format == OutputFormat::Json;
    if as_json {
        let env = CliEnvelope {
            schema: "genesis.cli/v1",
            tool: "ga-library",
            version: env!("CARGO_PKG_VERSION"),
            command: outcome.command,
            status: if outcome.exit_code == EXIT_OK {
                "ok"
            } else {
                "error"
            },
            exit_code: outcome.exit_code,
            payload: outcome.payload,
            errors: outcome.errors,
        };
        if let Ok(text) = serde_json::to_string_pretty(&env) {
            println!("{text}");
        }
    } else if outcome.exit_code == EXIT_OK {
        if !outcome.human.is_empty() {
            println!("{}", outcome.human);
        }
    } else {
        for err in &outcome.errors {
            eprintln!("ga-library: {err}");
        }
    }
    ExitCode::from(outcome.exit_code)
}

fn run(cli: &Cli, command: &Commands) -> Outcome {
    let root = cli
        .home
        .clone()
        .unwrap_or_else(LibraryStore::default_root_dir);
    if let Some(res) = run_meta_and_catalog_command(cli, &root, command) {
        return res;
    }
    run_retrieval_and_control_command(cli, &root, command)
}

fn run_meta_and_catalog_command(cli: &Cli, root: &Path, command: &Commands) -> Option<Outcome> {
    match command {
        Commands::Describe => Some(ok(
            "describe",
            json!({
                "tool": "ga-library",
                "version": env!("CARGO_PKG_VERSION"),
                "lc_sections": CANONICAL_LOC_SECTIONS,
                "view_modes": ["grid", "spine_stacks", "table", "card_catalog"],
                "surface_mode": "headless",
                "command_palette": "Ctrl+K / Cmd+K",
                "default_opener": "ga-reader",
                "okf_spec": "0.2",
                "themes_count": ga_library_core::available_themes().len(),
                "keybindings_count": ga_library_core::default_keybindings().len(),
                "adapters": ["lc_card_catalog", "digital_publishing_metadata", "google_okf_v0_2", "obsidian_vault", "osm_edge_ko_v6"],
                "retrieval_modalities": ["cas", "page_index", "pdf_text", "bm25", "custom_embeddings", "knowledge_graph", "hybrid_rrf"],
                "mcp_stdio": true,
                "mcp_tools_count": ga_library_core::list_library_tools().len(),
                "crates": ["ga-library-core", "ga-library-server", "ga-library"],
            }),
            "ga-library — reusable local-first catalog, LC Card Catalog, OKF v0.2, Obsidian, OSM-Edge & Curated Salon",
        )),
        Commands::Health => Some(match LibraryStore::open_readonly(root) {
            Ok(_) => ok("health", json!({ "healthy": true }), "healthy"),
            Err(err) => fail("health", err.to_string()),
        }),
        Commands::Status => Some(
            match LibraryStore::open_readonly(root).and_then(|s| s.summary()) {
                Ok(sum) => ok(
                    "status",
                    json!(sum),
                    format!("{} items ({} bytes)", sum.item_count, sum.total_item_bytes),
                ),
                Err(err) => fail("status", err.to_string()),
            },
        ),
        Commands::Version => Some(ok(
            "version",
            json!({ "version": env!("CARGO_PKG_VERSION"), "edition": "2024", "schema": "genesis.cli/v1" }),
            format!("ga-library {}", env!("CARGO_PKG_VERSION")),
        )),
        Commands::Doctor => Some(
            match LibraryStore::open_readonly(root).and_then(|store| {
                let entries = store.list_entries()?.len();
                let sources = store.list_sync_sources()?.len();
                Ok((entries, sources))
            }) {
                Ok((entries, sources)) => ok(
                    "doctor",
                    json!({ "root_dir": root, "entries": entries, "sync_sources": sources, "ok": true }),
                    format!("doctor ok: {entries} items, {sources} sync sources"),
                ),
                Err(err) => fail("doctor", err.to_string()),
            },
        ),
        Commands::Schema => Some(ok(
            "schema",
            json!({ "$schema": "https://json-schema.org/draft/2020-12/schema", "title": "genesis.cli/v1" }),
            "genesis.cli/v1",
        )),
        Commands::Completions { .. } => Some(ok("completions", json!({}), "")),
        Commands::Sync {
            taxonomy,
            root: extra_roots,
            save,
        } => Some(cmd_sync(
            root,
            taxonomy.as_deref(),
            extra_roots,
            *save,
            cli.dry_run,
        )),
        Commands::List(args) => Some(cmd_list(
            root,
            args.category.as_deref(),
            args.status.as_deref(),
            args.lc.as_deref(),
            args.tag.as_deref(),
            args.collection.as_deref(),
            &args.query,
            args.sort.as_deref(),
            args.view.as_deref(),
            args.page,
        )),
        Commands::Register(args) => Some(cmd_register(
            root,
            &args.file,
            args.title.as_deref(),
            args.author.as_deref(),
            &args.tag,
            &args.collection,
            args.lc.as_deref(),
            cli.dry_run,
        )),
        Commands::Edit(args) => Some(cmd_edit(
            root,
            &args.id,
            args.title.as_deref(),
            &args.author,
            args.lc.as_deref(),
            args.call_number.as_deref(),
            args.favorite,
            &args.add_tag,
            &args.remove_tag,
            &args.add_collection,
            &args.remove_collection,
            cli.dry_run,
        )),
        Commands::Remove { id } => Some(cmd_remove(root, id, cli.dry_run)),
        Commands::AddFolder { dir } => Some(cmd_add_folder(root, dir, cli.dry_run)),
        Commands::Watch {
            interval_secs,
            max_ticks,
        } => Some(watch_cmd::run_watch(
            root,
            *interval_secs,
            *max_ticks,
            cli.dry_run,
        )),
        Commands::Classify { title, tag } => {
            let group = tag.first().map(String::as_str).unwrap_or("cli");
            let (section, call, collection) = classify_lc_section(group, title, None);
            Some(ok(
                "classify",
                json!({ "title": title, "lc_section": section, "call_number": call, "collection": collection }),
                format!("{section} ({call})"),
            ))
        }
        Commands::Opds { base_url } => Some(match LibraryStore::open(root) {
            Ok(store) => match store.list_entries() {
                Ok(entries) => {
                    let covers: std::collections::BTreeMap<String, String> = entries
                        .iter()
                        .filter_map(|e| {
                            store
                                .cached_cover(&e.book_id)
                                .ok()
                                .flatten()
                                .map(|c| (e.book_id.as_str().to_string(), c.media_type))
                        })
                        .collect();
                    let xml = build_opds_feed_with_covers(
                        "ga-library Catalog",
                        &entries,
                        base_url,
                        "",
                        &covers,
                    );
                    ok(
                        "opds",
                        json!({ "entry_count": entries.len(), "cover_count": covers.len(), "xml": xml }),
                        xml,
                    )
                }
                Err(err) => fail("opds", err.to_string()),
            },
            Err(err) => fail("opds", err.to_string()),
        }),
        _ => None,
    }
}

fn run_retrieval_and_control_command(cli: &Cli, root: &Path, command: &Commands) -> Outcome {
    match command {
        Commands::Card { id } => run_card(root, id),
        Commands::Cover { id, out } => cmd_cover(root, id, out.as_deref(), cli.dry_run),
        Commands::Okf { action } => run_okf(root, action, cli.dry_run),
        Commands::Obsidian { action } => run_obsidian(root, action, cli.dry_run),
        Commands::Osm { action } => run_osm(root, action, cli.dry_run),
        Commands::Retrieve(args) => run_retrieve(
            root,
            args.query.as_deref(),
            &args.mode,
            args.vector_json.as_deref(),
            args.model.as_deref(),
            args.limit,
            args.budget_chars,
            args.lc.as_deref(),
            args.tag.as_deref(),
            args.collection.as_deref(),
            args.bag.as_deref(),
            args.embed_endpoint.as_deref(),
            args.embed_command.as_deref(),
            args.allow_remote,
            args.rrf_k,
        ),
        Commands::Pages { id } => run_pages(root, id),
        Commands::Page { uri } => run_page(root, uri),
        Commands::Cas { action } => run_cas(root, action),
        Commands::Graph { action } => run_graph(root, action),
        Commands::Embed { action } => run_embed(root, action, cli.dry_run),
        Commands::Index { action } => run_index(root, action),
        Commands::Settings { action } => {
            let act = action.as_ref().unwrap_or(&SettingsAction::Show);
            run_settings(root, cli.dry_run, act)
        }
        Commands::Themes => run_themes(root),
        Commands::Keybindings => run_keybindings(root),
        Commands::Open { id, app } => run_open_item(root, cli.dry_run, id, app.as_deref()),
        Commands::Bag { action } => run_bag(root, action),
        Commands::Note { action } => run_note(root, action),
        Commands::Mcp => mcp_cmd::run_mcp_stdio(root),
        _ => fail("cli", "unhandled command variant".to_string()),
    }
}

pub(crate) fn ok(command: &str, payload: Value, human: impl Into<String>) -> Outcome {
    Outcome {
        command: command.to_string(),
        exit_code: EXIT_OK,
        payload,
        human: human.into(),
        errors: Vec::new(),
    }
}

pub(crate) fn fail(command: &str, error: String) -> Outcome {
    Outcome {
        command: command.to_string(),
        exit_code: EXIT_ERROR,
        payload: json!({}),
        human: String::new(),
        errors: vec![error],
    }
}
