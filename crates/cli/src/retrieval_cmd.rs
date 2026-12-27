//! CLI subcommands for agent-optimized multi-modal retrieval:
//! `retrieve`, `pages`, `page`, `cas`, `graph`, `embed`, and `index`.

use std::path::{Path, PathBuf};

use clap::Subcommand;
use ga_library_core::{
    CasIntegrityStatus, DEFAULT_RRF_K, EmbeddingProvider, LibraryStore, RetrievalEngine,
    RetrievalMode, RetrieveRequest, VectorMetric,
};
use serde::Deserialize;
use serde_json::json;

use crate::embed_provider::{CommandEmbeddingProvider, LocalHttpEmbeddingProvider};
use crate::{Outcome, fail, ok};

#[derive(Debug, Subcommand)]
pub(crate) enum CasAction {
    /// O(1) lookup by `blake3:...`, `sha256:...`, 64-hex digest, or >=8-char prefix.
    Lookup {
        /// Digest, prefix, or item ID.
        query: String,
    },
    /// Cryptographically verify on-disk file bytes against recorded BLAKE3 digests.
    Verify {
        /// Optional specific item ID or hash (verifies entire catalog when omitted).
        #[arg(long)]
        item: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum GraphAction {
    /// Explore k-hop typed neighbors around a document, author, subject, or LC node.
    Neighbors {
        node_id: String,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long)]
        rel: Option<String>,
    },
    /// List incoming edges pointing to a node.
    Backlinks { node_id: String },
    /// Find the shortest hop path between two graph nodes.
    Path {
        from: String,
        to: String,
        #[arg(long, default_value_t = 4)]
        max_depth: usize,
    },
    /// Export the library knowledge graph as standard RDF N-Triples.
    Ntriples,
}

/// Boxed arguments for `embed upsert` (`MEM-ALLOC-003`).
#[derive(Debug, clap::Args)]
pub(crate) struct EmbedUpsertArgs {
    /// Catalog item ID (`blake3:...`) or prefix.
    #[arg(long)]
    pub(crate) item: String,
    /// Optional exact `page://` URI for passage-level embedding.
    #[arg(long)]
    pub(crate) page_uri: Option<String>,
    /// Custom embedding model identifier (e.g. `nomic-embed-text-v1.5`).
    #[arg(long)]
    pub(crate) model: String,
    /// Similarity metric (`cosine`, `dot`, or `l2`).
    #[arg(long, default_value = "cosine")]
    pub(crate) metric: String,
    /// Optional 64-hex model SHA-256 provenance.
    #[arg(long)]
    pub(crate) model_sha256: Option<String>,
    /// JSON float array (e.g. `[0.1, 0.9, 0.0]`).
    #[arg(long)]
    pub(crate) vector_json: String,
}

