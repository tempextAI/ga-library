//! Request, response, mode, index stats, budget packing, and persistence helpers
//! for `ga_library_core::retrieval`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::{ItemId, MediaFormat};
use crate::lc_catalog::resolve_entry_call_number;
use crate::lc_taxonomy::normalize_lc_section;
use crate::metadata::BibliographicIds;
use crate::store::LibraryEntry;

use super::cas::looks_like_cas_query;
use super::rrf::DEFAULT_RRF_K;

/// Retrieval modality selector (`Auto` is the zero-config default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalMode {
    /// Automatically choose the best modality: `page://` open, CAS digest lookup, or RRF hybrid fusion.
    #[default]
    Auto,
    /// Pure Okapi BM25 lexical search over metadata and pages.
    Bm25,
    /// Custom embedding vector similarity search.
    Vector,
    /// Knowledge graph proximity expansion from matching seed documents.
    Graph,
    /// Multi-modal BM25 + Vector (when supplied) + Graph proximity fused via pure RRF.
    Hybrid,
    /// Direct BLAKE3/SHA-256 content-addressed lookup.
    Cas,
    /// Direct `page://<doc>/p<N>` structured page fetch.
    PageIndex,
}

impl RetrievalMode {
    /// Parse a wire or CLI mode name.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "bm25" | "lexical" | "text" => Some(Self::Bm25),
            "vector" | "embedding" | "embeddings" | "semantic" => Some(Self::Vector),
            "graph" | "kg" => Some(Self::Graph),
            "hybrid" | "rrf" => Some(Self::Hybrid),
            "cas" | "hash" => Some(Self::Cas),
            "page" | "page_index" | "page-index" => Some(Self::PageIndex),
            _ => None,
        }
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bm25 => "bm25",
            Self::Vector => "vector",
            Self::Graph => "graph",
            Self::Hybrid => "hybrid",
            Self::Cas => "cas",
            Self::PageIndex => "page_index",
        }
    }
}

/// Unified agent retrieval request supporting text, custom query vectors, faceted filters,
/// and strict context-window character budgets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrieveRequest {
    /// Natural-language query, bibliographic identifier, `page://` URI, or CAS hash.
    #[serde(default)]
    pub query: String,
    /// Retrieval modality (`auto` by default).
    #[serde(default)]
    pub mode: RetrievalMode,
    /// Optional caller-supplied custom query embedding vector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_vector: Option<Vec<f32>>,
    /// Optional explicit embedding model space when multiple models share dimensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    /// Maximum hits to return (default `10`).
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Optional context-window character budget across returned hit snippets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_chars: Option<usize>,
    /// Optional Library of Congress section filter (`A`–`Z`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Optional tag filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Optional collection filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// Optional explicit catalog item ID scope (intersects with other filters when non-empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_ids: Option<Vec<String>>,
    /// Optional persisted Reading Bag name (`"default"` or named bag) used to scope retrieval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading_bag: Option<String>,
    /// Pure RRF smoothing constant (`60.0` default).
    #[serde(default = "default_rrf_k")]
    pub rrf_k: f64,
}

impl Default for RetrieveRequest {
    fn default() -> Self {
        Self {
            query: String::new(),
            mode: RetrievalMode::Auto,
            query_vector: None,
            embedding_model: None,
            limit: default_limit(),
            budget_chars: None,
            lc_section: None,
            tag: None,
            collection: None,
            item_ids: None,
            reading_bag: None,
            rrf_k: DEFAULT_RRF_K,
        }
    }
}

const fn default_limit() -> usize {
    10
}

const fn default_rrf_k() -> f64 {
    DEFAULT_RRF_K
}

/// Citation-grade passage hit returned to AI agents with cryptographic provenance and rank diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrieveHit {
    /// Canonical content-addressed item ID (`blake3:...`).
    pub item_id: ItemId,
    /// Deterministic KO v6.0 identifier (`ko:doc:...` or `ko:chunk:...`).
    pub ko_id: String,
    /// Human title.
    pub title: String,
    /// Authors/creators.
    pub authors: Vec<String>,
    /// Media format.
    pub source_format: MediaFormat,
    /// Source file path on local storage.
    pub source_path: PathBuf,
    /// Library of Congress call number.
    pub call_number: String,
    /// Optional LC main section letter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Standard digital-publishing identifiers (ISBN/ASIN/DOI/LCCN/OCLC).
    pub ids: BibliographicIds,
    /// Addressable page URI (`page://<doc>/p<N>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_uri: Option<String>,
    /// 1-based page number when matched at page granularity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<usize>,
    /// Start character offset within extracted document text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_start: Option<usize>,
    /// End character offset within extracted document text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_end: Option<usize>,
    /// Nearest section heading breadcrumb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// Excerpt or page passage ready for agent context injection.
    pub snippet: String,
    /// 64-hex BLAKE3 digest of the document or page.
    pub cas_blake3: String,
    /// 64-hex SHA-256 digest of the source file.
    pub source_sha256: String,
    /// Final fused score (pure RRF score in hybrid mode, or modality score in single-modality mode).
    pub score: f64,
    /// 1-based rank in each contributing modality.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_ranks: BTreeMap<String, usize>,
    /// Modality-native raw score in each contributing modality.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_scores: BTreeMap<String, f64>,
    /// Related document IDs discovered via 1-hop knowledge graph links.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_item_ids: Vec<String>,
}

