//! CLI argument and subcommand definitions for `ga-library`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::adapters_cmd::{ObsidianAction, OkfAction, OsmAction};
use crate::bag_cmd::BagAction;
use crate::note_cmd::NoteAction;
use crate::retrieval_cmd::{CasAction, EmbedAction, GraphAction, IndexAction};
use crate::settings_cmd::SettingsAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum OutputFormat {
    Human,
    Json,
    Plain,
}

#[derive(Debug, Parser)]
#[command(
    name = "ga-library",
    version,
    about = "Reusable Genesis local-first library catalog, Library of Congress archive scanner, Bookshelf engine, and Curated Salon surface"
)]
pub(crate) struct Cli {
    /// Emit canonical `genesis.cli/v1` JSON envelope on stdout.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Output format (`human`, `json`, `plain`).
    #[arg(long, global = true, value_enum, default_value_t = OutputFormat::Human)]
    pub(crate) format: OutputFormat,
    /// Custom library root directory (defaults to `$GA_LIBRARY_HOME` or `~/.local/share/ga-library`).
    #[arg(long, global = true)]
    pub(crate) home: Option<PathBuf>,
    /// Compute plan without mutating disk files.
    #[arg(long, global = true)]
    pub(crate) dry_run: bool,
    #[command(subcommand)]
    pub(crate) command: Option<Commands>,
}

/// Boxed arguments for `list` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct ListArgs {
    #[arg(long)]
    pub(crate) category: Option<String>,
    #[arg(long)]
    pub(crate) status: Option<String>,
    #[arg(long)]
    pub(crate) lc: Option<String>,
    #[arg(long)]
    pub(crate) tag: Option<String>,
    #[arg(long)]
    pub(crate) collection: Option<String>,
    #[arg(long, default_value = "")]
    pub(crate) query: String,
    #[arg(long)]
    pub(crate) sort: Option<String>,
    #[arg(long)]
    pub(crate) view: Option<String>,
    #[arg(long, default_value_t = 0)]
    pub(crate) page: usize,
}

/// Boxed arguments for `register` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct RegisterArgs {
    pub(crate) file: PathBuf,
    #[arg(long)]
    pub(crate) title: Option<String>,
    #[arg(long)]
    pub(crate) author: Option<String>,
    #[arg(long)]
    pub(crate) tag: Vec<String>,
    #[arg(long)]
    pub(crate) collection: Vec<String>,
    #[arg(long)]
    pub(crate) lc: Option<String>,
}

/// Boxed arguments for `edit` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct EditArgs {
    /// Item ID (`blake3:...`) or unambiguous prefix.
    pub(crate) id: String,
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Replace authors list (repeatable).
    #[arg(long)]
    pub(crate) author: Vec<String>,
    #[arg(long)]
    pub(crate) lc: Option<String>,
    #[arg(long)]
    pub(crate) call_number: Option<String>,
    #[arg(long)]
    pub(crate) favorite: Option<bool>,
    #[arg(long)]
    pub(crate) add_tag: Vec<String>,
    #[arg(long)]
    pub(crate) remove_tag: Vec<String>,
    #[arg(long)]
    pub(crate) add_collection: Vec<String>,
    #[arg(long)]
    pub(crate) remove_collection: Vec<String>,
}