/// Boxed arguments for `embed run` (`MEM-ALLOC-003`).
#[derive(Debug, clap::Args)]
pub(crate) struct EmbedRunArgs {
    /// Model name sent to the local embedder and recorded in vector provenance.
    #[arg(long)]
    pub(crate) model: String,
    /// Loopback HTTP embedding endpoint (Ollama `/api/embed` or OpenAI `/v1/embeddings`).
    #[arg(long)]
    pub(crate) endpoint: Option<String>,
    /// Local command line reading `{"model","texts"}` JSON on stdin and returning `{"vectors":[[...]]}`.
    #[arg(long)]
    pub(crate) command: Option<String>,
    /// Similarity metric (`cosine`, `dot`, or `l2`).
    #[arg(long, default_value = "cosine")]
    pub(crate) metric: String,
    /// Optional 64-hex model SHA-256 provenance.
    #[arg(long)]
    pub(crate) model_sha256: Option<String>,
    /// Explicitly allow non-loopback HTTP endpoint URLs.
    #[arg(long)]
    pub(crate) allow_remote: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum EmbedAction {
    /// Upsert one custom source-linked embedding vector for a cataloged item or page.
    Upsert(Box<EmbedUpsertArgs>),
    /// Batch-ingest custom embeddings from a JSONL file (one JSON object per line).
    Batch {
        /// Path to JSONL file containing `{item_id, page_uri?, model, metric?, vector}`.
        file: PathBuf,
    },
    /// Run a local L5 embedding provider (loopback HTTP or command) across all indexed pages.
    Run(Box<EmbedRunArgs>),
    /// List registered custom embedding models and dimensions.
    Models,
    /// Export stored source-linked embeddings as KO-aligned JSONL.
    Export,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IndexAction {
    /// Show retrieval index inventory stats (auto-syncs if catalog changed).
    Stats,
    /// Force a deterministic rebuild of CAS, Page Index, BM25, and Knowledge Graph.
    Rebuild,
}

#[derive(Debug, Deserialize)]
struct BatchEmbeddingRow {
    item_id: String,
    #[serde(default)]
    page_uri: Option<String>,
    model: String,
    #[serde(default)]
    metric: Option<String>,
    #[serde(default)]
    model_sha256: Option<String>,
    vector: Vec<f32>,
}

#[expect(clippy::too_many_arguments, reason = "CLI retrieve flag mapping")]
pub(crate) fn run_retrieve(
    home: &Path,
    query: Option<&str>,
    mode: &str,
    vector_json: Option<&str>,
    model: Option<&str>,
    limit: usize,
    budget_chars: Option<usize>,
    lc: Option<&str>,
    tag: Option<&str>,
    collection: Option<&str>,
    bag: Option<&str>,
    embed_endpoint: Option<&str>,
    embed_command: Option<&str>,
    allow_remote: bool,
    rrf_k: f64,
) -> Outcome {
    let parsed_mode = match RetrievalMode::parse_name(mode) {
        Some(m) => m,
        None => {
            return fail(
                "retrieve",
                format!(
                    "unknown retrieval mode '{mode}' (expected auto|bm25|vector|graph|hybrid|cas|page)"
                ),
            );
        }
    };
    let mut query_vector = match vector_json {
        Some(raw) => match serde_json::from_str::<Vec<f32>>(raw) {
            Ok(v) => Some(v),
            Err(err) => return fail("retrieve", format!("invalid --vector-json: {err}")),
        },
        None => None,
    };
    if query_vector.is_none() && (embed_endpoint.is_some() || embed_command.is_some()) {
        let q_text = query.unwrap_or("").trim();
        if !q_text.is_empty() {
            let model_name = model.unwrap_or("default");
            let embedded = match (embed_endpoint, embed_command) {
                (Some(ep), None) => LocalHttpEmbeddingProvider::connect(
                    ep,
                    model_name,
                    VectorMetric::Cosine,
                    None,
                    allow_remote,
                )
                .and_then(|p| p.embed_texts(&[q_text])),
                (None, Some(cmd)) => CommandEmbeddingProvider::from_command_line(
                    cmd,
                    model_name,
                    VectorMetric::Cosine,
                    None,
                )
                .and_then(|p| p.embed_texts(&[q_text])),
                _ => Err(ga_library_core::LibraryError::InvalidInput {
                    context: "retrieve".to_string(),
                    reason: "pass only one of --embed-endpoint or --embed-command".to_string(),
                }),
            };
            match embedded {
                Ok(mut vecs) => query_vector = vecs.pop(),
                Err(err) => return fail("retrieve", err.to_string()),
            }
        }
    }
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("retrieve", err.to_string()),
    };
    let mut engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("retrieve", err.to_string()),
    };
    let req = RetrieveRequest {
        query: query.unwrap_or("").to_string(),
        mode: parsed_mode,
        query_vector,
        embedding_model: model.map(str::to_owned),
        limit: limit.max(1),
        budget_chars,
        lc_section: lc.map(str::to_owned),
        tag: tag.map(str::to_owned),
        collection: collection.map(str::to_owned),
        item_ids: None,
        reading_bag: bag.map(str::to_owned),
        rrf_k: if rrf_k > 0.0 { rrf_k } else { DEFAULT_RRF_K },
    };
    match engine.retrieve(&store, &req) {
        Ok(resp) => {
            let human = if resp.hits.is_empty() {
                format!(
                    "0 hits ({}; modalities: {})",
                    resp.mode.wire_name(),
                    resp.modalities_used.join(",")
                )
            } else {
                resp.hits
                    .iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let loc = h.page_uri.as_deref().unwrap_or(h.item_id.as_str());
                        format!(
                            "{}. [{}] {} ({}) score={:.4}\n   {}",
                            i + 1,
                            loc,
                            h.title,
                            h.call_number,
                            h.score,
                            h.snippet
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            ok("retrieve", json!(resp), human)
        }
        Err(err) => fail("retrieve", err.to_string()),
    }
}

pub(crate) fn run_pages(home: &Path, item_id: &str) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("pages", err.to_string()),
    };
    let engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("pages", err.to_string()),
    };
    let items = engine.page_index.list_pages(item_id);
    let human = if items.is_empty() {
        format!("0 pages found for '{item_id}'")
    } else {
        items
            .iter()
            .map(|p| {
                format!(
                    "{} (p{}/{}, {} words) {}",
                    p.page_uri,
                    p.page_number,
                    p.total_pages,
                    p.word_count,
                    p.heading.as_deref().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    ok(
        "pages",
        json!({ "count": items.len(), "pages": items }),
        human,
    )
}

pub(crate) fn run_page(home: &Path, page_uri: &str) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("page", err.to_string()),
    };
    let engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("page", err.to_string()),
    };
    match engine.page_index.get_page(page_uri) {
        Ok(page) => ok("page", json!(page), page.text.clone()),
        Err(err) => fail("page", err.to_string()),
    }
}

