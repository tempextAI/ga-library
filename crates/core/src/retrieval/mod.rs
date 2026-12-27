//! Agent-optimized multi-modal retrieval engine for `ga-library-core`.
//!
//! Combines five complementary retrieval primitives with zero configuration:
//! 1. **CAS (`cas`)**: Content-Addressed BLAKE3/SHA-256 lookup, deduplication, and integrity checks.
//! 2. **Page Indexing (`page_index`)**: Deterministic overlapping `page://<doc>/p<N>` addressing ("list then open").
//! 3. **BM25 (`bm25`)**: Pure-Rust Okapi BM25 (`k1 = 1.2`, `b = 0.75`) over boosted bibliographic metadata and pages.
//! 4. **Custom Embeddings (`embeddings`)**: Pluggable [`EmbeddingProvider`] + source-linked vector store (`Cosine`, `Dot`, `L2`).
//! 5. **Knowledge Graph (`graph`)**: Typed entity/link graph with multi-hop BFS, backlinks, shortest paths, proximity scoring, and RDF N-Triples.
//! 6. **Pure RRF Fusion (`rrf`)**: Rank-only Reciprocal Rank Fusion (`1.0 / (k + rank)`, `k = 60`, zero arbitrary weights).

pub mod bm25;
pub mod cas;
pub mod embeddings;
pub mod graph;
mod page_extract;
pub mod page_index;
mod pdf_objects;
pub mod pdf_pages;
pub mod pdf_text;
mod query_ops;
pub mod rrf;
mod sync_ops;
mod types;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::error::LibraryError;
use crate::store::{LibraryEntry, LibraryStore};

pub use bm25::{
    Bm25DocumentMeta, Bm25Hit, Bm25Index, DEFAULT_BM25_B, DEFAULT_BM25_K1, extract_excerpt,
    tokenize,
};
pub use cas::{CasEntry, CasIndex, CasIntegrityStatus, CasVerifyReport, looks_like_cas_query};
pub use embeddings::{
    EmbeddingProvenance, EmbeddingProvider, VectorHit, VectorIndex, VectorMetric, VectorRecord,
    VectorUpsertInput,
};
pub use graph::{
    GraphEdge, GraphNeighbor, GraphNode, GraphNodeKind, GraphProximityHit, KnowledgeGraph,
    REL_AUTHORED_BY, REL_CLASSIFIED_AS, REL_DERIVED_FROM, REL_HAS_SUBJECT, REL_PART_OF,
    REL_REFERENCES,
};
pub use page_index::{
    DEFAULT_PAGE_OVERLAP_CHARS, DEFAULT_PAGE_SIZE_HINT, PageIndex, PageIndexConfig,
    PageOutlineItem, PageRecord, extract_indexable_text, short_doc_slug,
};
pub use pdf_pages::extract_pdf_pages;
pub use pdf_text::extract_pdf_plain_text;
pub use rrf::{DEFAULT_RRF_K, RrfFusedHit, RrfRankedList, fuse_rrf};
pub use types::{
    RetrievalIndexStats, RetrievalMode, RetrievalSyncDelta, RetrieveHit, RetrieveRequest,
    RetrieveResponse,
};

use types::{
    RetrievalMeta, build_allowed_item_filter, compute_catalog_fingerprint, read_json_or_default,
    resolve_effective_mode, write_json_atomic,
};

/// Zero-config persistent multi-modal retrieval engine backed by `<library_root>/retrieval/`.
#[derive(Debug, Clone)]
pub struct RetrievalEngine {
    index_dir: PathBuf,
    meta: RetrievalMeta,
    /// Content-addressed storage lookup & integrity index.
    pub cas: CasIndex,
    /// Deterministic `page://<doc>/p<N>` structured page index.
    pub page_index: PageIndex,
    /// Okapi BM25 inverted full-text index.
    pub bm25: Bm25Index,
    /// Pluggable custom embedding vector index with mandatory source linkage.
    pub vectors: VectorIndex,
    /// Directed typed knowledge graph.
    pub graph: KnowledgeGraph,
}