/// Boxed arguments for `retrieve` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct RetrieveArgs {
    /// Natural-language query, identifier, `page://` URI, or CAS hash.
    pub(crate) query: Option<String>,
    /// Retrieval mode (`auto`, `bm25`, `vector`, `graph`, `hybrid`, `cas`, `page`).
    #[arg(long, default_value = "auto")]
    pub(crate) mode: String,
    /// Optional custom query embedding JSON array (e.g. `[0.1, 0.9, 0.0]`).
    #[arg(long)]
    pub(crate) vector_json: Option<String>,
    /// Optional explicit embedding model name.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Maximum hits to return.
    #[arg(long, default_value_t = 10)]
    pub(crate) limit: usize,
    /// Optional character budget across returned passage snippets.
    #[arg(long)]
    pub(crate) budget_chars: Option<usize>,
    /// Optional Library of Congress section filter (`A`–`Z`).
    #[arg(long)]
    pub(crate) lc: Option<String>,
    /// Optional tag filter.
    #[arg(long)]
    pub(crate) tag: Option<String>,
    /// Optional collection filter.
    #[arg(long)]
    pub(crate) collection: Option<String>,
    /// Optional persisted Reading Bag name (`default` or custom name) to scope retrieval.
    #[arg(long)]
    pub(crate) bag: Option<String>,
    /// Optional loopback HTTP embedding endpoint to embed `query` on the fly.
    #[arg(long)]
    pub(crate) embed_endpoint: Option<String>,
    /// Optional local embedding command to embed `query` on the fly.
    #[arg(long)]
    pub(crate) embed_command: Option<String>,
    /// Allow non-loopback `--embed-endpoint` URLs.
    #[arg(long)]
    pub(crate) allow_remote: bool,
    /// Pure RRF smoothing constant (`60.0` default).
    #[arg(long, default_value_t = 60.0)]
    pub(crate) rrf_k: f64,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Commands {
    /// Emit machine-readable capability map and schema versions.
    Describe,
    /// Readiness check (exits 0 when library storage is healthy).
    Health,
    /// Show library root paths and inventory summary.
    Status,
    /// Print SemVer, Rust edition, and schema version.
    Version,
    /// Read-only diagnostics over catalog storage and LC taxonomy.
    Doctor,
    /// Emit JSON Schema for `genesis.cli/v1`.
    Schema,
    /// Generate shell completions (`bash`, `zsh`, `fish`).
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Sync configured folders and Library of Congress archives into the catalog.
    Sync {
        /// Optional path to `library-taxonomy.json` (version 1).
        #[arg(long)]
        taxonomy: Option<PathBuf>,
        /// Additional document root folders to scan (repeatable).
        #[arg(long)]
        root: Vec<PathBuf>,
        /// Persist `--root` folders into `sync.json`.
        #[arg(long)]
        save: bool,
    },
    /// Filter, search, and paginate cataloged items.
    List(Box<ListArgs>),
    /// Register one local file directly into the catalog.
    Register(Box<RegisterArgs>),
    /// Edit bibliographic and curation metadata on an existing catalog item.
    Edit(Box<EditArgs>),
    /// Remove an item from the catalog, bags, annotations, and retrieval indices (source file stays on disk).
    Remove {
        /// Item ID (`blake3:...`) or unambiguous prefix.
        id: String,
    },
    /// Register a watched local folder into `sync.json`.
    AddFolder { dir: PathBuf },
    /// Poll saved sync sources and auto-ingest new or changed documents (bounded; Ctrl-C stops).
    Watch {
        /// Polling interval in seconds (clamped to `1..=86400`).
        #[arg(long, default_value_t = 10)]
        interval_secs: u64,
        /// Stop after this many ticks (runs until interrupted when omitted).
        #[arg(long)]
        max_ticks: Option<u64>,
    },
    /// Classify a document title/tags into a canonical Library of Congress section (`A`/`H`/`Q`/`T`/`Z`).
    Classify {
        title: String,
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Emit an OPDS 1.2 Atom XML acquisition feed for the local catalog.
    Opds {
        #[arg(long, default_value = "http://127.0.0.1:47820")]
        base_url: String,
    },
    /// Render an optional Library of Congress 3×5 Card Catalog record for a cataloged item.
    Card {
        /// Item ID (`blake3:...`), ID prefix, or exact title.
        id: String,
    },
    /// Extract (or read from cache) the embedded EPUB/CBZ cover image for a cataloged item.
    Cover {
        /// Item ID (`blake3:...`) or unambiguous prefix.
        id: String,
        /// Optional file path to copy the cover image bytes to.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Google Open Knowledge Format (OKF) bundle scan, validation, sync, and export.
    Okf {
        #[command(subcommand)]
        action: OkfAction,
    },
    /// Obsidian Vault scan, sync, and export.
    Obsidian {
        #[command(subcommand)]
        action: ObsidianAction,
    },
    /// Single-binary Genesis OSM Edge (`genesis-osm`) & KO v6.0 operations.
    Osm {
        #[command(subcommand)]
        action: OsmAction,
    },
    /// Agent-optimized multi-modal retrieval (zero-config Auto RRF, BM25, Vector, Graph, CAS, Page Index).
    Retrieve(Box<RetrieveArgs>),
    /// List structured `page://<doc>/p<N>` outlines for an item ("list then open").
    Pages {
        /// Item ID (`blake3:...`) or prefix.
        id: String,
    },
    /// Open one indexed page passage by its exact `page://` URI.
    Page {
        /// Exact `page://<doc>/p<N>` URI.
        uri: String,
    },
    /// Content-Addressed Storage (CAS) BLAKE3/SHA-256 lookup and integrity verification.
    Cas {
        #[command(subcommand)]
        action: CasAction,
    },
    /// Knowledge Graph neighborhood traversal, backlinks, shortest paths, and RDF N-Triples.
    Graph {
        #[command(subcommand)]
        action: GraphAction,
    },
    /// Custom source-linked embedding ingestion, model listing, and KO-aligned JSONL export.
    Embed {
        #[command(subcommand)]
        action: EmbedAction,
    },
    /// Retrieval index inventory stats and deterministic rebuild.
    Index {
        #[command(subcommand)]
        action: IndexAction,
    },
    /// Configure unified Genesis settings (theme, font, font size, keybindings, and per-type openers).
    Settings {
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },
    /// List all available Evening Bookshop, Genesis, Flexoki, and GenTerm themes.
    Themes,
    /// List effective keyboard bindings and Ctrl+K / Cmd+K Command Palette actions.
    Keybindings,
    /// Open a cataloged document using the configured opener app for its primary type.
    Open {
        /// Item ID (`blake3:...`), ID prefix, or exact title.
        id: String,
        /// Optional one-shot application override for this launch.
        #[arg(long)]
        app: Option<String>,
    },
    /// Manage persisted Reading Table Bags and export OKF v0.2, Obsidian, OSM, or Context Packs.
    Bag {
        #[command(subcommand)]
        action: BagAction,
    },
    /// Manage provenance-linked reader highlights, marginalia notes, quotes, and bookmarks.
    Note {
        #[command(subcommand)]
        action: NoteAction,
    },
    /// Run the native newline-delimited JSON-RPC 2.0 stdio MCP server (`ga-library mcp`).
    Mcp,
}