/// Complete response receipt emitted by [`super::RetrievalEngine::retrieve`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrieveResponse {
    /// Original query string.
    pub query: String,
    /// Effective modality executed.
    pub mode: RetrievalMode,
    /// Modalities that contributed ranked candidates.
    pub modalities_used: Vec<String>,
    /// Total candidates considered prior to `limit` and `budget_chars`.
    pub total_candidates: usize,
    /// Total snippet characters emitted across `hits`.
    pub budget_chars_used: usize,
    /// True when one or more lower-ranked hits were omitted to honor `budget_chars`.
    pub truncated_by_budget: bool,
    /// Ordered citation-grade hits.
    pub hits: Vec<RetrieveHit>,
}

/// Index inventory summary exposed for agent status/health checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalIndexStats {
    /// Retrieval index directory (`<library_root>/retrieval`).
    pub index_dir: PathBuf,
    /// Catalog fingerprint matching the last automatic sync.
    pub catalog_fingerprint: String,
    /// Unix epoch seconds of last index refresh.
    pub updated_at_epoch_secs: u64,
    /// Unique CAS-addressed documents indexed.
    pub cas_documents: usize,
    /// Total addressable `page://` passages indexed.
    pub indexed_pages: usize,
    /// BM25 vocabulary size (unique lexical terms).
    pub bm25_vocab_terms: usize,
    /// Knowledge graph nodes.
    pub graph_nodes: usize,
    /// Knowledge graph typed edges.
    pub graph_edges: usize,
    /// Custom source-linked embedding vectors stored.
    pub vector_records: usize,
    /// Registered custom embedding model spaces.
    pub embedding_models: Vec<String>,
}

/// Incremental sync counters returned by [`super::RetrievalEngine::sync_incremental`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalSyncDelta {
    /// Newly indexed catalog items.
    pub added: usize,
    /// Existing items re-indexed because metadata or content fingerprint changed.
    pub updated: usize,
    /// Removed items pruned from CAS, Page Index, BM25, and vectors.
    pub removed: usize,
    /// Unchanged items reused directly without re-reading disk payloads.
    pub unchanged: usize,
    /// True when a full rebuild ran (for example first sync or legacy index without per-item fingerprints).
    pub full_rebuild: bool,
}