impl RetrievalEngine {
    /// Open the retrieval engine for `store` and automatically bring CAS, Page Index,
    /// BM25, and Knowledge Graph up to date with zero manual configuration.
    pub fn open_synced(store: &LibraryStore) -> Result<Self, LibraryError> {
        let mut engine = Self::open_dir(store.root_dir().join("retrieval"))?;
        engine.ensure_synced(store)?;
        Ok(engine)
    }

    /// Open a retrieval directory directly without synchronizing against a catalog yet.
    pub fn open_dir(index_dir: impl Into<PathBuf>) -> Result<Self, LibraryError> {
        let index_dir = index_dir.into();
        if index_dir.as_os_str().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "RetrievalEngine::open_dir".to_string(),
                reason: "retrieval index_dir must not be empty".to_string(),
            });
        }
        fs::create_dir_all(&index_dir).map_err(|err| LibraryError::Storage {
            context: "RetrievalEngine::open_dir".to_string(),
            reason: format!("cannot create {}: {err}", index_dir.display()),
        })?;
        Ok(Self {
            meta: read_json_or_default(&index_dir.join("meta.json"))?,
            cas: read_json_or_default(&index_dir.join("cas.json"))?,
            page_index: read_json_or_default(&index_dir.join("pages.json"))?,
            bm25: read_json_or_default(&index_dir.join("bm25.json"))?,
            vectors: read_json_or_default(&index_dir.join("vectors.json"))?,
            graph: read_json_or_default(&index_dir.join("graph.json"))?,
            index_dir,
        })
    }

    /// Automatically refresh CAS, Page Index, BM25, and Knowledge Graph incrementally whenever
    /// `store`'s catalog fingerprint has changed, preserving valid custom embedding vectors.
    pub fn ensure_synced(&mut self, store: &LibraryStore) -> Result<bool, LibraryError> {
        let delta = self.sync_incremental(store)?;
        Ok(delta.changed())
    }

    /// Force a complete rebuild of CAS, Page Index, BM25, and Knowledge Graph from `store`.
    pub fn rebuild_from_store(
        &mut self,
        store: &LibraryStore,
    ) -> Result<RetrievalIndexStats, LibraryError> {
        let entries = store.list_entries()?;
        let fp = compute_catalog_fingerprint(&entries);
        self.rebuild_with_entries(&entries, fp)?;
        Ok(self.stats())
    }

    /// Upsert one custom embedding vector and persist `vectors.json` atomically.
    /// Automatically resolves `source_cas_blake3` and `ko_id` from the indexed item or page.
    pub fn upsert_custom_embedding(
        &mut self,
        item_id_or_prefix: &str,
        page_uri: Option<&str>,
        model: &str,
        metric: VectorMetric,
        model_sha256: Option<String>,
        vector: Vec<f32>,
    ) -> Result<VectorRecord, LibraryError> {
        let (item_id, resolved_page_uri, cas_blake3, ko_id) = if let Some(uri) = page_uri {
            let page = self.page_index.get_page(uri)?;
            (
                page.item_id.clone(),
                Some(page.page_uri.clone()),
                page.content_blake3.clone(),
                page.page_ko_id.clone(),
            )
        } else {
            let cas =
                self.cas
                    .lookup(item_id_or_prefix)
                    .ok_or_else(|| LibraryError::InvalidInput {
                        context: "RetrievalEngine::upsert_custom_embedding".to_string(),
                        reason: format!("item '{item_id_or_prefix}' not found in CAS index"),
                    })?;
            (
                cas.item_id.clone(),
                None,
                cas.blake3.clone(),
                cas.ko_id.clone(),
            )
        };
        let rec = self.vectors.upsert(VectorUpsertInput {
            item_id,
            page_uri: resolved_page_uri,
            source_cas_blake3: cas_blake3,
            ko_id,
            model: model.to_string(),
            metric,
            model_sha256,
            vector,
        })?;
        self.save_vectors()?;
        Ok(rec)
    }

    /// Embed all currently indexed pages using a pluggable [`EmbeddingProvider`] and persist `vectors.json`.
    pub fn embed_all_pages_with_provider(
        &mut self,
        provider: &dyn EmbeddingProvider,
    ) -> Result<usize, LibraryError> {
        let pages: Vec<PageRecord> = self.page_index.pages.values().cloned().collect();
        let count = self.vectors.index_pages_with_provider(&pages, provider)?;
        self.save_vectors()?;
        Ok(count)
    }

    /// Execute an agent-optimized multi-modal retrieval query over `store`.
    pub fn retrieve(
        &mut self,
        store: &LibraryStore,
        req: &RetrieveRequest,
    ) -> Result<RetrieveResponse, LibraryError> {
        self.ensure_synced(store)?;
        let entries = store.list_entries()?;
        let entry_map: BTreeMap<String, &LibraryEntry> = entries
            .iter()
            .map(|e| (e.book_id.as_str().to_string(), e))
            .collect();
        let bag_ids = match req.reading_bag.as_deref() {
            Some(bag_name) => Some(store.load_reading_bag(Some(bag_name))?.item_ids),
            None => None,
        };
        let allowed = build_allowed_item_filter(&entries, req, bag_ids.as_deref());
        let limit = req.limit.max(1);
        let effective_mode = resolve_effective_mode(req);

        match effective_mode {
            RetrievalMode::PageIndex => self.execute_page_lookup(req, &entry_map),
            RetrievalMode::Cas => self.execute_cas_lookup(req, &entry_map),
            RetrievalMode::Bm25 => {
                self.execute_single_bm25(req, &entry_map, allowed.as_ref(), limit)
            }
            RetrievalMode::Vector => {
                self.execute_single_vector(req, &entry_map, allowed.as_ref(), limit)
            }
            RetrievalMode::Graph => {
                self.execute_graph_mode(req, &entry_map, allowed.as_ref(), limit)
            }
            RetrievalMode::Hybrid | RetrievalMode::Auto => {
                self.execute_hybrid_rrf(req, &entry_map, allowed.as_ref(), limit)
            }
        }
    }

    /// Snapshot current index statistics.
    #[must_use]
    pub fn stats(&self) -> RetrievalIndexStats {
        RetrievalIndexStats {
            index_dir: self.index_dir.clone(),
            catalog_fingerprint: self.meta.catalog_fingerprint.clone(),
            updated_at_epoch_secs: self.meta.updated_at_epoch_secs,
            cas_documents: self.cas.len(),
            indexed_pages: self.page_index.len(),
            bm25_vocab_terms: self.bm25.vocab_size(),
            graph_nodes: self.graph.nodes.len(),
            graph_edges: self.graph.edges.len(),
            vector_records: self.vectors.len(),
            embedding_models: self.vectors.models.keys().cloned().collect(),
        }
    }

    fn save_all(&self) -> Result<(), LibraryError> {
        write_json_atomic(&self.index_dir.join("meta.json"), &self.meta)?;
        write_json_atomic(&self.index_dir.join("cas.json"), &self.cas)?;
        write_json_atomic(&self.index_dir.join("pages.json"), &self.page_index)?;
        write_json_atomic(&self.index_dir.join("bm25.json"), &self.bm25)?;
        write_json_atomic(&self.index_dir.join("graph.json"), &self.graph)?;
        self.save_vectors()
    }

    fn save_vectors(&self) -> Result<(), LibraryError> {
        write_json_atomic(&self.index_dir.join("vectors.json"), &self.vectors)
    }
}

#[cfg(test)]
mod tests;