pub(crate) fn run_cas(home: &Path, action: &CasAction) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("cas", err.to_string()),
    };
    let engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("cas", err.to_string()),
    };
    match action {
        CasAction::Lookup { query } => match engine.cas.lookup(query) {
            Some(entry) => ok(
                "cas.lookup",
                json!(entry),
                format!(
                    "{} blake3:{} ({} bytes) {}",
                    entry.title,
                    entry.blake3,
                    entry.size_bytes,
                    entry.source_path.display()
                ),
            ),
            None => fail("cas.lookup", format!("CAS entry '{query}' not found")),
        },
        CasAction::Verify { item } => {
            let reports = match item {
                Some(id) => match engine.cas.verify_item(id) {
                    Ok(r) => vec![r],
                    Err(err) => return fail("cas.verify", err.to_string()),
                },
                None => match engine.cas.verify_all() {
                    Ok(rs) => rs,
                    Err(err) => return fail("cas.verify", err.to_string()),
                },
            };
            let verified = reports
                .iter()
                .filter(|r| r.status == CasIntegrityStatus::Verified)
                .count();
            let mismatches = reports
                .iter()
                .filter(|r| matches!(r.status, CasIntegrityStatus::DigestMismatch { .. }))
                .count();
            let missing = reports
                .iter()
                .filter(|r| r.status == CasIntegrityStatus::MissingSource)
                .count();
            let all_ok = mismatches == 0 && missing == 0;
            let payload = json!({
                "checked": reports.len(),
                "verified": verified,
                "mismatches": mismatches,
                "missing": missing,
                "all_verified": all_ok,
                "reports": reports,
            });
            if all_ok {
                ok(
                    "cas.verify",
                    payload,
                    format!("CAS verified {verified}/{} items", reports.len()),
                )
            } else {
                Outcome {
                    command: "cas.verify".to_string(),
                    exit_code: 2,
                    payload,
                    human: String::new(),
                    errors: vec![format!(
                        "CAS integrity check failed: {mismatches} digest mismatches, {missing} missing sources"
                    )],
                }
            }
        }
    }
}