impl RetrievalSyncDelta {
    /// Return `true` when any item was added, updated, removed, or rebuilt.
    #[must_use]
    pub const fn changed(self) -> bool {
        self.full_rebuild || self.added > 0 || self.updated > 0 || self.removed > 0
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct RetrievalMeta {
    pub(crate) catalog_fingerprint: String,
    pub(crate) updated_at_epoch_secs: u64,
    #[serde(default)]
    pub(crate) item_fingerprints: BTreeMap<String, String>,
}

pub(crate) fn resolve_effective_mode(req: &RetrieveRequest) -> RetrievalMode {
    if req.mode != RetrievalMode::Auto {
        return req.mode;
    }
    let q = req.query.trim();
    if q.starts_with("page://") {
        RetrievalMode::PageIndex
    } else if looks_like_cas_query(q) {
        RetrievalMode::Cas
    } else if req.query_vector.is_some() && q.is_empty() {
        RetrievalMode::Vector
    } else {
        RetrievalMode::Hybrid
    }
}

pub(crate) fn build_allowed_item_filter(
    entries: &[LibraryEntry],
    req: &RetrieveRequest,
    bag_item_ids: Option<&[String]>,
) -> Option<BTreeSet<String>> {
    let lc = req
        .lc_section
        .as_deref()
        .and_then(normalize_lc_section)
        .map(str::to_owned);
    let tag = req
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let col = req
        .collection
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let explicit_ids: Option<BTreeSet<String>> = req.item_ids.as_ref().map(|ids| {
        ids.iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    });
    let bag_ids: Option<BTreeSet<String>> = bag_item_ids.map(|ids| {
        ids.iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    });
    if lc.is_none() && tag.is_none() && col.is_none() && explicit_ids.is_none() && bag_ids.is_none()
    {
        return None;
    }
    let mut allowed = BTreeSet::new();
    for e in entries {
        if let Some(ref want_ids) = explicit_ids
            && !want_ids.contains(e.book_id.as_str())
        {
            continue;
        }
        if let Some(ref want_bag) = bag_ids
            && !want_bag.contains(e.book_id.as_str())
        {
            continue;
        }
        if let Some(ref want_lc) = lc {
            let call = resolve_entry_call_number(e);
            let main_letter = call.class_letters.chars().next().unwrap_or('A');
            let matches_lc = e
                .lc_section
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(want_lc))
                || main_letter.to_string().eq_ignore_ascii_case(want_lc);
            if !matches_lc {
                continue;
            }
        }
        if let Some(ref want_tag) = tag
            && !e.tags.iter().any(|t| t.eq_ignore_ascii_case(want_tag))
        {
            continue;
        }
        if let Some(ref want_col) = col
            && !e
                .collections
                .iter()
                .any(|c| c.eq_ignore_ascii_case(want_col))
        {
            continue;
        }
        allowed.insert(e.book_id.as_str().to_string());
    }
    Some(allowed)
}

pub(crate) fn apply_budget_and_pack(
    query: &str,
    mode: RetrievalMode,
    modalities_used: Vec<String>,
    hits: Vec<RetrieveHit>,
    total_candidates: usize,
    budget_chars: Option<usize>,
) -> RetrieveResponse {
    let mut kept = Vec::new();
    let mut used = 0usize;
    let mut truncated = false;

    for mut hit in hits {
        let len = hit.snippet.chars().count();
        if let Some(cap) = budget_chars {
            if kept.is_empty() && len > cap {
                hit.snippet = hit.snippet.chars().take(cap).collect();
                used = hit.snippet.chars().count();
                kept.push(hit);
                truncated = true;
                continue;
            }
            if used + len > cap {
                truncated = true;
                break;
            }
        }
        used += len;
        kept.push(hit);
    }

    RetrieveResponse {
        query: query.to_string(),
        mode,
        modalities_used,
        total_candidates,
        budget_chars_used: used,
        truncated_by_budget: truncated,
        hits: kept,
    }
}

pub(crate) fn single_rank(modality: &str, rank: usize) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    m.insert(modality.to_string(), rank);
    m
}

pub(crate) fn single_score(modality: &str, score: f64) -> BTreeMap<String, f64> {
    let mut m = BTreeMap::new();
    m.insert(modality.to_string(), score);
    m
}

pub(crate) fn compute_entry_fingerprint(e: &LibraryEntry) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(e.book_id.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update(e.title.as_bytes());
    hasher.update(b"|");
    for a in &e.authors {
        hasher.update(a.as_bytes());
        hasher.update(b",");
    }
    hasher.update(b"|");
    hasher.update(e.source_path.display().to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(&e.file_bytes.to_le_bytes());
    hasher.update(b"|");
    hasher.update(e.provenance.source_blake3.as_bytes());
    hasher.update(b"|");
    hasher.update(&e.provenance.updated_at_epoch_secs.to_le_bytes());
    hasher.update(b"|");
    for t in &e.tags {
        hasher.update(t.as_bytes());
        hasher.update(b",");
    }
    hasher.update(b"|");
    for c in &e.collections {
        hasher.update(c.as_bytes());
        hasher.update(b",");
    }
    if let Some(lc) = &e.lc_section {
        hasher.update(b"|");
        hasher.update(lc.as_bytes());
    }
    if let Some(call) = &e.call_number {
        hasher.update(b"|");
        hasher.update(call.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

pub(crate) fn compute_catalog_fingerprint(entries: &[LibraryEntry]) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut sorted: Vec<&LibraryEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.book_id.as_str().cmp(b.book_id.as_str()));
    for e in sorted {
        hasher.update(e.book_id.as_str().as_bytes());
        hasher.update(b"=");
        hasher.update(compute_entry_fingerprint(e).as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

pub(crate) fn read_json_or_default<T: DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, LibraryError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(err) => {
            return Err(LibraryError::Storage {
                context: path.display().to_string(),
                reason: err.to_string(),
            });
        }
    };
    serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
        context: path.display().to_string(),
        reason: err.to_string(),
    })
}

pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), LibraryError> {
    let encoded = serde_json::to_string_pretty(value).map_err(|err| LibraryError::Format {
        context: path.display().to_string(),
        reason: err.to_string(),
    })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, encoded.as_bytes()).map_err(|err| LibraryError::Storage {
        context: tmp.display().to_string(),
        reason: err.to_string(),
    })?;
    fs::rename(&tmp, path).map_err(|err| LibraryError::Storage {
        context: path.display().to_string(),
        reason: err.to_string(),
    })
}
