//! Custom embeddings interface (`EmbeddingProvider`) and source-linked vector store.
//!
//! Strictly enforces Genesis OSM Edge vector integrity rules:
//! - Every vector record MUST carry explicit `EmbeddingProvenance` matching
//!   `schemas/ko.v6.0.json` (`model`, `dims`, `metric`, `normalized`, `quantization`).
//! - Every vector record MUST link back to its canonical source item, optional
//!   `page://` URI, and 64-hex BLAKE3 content hash (preventing `vector_without_source_link`).
//! - Zero fabricated/fake ML embeddings: callers supply custom vectors or plug in
//!   any local/remote [`EmbeddingProvider`] implementation.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::LibraryError;
use crate::item::ItemId;

use super::page_index::PageRecord;

/// Distance / similarity metric for a custom embedding space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorMetric {
    /// Cosine similarity (`[-1.0, 1.0]`, higher is closer).
    #[default]
    Cosine,
    /// Inner (dot) product (higher is closer).
    Dot,
    /// Negative Euclidean distance converted to similarity `1.0 / (1.0 + dist)` (`(0.0, 1.0]`, higher is closer).
    L2,
}

impl VectorMetric {
    /// Parse metric wire name (`cosine`, `dot`, `l2`).
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cosine" | "cos" => Some(Self::Cosine),
            "dot" | "inner" | "ip" => Some(Self::Dot),
            "l2" | "euclidean" => Some(Self::L2),
            _ => None,
        }
    }
}

/// Embedding model provenance matching `schemas/ko.v6.0.json` (`metadata.provenance.embedding`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingProvenance {
    /// Model identifier (for example `"nomic-embed-text-v1.5"`, `"bge-small-en-v1.5"`, `"gemini-embedding-001"`).
    pub model: String,
    /// Optional 64-hex SHA-256 of model weights or config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_sha256: Option<String>,
    /// Fixed vector dimensionality produced by this model.
    pub dims: usize,
    /// Similarity metric expected by this embedding space.
    #[serde(default)]
    pub metric: VectorMetric,
    /// Whether vectors are stored L2-normalized.
    #[serde(default = "default_true")]
    pub normalized: bool,
    /// Numeric quantization tag (`"f32"`, `"f16"`, `"i8"`).
    #[serde(default = "default_quantization")]
    pub quantization: String,
}

const fn default_true() -> bool {
    true
}

fn default_quantization() -> String {
    "f32".to_string()
}

/// Pluggable custom embedding provider trait for Rust host applications and AI agents.
pub trait EmbeddingProvider: Send + Sync {
    /// Model provenance metadata describing vector dimensionality and similarity metric.
    fn provenance(&self) -> EmbeddingProvenance;

    /// Embed a batch of passages in order, returning one `Vec<f32>` of length `provenance().dims` per input.
    fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError>;
}

/// Input payload for upserting one custom source-linked embedding vector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorUpsertInput {
    /// Owning catalog item identifier (`blake3:...`).
    pub item_id: ItemId,
    /// Optional exact `page://` URI within `item_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_uri: Option<String>,
    /// Mandatory 64-hex BLAKE3 digest of the source document or page text.
    pub source_cas_blake3: String,
    /// Canonical KO v6.0 identifier of the document or page chunk.
    pub ko_id: String,
    /// Embedding model name.
    pub model: String,
    /// Similarity metric (defaults to `Cosine`).
    #[serde(default)]
    pub metric: VectorMetric,
    /// Optional model SHA-256 provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_sha256: Option<String>,
    /// Raw embedding float vector (finite values, non-empty).
    pub vector: Vec<f32>,
}

/// Stored vector record bound strictly to its source item, optional page URI, and BLAKE3 hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorRecord {
    /// Deterministic vector key (`vec:<hex16>`).
    pub vector_id: String,
    /// Owning catalog item identifier.
    pub item_id: ItemId,
    /// Optional `page://` URI for passage-level retrieval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_uri: Option<String>,
    /// Mandatory 64-hex BLAKE3 content digest linking vector back to source object.
    pub source_cas_blake3: String,
    /// Canonical KO v6.0 identifier (`ko:doc:...` or `ko:chunk:...`).
    pub ko_id: String,
    /// Embedding model name.
    pub model: String,
    /// Similarity metric.
    pub metric: VectorMetric,
    /// Stored embedding vector.
    pub vector: Vec<f32>,
}

