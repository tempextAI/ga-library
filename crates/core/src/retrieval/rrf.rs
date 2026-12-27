//! Pure rank-only Reciprocal Rank Fusion (RRF) matching Genesis OSM Edge
//! `modality-hybrid-rrf.md` §3:
//!
//! `score(d) = Σ 1.0 / (k + rank_i(d))` with default `k = 60.0` and 1-based ranks.
//!
//! Never applies arbitrary per-modality scalar weights; preserves every signal's
//! 1-based rank and raw score for transparent agent verification and diagnostics.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;

/// Standard RRF smoothing constant (`k = 60`, Cormack et al. 2009 / `modality-hybrid-rrf.md`).
pub const DEFAULT_RRF_K: f64 = 60.0;

/// One modality's already-ranked result list fed into [`fuse_rrf`].
#[derive(Debug, Clone, PartialEq)]
pub struct RrfRankedList {
    /// Modality identifier (`"bm25"`, `"vector"`, `"graph"`).
    pub modality: String,
    /// Ordered `(key, raw_score)` pairs in descending modality relevance order.
    pub items: Vec<(String, f64)>,
}

/// One fused candidate carrying pure RRF score plus full per-modality rank diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RrfFusedHit {
    /// Candidate key (usually `page_uri` or `ItemId`).
    pub key: String,
    /// Pure rank-only Reciprocal Rank Fusion score.
    pub rrf_score: f64,
    /// 1-based rank achieved in each contributing modality.
    pub source_ranks: BTreeMap<String, usize>,
    /// Original modality-native score in each contributing modality.
    pub source_scores: BTreeMap<String, f64>,
}

/// Fuse multiple ranked lists using pure Reciprocal Rank Fusion (`1.0 / (k + rank)`).
pub fn fuse_rrf(
    lists: &[RrfRankedList],
    rrf_k: f64,
    limit: usize,
) -> Result<Vec<RrfFusedHit>, LibraryError> {
    if !rrf_k.is_finite() || rrf_k <= 0.0 {
        return Err(LibraryError::InvalidInput {
            context: "fuse_rrf".to_string(),
            reason: format!("rrf_k must be finite and > 0 (got {rrf_k})"),
        });
    }
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut fused: BTreeMap<String, (usize, RrfFusedHit)> = BTreeMap::new();

    for (list_idx, list) in lists.iter().enumerate() {
        for (idx, (key, raw_score)) in list.items.iter().enumerate() {
            let rank = idx + 1;
            let contrib = 1.0 / (rrf_k + rank as f64);
            let (first_list_idx, slot) = fused.entry(key.clone()).or_insert_with(|| {
                (
                    list_idx,
                    RrfFusedHit {
                        key: key.clone(),
                        rrf_score: 0.0,
                        source_ranks: BTreeMap::new(),
                        source_scores: BTreeMap::new(),
                    },
                )
            });
            // Guard against duplicate keys within a single modality list (keep best rank).
            if !slot.source_ranks.contains_key(&list.modality) {
                *first_list_idx = (*first_list_idx).min(list_idx);
                slot.rrf_score += contrib;
                slot.source_ranks.insert(list.modality.clone(), rank);
                slot.source_scores.insert(list.modality.clone(), *raw_score);
            }
        }
    }

    let mut ranked: Vec<(usize, RrfFusedHit)> = fused.into_values().collect();
    ranked.sort_by(|(a_list, a), (b_list, b)| {
        b.rrf_score
            .total_cmp(&a.rrf_score)
            .then_with(|| b.source_ranks.len().cmp(&a.source_ranks.len()))
            .then_with(|| a_list.cmp(b_list))
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut out: Vec<RrfFusedHit> = ranked.into_iter().map(|(_, h)| h).collect();
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_promotes_multi_modal_consensus_and_validates_k() -> Result<(), Box<dyn std::error::Error>>
    {
        let bm25 = RrfRankedList {
            modality: "bm25".to_string(),
            items: vec![
                ("page://a/p1".to_string(), 9.2),
                ("page://b/p1".to_string(), 7.4),
            ],
        };
        let vector = RrfRankedList {
            modality: "vector".to_string(),
            items: vec![
                ("page://b/p1".to_string(), 0.91),
                ("page://c/p1".to_string(), 0.85),
            ],
        };
        let graph = RrfRankedList {
            modality: "graph".to_string(),
            items: vec![("page://b/p1".to_string(), 1.5)],
        };

        let fused = fuse_rrf(&[bm25, vector, graph], DEFAULT_RRF_K, 10)?;
        assert_eq!(fused.len(), 3);
        // `page://b/p1` appears in all 3 modalities so pure RRF ranks it #1.
        assert_eq!(fused[0].key, "page://b/p1");
        let expected_b = (1.0 / 62.0) + (1.0 / 61.0) + (1.0 / 61.0);
        assert!((fused[0].rrf_score - expected_b).abs() < 1e-12);
        assert_eq!(fused[0].source_ranks.get("bm25"), Some(&2));
        assert_eq!(fused[0].source_ranks.get("vector"), Some(&1));
        assert_eq!(fused[0].source_ranks.get("graph"), Some(&1));

        // Negative witnesses for invalid k.
        assert!(fuse_rrf(&[], 0.0, 5).is_err());
        assert!(fuse_rrf(&[], -10.0, 5).is_err());
        assert!(fuse_rrf(&[], f64::NAN, 5).is_err());
        Ok(())
    }
}