pub(crate) fn run_graph(home: &Path, action: &GraphAction) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("graph", err.to_string()),
    };
    let engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("graph", err.to_string()),
    };
    match action {
        GraphAction::Neighbors {
            node_id,
            depth,
            rel,
        } => match engine.graph.neighbors(node_id, *depth, rel.as_deref()) {
            Ok(ns) => ok(
                "graph.neighbors",
                json!({ "node_id": node_id, "depth": depth, "count": ns.len(), "neighbors": ns }),
                format!("Found {} neighbors within {} hops", ns.len(), depth),
            ),
            Err(err) => fail("graph.neighbors", err.to_string()),
        },
        GraphAction::Backlinks { node_id } => match engine.graph.backlinks(node_id) {
            Ok(edges) => ok(
                "graph.backlinks",
                json!({ "node_id": node_id, "count": edges.len(), "edges": edges }),
                format!("Found {} backlinks to {node_id}", edges.len()),
            ),
            Err(err) => fail("graph.backlinks", err.to_string()),
        },
        GraphAction::Path {
            from,
            to,
            max_depth,
        } => match engine.graph.shortest_path(from, to, *max_depth) {
            Ok(path) => ok(
                "graph.path",
                json!({ "from": from, "to": to, "found": path.is_some(), "path": path }),
                match &path {
                    Some(p) => p.join(" -> "),
                    None => "No path found within hop limit".to_string(),
                },
            ),
            Err(err) => fail("graph.path", err.to_string()),
        },
        GraphAction::Ntriples => {
            let nt = engine.graph.export_ntriples();
            let count = nt.lines().count();
            ok(
                "graph.ntriples",
                json!({ "triple_count": count, "ntriples": nt }),
                nt,
            )
        }
    }
}