/// One scored vector similarity hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorHit {
    /// Matched `vector_id`.
    pub vector_id: String,
    /// Owning catalog item identifier.
    pub item_id: ItemId,
    /// Optional passage URI (`page://...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_uri: Option<String>,
    /// Verified source BLAKE3 digest.
    pub source_cas_blake3: String,
    /// Model space that produced this score.
    pub model: String,
    /// Similarity score (higher is more relevant across all metrics).
    pub score: f64,
}

/// Persistent multi-model custom vector store (`retrieval/vectors.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VectorIndex {
    /// Registered embedding models keyed by `model` name.
    #[serde(default)]
    pub models: BTreeMap<String, EmbeddingProvenance>,
    /// Stored source-linked vectors keyed by `vector_id`.
    #[serde(default)]
    pub records: BTreeMap<String, VectorRecord>,
}

impl VectorIndex {
    /// Validate and upsert one custom source-linked embedding vector.
    pub fn upsert(&mut self, input: VectorUpsertInput) -> Result<VectorRecord, LibraryError> {
        let model = input.model.trim().to_string();
        if model.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::upsert".to_string(),
                reason: "embedding model name must not be empty".to_string(),
            });
        }
        if !is_hex64(&input.source_cas_blake3) {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::upsert".to_string(),
                reason: "source_cas_blake3 must be a 64-char lowercase hex BLAKE3 digest (mandatory source linkage)".to_string(),
            });
        }
        if input.vector.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::upsert".to_string(),
                reason: "embedding vector must not be empty".to_string(),
            });
        }
        if input.vector.iter().any(|v| !v.is_finite()) {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::upsert".to_string(),
                reason: "embedding vector must contain only finite f32 values".to_string(),
            });
        }
        if let Some(existing_model) = self.models.get(&model)
            && existing_model.dims != input.vector.len()
        {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::upsert".to_string(),
                reason: format!(
                    "model '{model}' expects {} dims, got {}",
                    existing_model.dims,
                    input.vector.len()
                ),
            });
        }
        let dims = input.vector.len();
        let should_normalize = input.metric == VectorMetric::Cosine;
        let stored_vec = if should_normalize {
            l2_normalize(&input.vector)?
        } else {
            input.vector
        };

        self.models
            .entry(model.clone())
            .or_insert_with(|| EmbeddingProvenance {
                model: model.clone(),
                model_sha256: input.model_sha256.clone(),
                dims,
                metric: input.metric,
                normalized: should_normalize,
                quantization: default_quantization(),
            });

        let target_key = input.page_uri.as_deref().unwrap_or(input.item_id.as_str());
        let id_digest = blake3::hash(format!("{model}:{target_key}").as_bytes())
            .to_hex()
            .to_string();
        let vector_id = format!("vec:{}", &id_digest[..16]);

        let rec = VectorRecord {
            vector_id: vector_id.clone(),
            item_id: input.item_id,
            page_uri: input.page_uri,
            source_cas_blake3: input.source_cas_blake3,
            ko_id: input.ko_id,
            model,
            metric: input.metric,
            vector: stored_vec,
        };
        self.records.insert(vector_id, rec.clone());
        Ok(rec)
    }

    /// Embed and index a batch of [`PageRecord`] passages using a custom [`EmbeddingProvider`].
    pub fn index_pages_with_provider(
        &mut self,
        pages: &[PageRecord],
        provider: &dyn EmbeddingProvider,
    ) -> Result<usize, LibraryError> {
        if pages.is_empty() {
            return Ok(0);
        }
        let prov = provider.provenance();
        let texts: Vec<&str> = pages.iter().map(|p| p.text.as_str()).collect();
        let vectors = provider.embed_texts(&texts)?;
        if vectors.len() != pages.len() {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::index_pages_with_provider".to_string(),
                reason: format!(
                    "provider returned {} vectors for {} pages",
                    vectors.len(),
                    pages.len()
                ),
            });
        }
        for (page, vec) in pages.iter().zip(vectors) {
            self.upsert(VectorUpsertInput {
                item_id: page.item_id.clone(),
                page_uri: Some(page.page_uri.clone()),
                source_cas_blake3: page.content_blake3.clone(),
                ko_id: page.page_ko_id.clone(),
                model: prov.model.clone(),
                metric: prov.metric,
                model_sha256: prov.model_sha256.clone(),
                vector: vec,
            })?;
        }
        Ok(pages.len())
    }

    /// Search stored vectors matching `model` (or auto-selected model when unambiguous)
    /// and return top-`limit` hits ordered by descending similarity.
    pub fn search(
        &self,
        model: Option<&str>,
        query_vector: &[f32],
        limit: usize,
        allowed_items: Option<&BTreeSet<String>>,
    ) -> Result<Vec<VectorHit>, LibraryError> {
        if query_vector.is_empty() || query_vector.iter().any(|v| !v.is_finite()) {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::search".to_string(),
                reason: "query_vector must be non-empty and contain only finite f32 values"
                    .to_string(),
            });
        }
        if limit == 0 || self.records.is_empty() {
            return Ok(Vec::new());
        }
        let target_model = self.resolve_query_model(model, query_vector.len())?;
        let prov = self
            .models
            .get(&target_model)
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "VectorIndex::search".to_string(),
                reason: format!("embedding model '{target_model}' not found"),
            })?;
        if prov.dims != query_vector.len() {
            return Err(LibraryError::InvalidInput {
                context: "VectorIndex::search".to_string(),
                reason: format!(
                    "query_vector has {} dims, but model '{}' requires {}",
                    query_vector.len(),
                    target_model,
                    prov.dims
                ),
            });
        }
        let prepared_query = if prov.metric == VectorMetric::Cosine {
            l2_normalize(query_vector)?
        } else {
            query_vector.to_vec()
        };

        let mut hits = Vec::new();
        for rec in self.records.values() {
            if rec.model != target_model {
                continue;
            }
            if let Some(allowed) = allowed_items
                && !allowed.contains(rec.item_id.as_str())
            {
                continue;
            }
            let score = similarity_score(prov.metric, &prepared_query, &rec.vector);
            hits.push(VectorHit {
                vector_id: rec.vector_id.clone(),
                item_id: rec.item_id.clone(),
                page_uri: rec.page_uri.clone(),
                source_cas_blake3: rec.source_cas_blake3.clone(),
                model: rec.model.clone(),
                score,
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.vector_id.cmp(&b.vector_id))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    /// Prune vectors whose parent `item_id` is no longer present in the catalog.
    pub fn retain_items(&mut self, valid_items: &BTreeSet<String>) {
        self.records
            .retain(|_, rec| valid_items.contains(rec.item_id.as_str()));
        let active_models: BTreeSet<String> =
            self.records.values().map(|r| r.model.clone()).collect();
        self.models.retain(|m, _| active_models.contains(m));
    }

    /// Return provenance descriptors for all registered custom embedding models.
    #[must_use]
    pub fn list_models(&self) -> Vec<EmbeddingProvenance> {
        self.models.values().cloned().collect()
    }

    /// Export source-linked vectors as KO v6.0-aligned JSONL lines ready for external pipelines or OSM Edge.
    #[must_use]
    pub fn export_jsonl(&self) -> String {
        let mut lines = Vec::with_capacity(self.records.len());
        for rec in self.records.values() {
            let prov = self.models.get(&rec.model);
            let obj = json!({
                "vector_id": rec.vector_id,
                "ko_id": rec.ko_id,
                "item_id": rec.item_id.as_str(),
                "page_uri": rec.page_uri,
                "source_cas_blake3": rec.source_cas_blake3,
                "embedding": prov,
                "vector": rec.vector,
            });
            lines.push(obj.to_string());
        }
        let mut out = lines.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// Total number of source-linked vectors stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Return `true` when no custom vectors are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn resolve_query_model(
        &self,
        requested: Option<&str>,
        query_dims: usize,
    ) -> Result<String, LibraryError> {
        if let Some(m) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(m.to_string());
        }
        let matching: Vec<&String> = self
            .models
            .iter()
            .filter(|(_, p)| p.dims == query_dims)
            .map(|(k, _)| k)
            .collect();
        match matching.as_slice() {
            [only] => Ok((*only).clone()),
            [] => Err(LibraryError::InvalidInput {
                context: "VectorIndex::search".to_string(),
                reason: format!("no registered embedding model matches {query_dims} dims"),
            }),
            _ => Err(LibraryError::InvalidInput {
                context: "VectorIndex::search".to_string(),
                reason: format!(
                    "multiple models share {query_dims} dims; specify --model explicitly"
                ),
            }),
        }
    }
}