pub(crate) fn run_embed(home: &Path, action: &EmbedAction, dry_run: bool) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("embed", err.to_string()),
    };
    let mut engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("embed", err.to_string()),
    };
    match action {
        EmbedAction::Upsert(args) => {
            let EmbedUpsertArgs {
                item,
                page_uri,
                model,
                metric,
                model_sha256,
                vector_json,
            } = args.as_ref();
            let parsed_metric = match VectorMetric::parse_name(metric) {
                Some(m) => m,
                None => return fail("embed.upsert", format!("unknown metric '{metric}'")),
            };
            let vector: Vec<f32> = match serde_json::from_str(vector_json) {
                Ok(v) => v,
                Err(err) => return fail("embed.upsert", format!("invalid --vector-json: {err}")),
            };
            if dry_run {
                return ok(
                    "embed.upsert",
                    json!({ "dry_run": true, "item": item, "model": model, "dims": vector.len() }),
                    format!("Would upsert {}-dim embedding for {item}", vector.len()),
                );
            }
            match engine.upsert_custom_embedding(
                item,
                page_uri.as_deref(),
                model,
                parsed_metric,
                model_sha256.clone(),
                vector,
            ) {
                Ok(rec) => ok(
                    "embed.upsert",
                    json!(rec),
                    format!(
                        "Stored vector {} ({}, {} dims)",
                        rec.vector_id,
                        rec.model,
                        rec.vector.len()
                    ),
                ),
                Err(err) => fail("embed.upsert", err.to_string()),
            }
        }
        EmbedAction::Batch { file } => {
            let raw = match ga_library_core::read_to_string_bounded(
                file,
                ga_library_core::MAX_JSON_STORE_BYTES,
                "embed.batch",
            ) {
                Ok(r) => r,
                Err(err) => return fail("embed.batch", err.to_string()),
            };
            let mut count = 0usize;
            for (idx, line) in raw.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let row: BatchEmbeddingRow = match serde_json::from_str(trimmed) {
                    Ok(r) => r,
                    Err(err) => {
                        return fail(
                            "embed.batch",
                            format!("line {} invalid JSON: {err}", idx + 1),
                        );
                    }
                };
                let metric = row
                    .metric
                    .as_deref()
                    .and_then(VectorMetric::parse_name)
                    .unwrap_or(VectorMetric::Cosine);
                if !dry_run
                    && let Err(err) = engine.upsert_custom_embedding(
                        &row.item_id,
                        row.page_uri.as_deref(),
                        &row.model,
                        metric,
                        row.model_sha256,
                        row.vector,
                    )
                {
                    return fail("embed.batch", format!("line {}: {err}", idx + 1));
                }
                count += 1;
            }
            ok(
                "embed.batch",
                json!({ "dry_run": dry_run, "ingested": count }),
                format!("Ingested {count} source-linked embeddings"),
            )
        }
        EmbedAction::Run(args) => {
            let EmbedRunArgs {
                model,
                endpoint,
                command,
                metric,
                model_sha256,
                allow_remote,
            } = args.as_ref();
            let parsed_metric = match VectorMetric::parse_name(metric) {
                Some(m) => m,
                None => return fail("embed.run", format!("unknown metric '{metric}'")),
            };
            if dry_run {
                return ok(
                    "embed.run",
                    json!({
                        "dry_run": true,
                        "model": model,
                        "pages": engine.page_index.len(),
                        "endpoint": endpoint,
                        "command": command,
                    }),
                    format!(
                        "Would embed {} indexed page(s) with model '{model}'",
                        engine.page_index.len()
                    ),
                );
            }
            let embedded = match (endpoint.as_deref(), command.as_deref()) {
                (Some(ep), None) => LocalHttpEmbeddingProvider::connect(
                    ep,
                    model,
                    parsed_metric,
                    model_sha256.clone(),
                    *allow_remote,
                )
                .and_then(|p| {
                    let dims = p.provenance().dims;
                    engine
                        .embed_all_pages_with_provider(&p)
                        .map(|count| (count, dims))
                }),
                (None, Some(cmd)) => CommandEmbeddingProvider::from_command_line(
                    cmd,
                    model,
                    parsed_metric,
                    model_sha256.clone(),
                )
                .and_then(|p| {
                    let dims = p.provenance().dims;
                    engine
                        .embed_all_pages_with_provider(&p)
                        .map(|count| (count, dims))
                }),
                (None, None) => {
                    return fail(
                        "embed.run",
                        "embed run requires either --endpoint <url> or --command <cmd>".to_string(),
                    );
                }
                (Some(_), Some(_)) => {
                    return fail(
                        "embed.run",
                        "pass only one of --endpoint or --command to embed run".to_string(),
                    );
                }
            };
            match embedded {
                Ok((count, dims)) => ok(
                    "embed.run",
                    json!({
                        "model": model,
                        "dims": dims,
                        "pages_embedded": count,
                        "vector_count": engine.vectors.len(),
                    }),
                    format!(
                        "Embedded {count} page(s) using '{model}' ({dims} dims, {} total vectors)",
                        engine.vectors.len()
                    ),
                ),
                Err(err) => fail("embed.run", err.to_string()),
            }
        }
        EmbedAction::Models => {
            let models = engine.vectors.list_models();
            ok(
                "embed.models",
                json!({ "count": models.len(), "models": models, "vector_count": engine.vectors.len() }),
                format!(
                    "{} custom embedding models ({} vectors)",
                    models.len(),
                    engine.vectors.len()
                ),
            )
        }
        EmbedAction::Export => {
            let jsonl = engine.vectors.export_jsonl();
            ok(
                "embed.export",
                json!({ "vector_count": engine.vectors.len(), "jsonl": jsonl }),
                jsonl,
            )
        }
    }
}

pub(crate) fn run_index(home: &Path, action: &IndexAction) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("index", err.to_string()),
    };
    let mut engine = match RetrievalEngine::open_synced(&store) {
        Ok(e) => e,
        Err(err) => return fail("index", err.to_string()),
    };
    match action {
        IndexAction::Stats => {
            let st = engine.stats();
            ok(
                "index.stats",
                json!(st),
                format!(
                    "CAS {} docs | Pages {} | BM25 {} terms | Graph {} nodes / {} edges | Vectors {}",
                    st.cas_documents,
                    st.indexed_pages,
                    st.bm25_vocab_terms,
                    st.graph_nodes,
                    st.graph_edges,
                    st.vector_records
                ),
            )
        }
        IndexAction::Rebuild => match engine.rebuild_from_store(&store) {
            Ok(st) => ok(
                "index.rebuild",
                json!(st),
                format!(
                    "Rebuilt retrieval index: {} docs, {} pages, {} BM25 terms, {} graph edges",
                    st.cas_documents, st.indexed_pages, st.bm25_vocab_terms, st.graph_edges
                ),
            ),
            Err(err) => fail("index.rebuild", err.to_string()),
        },
    }
}