fn l2_normalize(v: &[f32]) -> Result<Vec<f32>, LibraryError> {
    let norm_sq: f64 = v.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    let norm = norm_sq.sqrt();
    if norm <= f64::EPSILON {
        return Err(LibraryError::InvalidInput {
            context: "l2_normalize".to_string(),
            reason: "cosine embedding vector must have non-zero L2 norm".to_string(),
        });
    }
    Ok(v.iter().map(|&x| (f64::from(x) / norm) as f32).collect())
}

fn similarity_score(metric: VectorMetric, a: &[f32], b: &[f32]) -> f64 {
    match metric {
        VectorMetric::Cosine | VectorMetric::Dot => a
            .iter()
            .zip(b.iter())
            .map(|(&x, &y)| f64::from(x) * f64::from(y))
            .sum(),
        VectorMetric::L2 => {
            let dist_sq: f64 = a
                .iter()
                .zip(b.iter())
                .map(|(&x, &y)| {
                    let d = f64::from(x) - f64::from(y);
                    d * d
                })
                .sum();
            1.0 / (1.0 + dist_sq.sqrt())
        }
    }
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osm_edge::derive_ko_id;

    struct CustomKeywordAxisProvider;

    impl EmbeddingProvider for CustomKeywordAxisProvider {
        fn provenance(&self) -> EmbeddingProvenance {
            EmbeddingProvenance {
                model: "test-axis-3d".to_string(),
                model_sha256: None,
                dims: 3,
                metric: VectorMetric::Cosine,
                normalized: true,
                quantization: "f32".to_string(),
            }
        }

        fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
            Ok(texts
                .iter()
                .map(|t| {
                    let low = t.to_ascii_lowercase();
                    let rust = if low.contains("rust") { 1.0 } else { 0.1 };
                    let graph = if low.contains("graph") { 1.0 } else { 0.1 };
                    let book = if low.contains("catalog") { 1.0 } else { 0.1 };
                    vec![rust, graph, book]
                })
                .collect())
        }
    }

    #[test]
    fn vector_index_enforces_source_linkage_and_ranks_custom_embeddings()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            VectorMetric::parse_name("cosine"),
            Some(VectorMetric::Cosine)
        );
        assert_eq!(VectorMetric::parse_name("dot"), Some(VectorMetric::Dot));
        assert_eq!(VectorMetric::parse_name("l2"), Some(VectorMetric::L2));
        assert_eq!(VectorMetric::parse_name("bad"), None);

        let mut idx = VectorIndex::default();
        assert!(idx.is_empty());

        let item1 = ItemId::from_bytes(b"rust-doc");
        let item2 = ItemId::from_bytes(b"graph-doc");
        let h1 = blake3::hash(b"rust page").to_hex().to_string();
        let h2 = blake3::hash(b"graph page").to_hex().to_string();
        let p1 = PageRecord {
            page_uri: "page://doc1/p1".to_string(),
            item_id: item1.clone(),
            page_ko_id: derive_ko_id("chunk", b"rust page")?,
            page_number: 1,
            total_pages: 1,
            char_start: 0,
            char_end: 20,
            heading: None,
            word_count: 3,
            content_blake3: h1.clone(),
            text: "Rust ownership systems".to_string(),
        };
        let p2 = PageRecord {
            page_uri: "page://doc2/p1".to_string(),
            item_id: item2.clone(),
            page_ko_id: derive_ko_id("chunk", b"graph page")?,
            page_number: 1,
            total_pages: 1,
            char_start: 0,
            char_end: 20,
            heading: None,
            word_count: 3,
            content_blake3: h2.clone(),
            text: "Knowledge graph traversal".to_string(),
        };

        let provider = CustomKeywordAxisProvider;
        assert_eq!(idx.index_pages_with_provider(&[p1, p2], &provider)?, 2);
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.list_models().len(), 1);

        let hits = idx.search(None, &[1.0, 0.0, 0.0], 2, None)?;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].item_id, item1);
        assert!(hits[0].score > hits[1].score);

        // L2 and Dot model upserts.
        idx.upsert(VectorUpsertInput {
            item_id: item2.clone(),
            page_uri: Some("page://doc2/p1".to_string()),
            source_cas_blake3: h2.clone(),
            ko_id: derive_ko_id("chunk", b"graph page")?,
            model: "l2-space".to_string(),
            metric: VectorMetric::L2,
            model_sha256: None,
            vector: vec![0.0, 2.0],
        })?;
        let l2_hits = idx.search(Some("l2-space"), &[0.0, 2.0], 1, None)?;
        assert!((l2_hits[0].score - 1.0).abs() < 1e-6);

        let jsonl = idx.export_jsonl();
        assert!(jsonl.contains("source_cas_blake3"));

        // Retain prunes orphaned items.
        let mut keep = BTreeSet::new();
        keep.insert(item1.as_str().to_string());
        idx.retain_items(&keep);
        assert_eq!(idx.len(), 1);

        // Negative witnesses: missing source link, empty/NaN/zero/dim mismatch.
        assert!(
            idx.upsert(VectorUpsertInput {
                item_id: item1.clone(),
                page_uri: None,
                source_cas_blake3: "short".to_string(),
                ko_id: derive_ko_id("doc", b"x")?,
                model: "test-axis-3d".to_string(),
                metric: VectorMetric::Cosine,
                model_sha256: None,
                vector: vec![1.0, 0.0, 0.0],
            })
            .is_err()
        );
        assert!(
            idx.upsert(VectorUpsertInput {
                item_id: item1.clone(),
                page_uri: None,
                source_cas_blake3: h1.clone(),
                ko_id: derive_ko_id("doc", b"x")?,
                model: "test-axis-3d".to_string(),
                metric: VectorMetric::Cosine,
                model_sha256: None,
                vector: vec![1.0, 0.0],
            })
            .is_err()
        );
        assert!(
            idx.upsert(VectorUpsertInput {
                item_id: item1.clone(),
                page_uri: None,
                source_cas_blake3: h1.clone(),
                ko_id: derive_ko_id("doc", b"x")?,
                model: "test-axis-3d".to_string(),
                metric: VectorMetric::Cosine,
                model_sha256: None,
                vector: vec![0.0, 0.0, 0.0],
            })
            .is_err()
        );
        assert!(matches!(
            idx.search(None, &[f32::NAN, 1.0, 0.0], 5, None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            idx.search(None, &[1.0, 0.0, 0.0, 0.0], 5, None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            idx.resolve_query_model(None, 99),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            l2_normalize(&[0.0, 0.0]),
            Err(LibraryError::InvalidInput { .. })
        ));
        struct EmptyVecProvider;
        impl EmbeddingProvider for EmptyVecProvider {
            fn provenance(&self) -> EmbeddingProvenance {
                EmbeddingProvenance {
                    model: "bad".to_string(),
                    model_sha256: None,
                    dims: 3,
                    metric: VectorMetric::Dot,
                    normalized: false,
                    quantization: "f32".to_string(),
                }
            }
            fn embed_texts(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
                Ok(Vec::new())
            }
        }
        let p_bad = PageRecord {
            page_uri: "page://doc1/p1".to_string(),
            item_id: item1,
            page_ko_id: derive_ko_id("chunk", b"rust page")?,
            page_number: 1,
            total_pages: 1,
            char_start: 0,
            char_end: 5,
            heading: None,
            word_count: 1,
            content_blake3: h1,
            text: "hello".to_string(),
        };
        assert!(matches!(
            idx.index_pages_with_provider(&[p_bad], &EmptyVecProvider),
            Err(LibraryError::InvalidInput { .. })
        ));
        Ok(())
    }
}
