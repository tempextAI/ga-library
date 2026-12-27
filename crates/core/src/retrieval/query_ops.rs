//! Query execution helpers (`page://`, CAS, BM25, vector, graph, and pure RRF fusion)
//! for [`RetrievalEngine`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::error::LibraryError;
use crate::item::MediaFormat;
use crate::lc_catalog::resolve_entry_call_number;
use crate::metadata::BibliographicIds;
use crate::store::LibraryEntry;

use super::RetrievalEngine;
use super::bm25::{extract_excerpt, tokenize};
use super::graph::GraphNodeKind;
use super::page_index::PageRecord;
use super::rrf::{RrfRankedList, fuse_rrf};
use super::types::{
    RetrievalMode, RetrieveHit, RetrieveRequest, RetrieveResponse, apply_budget_and_pack,
    single_rank, single_score,
};

impl RetrievalEngine {
    pub(super) fn execute_page_lookup(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
    ) -> Result<RetrieveResponse, LibraryError> {
        let page = self.page_index.get_page(&req.query)?;
        let hit = self.build_hit_from_page(
            page,
            entry_map,
            page.text.clone(),
            1.0,
            single_rank("page_index", 1),
            single_score("page_index", 1.0),
        );
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::PageIndex,
            vec!["page_index".to_string()],
            vec![hit],
            1,
            req.budget_chars,
        ))
    }

    pub(super) fn execute_cas_lookup(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
    ) -> Result<RetrieveResponse, LibraryError> {
        let Some(cas) = self.cas.lookup(&req.query) else {
            return Ok(RetrieveResponse {
                query: req.query.clone(),
                mode: RetrievalMode::Cas,
                modalities_used: vec!["cas".to_string()],
                total_candidates: 0,
                budget_chars_used: 0,
                truncated_by_budget: false,
                hits: Vec::new(),
            });
        };
        let hit = self.build_hit_from_item(
            cas.item_id.as_str(),
            entry_map,
            None,
            1.0,
            single_rank("cas", 1),
            single_score("cas", 1.0),
        );
        let hits: Vec<RetrieveHit> = hit.into_iter().collect();
        let total = hits.len();
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::Cas,
            vec!["cas".to_string()],
            hits,
            total,
            req.budget_chars,
        ))
    }

    pub(super) fn execute_single_bm25(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        allowed: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<RetrieveResponse, LibraryError> {
        let text_map = self.page_text_map();
        let bm25_hits = self.bm25.search(&req.query, limit, allowed, &text_map)?;
        let total = bm25_hits.len();
        let mut hits = Vec::with_capacity(total);
        for (idx, h) in bm25_hits.into_iter().enumerate() {
            if let Ok(page) = self.page_index.get_page(&h.page_uri) {
                hits.push(self.build_hit_from_page(
                    page,
                    entry_map,
                    h.snippet,
                    h.score,
                    single_rank("bm25", idx + 1),
                    single_score("bm25", h.score),
                ));
            }
        }
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::Bm25,
            vec!["bm25".to_string()],
            hits,
            total,
            req.budget_chars,
        ))
    }

    pub(super) fn execute_single_vector(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        allowed: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<RetrieveResponse, LibraryError> {
        let qvec = req
            .query_vector
            .as_deref()
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "RetrievalEngine::retrieve(vector)".to_string(),
                reason: "vector mode requires query_vector".to_string(),
            })?;
        let vec_hits = self
            .vectors
            .search(req.embedding_model.as_deref(), qvec, limit, allowed)?;
        let total = vec_hits.len();
        let mut hits = Vec::with_capacity(total);
        for (idx, h) in vec_hits.into_iter().enumerate() {
            let ranks = single_rank("vector", idx + 1);
            let scores = single_score("vector", h.score);
            if let Some(uri) = &h.page_uri
                && let Ok(page) = self.page_index.get_page(uri)
            {
                let snippet = extract_excerpt(&page.text, &[], 240);
                hits.push(
                    self.build_hit_from_page(page, entry_map, snippet, h.score, ranks, scores),
                );
            } else if let Some(hit) = self.build_hit_from_item(
                h.item_id.as_str(),
                entry_map,
                None,
                h.score,
                ranks,
                scores,
            ) {
                hits.push(hit);
            }
        }
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::Vector,
            vec!["vector".to_string()],
            hits,
            total,
            req.budget_chars,
        ))
    }

    pub(super) fn execute_graph_mode(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        allowed: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<RetrieveResponse, LibraryError> {
        let seeds = self.find_graph_seeds(&req.query, allowed);
        let prox = self.graph.proximity_hits(&seeds, limit, allowed);
        let total = prox.len();
        let mut hits = Vec::with_capacity(total);
        for (idx, p) in prox.into_iter().enumerate() {
            if let Some(hit) = self.build_hit_from_item(
                &p.item_id,
                entry_map,
                None,
                p.score,
                single_rank("graph", idx + 1),
                single_score("graph", p.score),
            ) {
                hits.push(hit);
            }
        }
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::Graph,
            vec!["graph".to_string()],
            hits,
            total,
            req.budget_chars,
        ))
    }

    pub(super) fn execute_hybrid_rrf(
        &self,
        req: &RetrieveRequest,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        allowed: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<RetrieveResponse, LibraryError> {
        let candidate_cap = (limit * 4).max(20);
        let mut rrf_lists: Vec<RrfRankedList> = Vec::new();
        let mut modalities_used: Vec<String> = Vec::new();
        let mut snippets: BTreeMap<String, String> = BTreeMap::new();
        let mut seed_items: Vec<String> = Vec::new();

        if !req.query.trim().is_empty() {
            let text_map = self.page_text_map();
            if let Ok(bm25_hits) = self
                .bm25
                .search(&req.query, candidate_cap, allowed, &text_map)
                && !bm25_hits.is_empty()
            {
                modalities_used.push("bm25".to_string());
                let mut items = Vec::with_capacity(bm25_hits.len());
                for (idx, h) in bm25_hits.into_iter().enumerate() {
                    if idx < 2 && !seed_items.contains(&h.item_id.as_str().to_string()) {
                        seed_items.push(h.item_id.as_str().to_string());
                    }
                    snippets.insert(h.page_uri.clone(), h.snippet);
                    items.push((h.page_uri, h.score));
                }
                rrf_lists.push(RrfRankedList {
                    modality: "bm25".to_string(),
                    items,
                });
            }
        }

        if let Some(qvec) = req.query_vector.as_deref() {
            let vec_hits = self.vectors.search(
                req.embedding_model.as_deref(),
                qvec,
                candidate_cap,
                allowed,
            )?;
            if !vec_hits.is_empty() {
                modalities_used.push("vector".to_string());
                let mut items = Vec::with_capacity(vec_hits.len());
                for (idx, h) in vec_hits.into_iter().enumerate() {
                    if idx == 0 && !seed_items.contains(&h.item_id.as_str().to_string()) {
                        seed_items.push(h.item_id.as_str().to_string());
                    }
                    let key = h
                        .page_uri
                        .or_else(|| self.first_page_uri(h.item_id.as_str()))
                        .unwrap_or_else(|| h.item_id.as_str().to_string());
                    items.push((key, h.score));
                }
                rrf_lists.push(RrfRankedList {
                    modality: "vector".to_string(),
                    items,
                });
            }
        }

        if !seed_items.is_empty() {
            let prox = self
                .graph
                .proximity_hits(&seed_items, candidate_cap, allowed);
            if !prox.is_empty() {
                modalities_used.push("graph".to_string());
                let items: Vec<(String, f64)> = prox
                    .into_iter()
                    .map(|p| {
                        let key = self.first_page_uri(&p.item_id).unwrap_or(p.item_id);
                        (key, p.score)
                    })
                    .collect();
                rrf_lists.push(RrfRankedList {
                    modality: "graph".to_string(),
                    items,
                });
            }
        }

        let fused = fuse_rrf(&rrf_lists, req.rrf_k, limit)?;
        let total = fused.len();
        let query_terms = tokenize(&req.query);
        let mut hits = Vec::with_capacity(total);
        for f in fused {
            if let Ok(page) = self.page_index.get_page(&f.key) {
                let snippet = snippets
                    .remove(&f.key)
                    .unwrap_or_else(|| extract_excerpt(&page.text, &query_terms, 240));
                hits.push(self.build_hit_from_page(
                    page,
                    entry_map,
                    snippet,
                    f.rrf_score,
                    f.source_ranks,
                    f.source_scores,
                ));
            } else if let Some(hit) = self.build_hit_from_item(
                &f.key,
                entry_map,
                None,
                f.rrf_score,
                f.source_ranks,
                f.source_scores,
            ) {
                hits.push(hit);
            }
        }
        Ok(apply_budget_and_pack(
            &req.query,
            RetrievalMode::Hybrid,
            modalities_used,
            hits,
            total,
            req.budget_chars,
        ))
    }

    fn find_graph_seeds(&self, query: &str, allowed: Option<&BTreeSet<String>>) -> Vec<String> {
        let trimmed = query.trim();
        if self.graph.nodes.contains_key(trimmed) {
            return vec![trimmed.to_string()];
        }
        if let Some(cas) = self.cas.lookup(trimmed) {
            return vec![cas.item_id.as_str().to_string()];
        }
        let text_map = self.page_text_map();
        if let Ok(bm25_hits) = self.bm25.search(trimmed, 5, allowed, &text_map) {
            let mut seeds = Vec::new();
            for h in bm25_hits {
                let s = h.item_id.as_str().to_string();
                if !seeds.contains(&s) {
                    seeds.push(s);
                }
            }
            return seeds;
        }
        Vec::new()
    }

    fn build_hit_from_page(
        &self,
        page: &PageRecord,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        snippet: String,
        score: f64,
        source_ranks: BTreeMap<String, usize>,
        source_scores: BTreeMap<String, f64>,
    ) -> RetrieveHit {
        let entry = entry_map.get(page.item_id.as_str()).copied();
        let (title, authors, source_format, source_path, call_number, lc_section, ids, sha256) =
            entry.map_or_else(
                || {
                    (
                        page.page_uri.clone(),
                        Vec::new(),
                        MediaFormat::Markdown,
                        PathBuf::new(),
                        String::new(),
                        None,
                        BibliographicIds::default(),
                        String::new(),
                    )
                },
                |e| {
                    let call = resolve_entry_call_number(e).format_single_line();
                    (
                        e.title.clone(),
                        e.authors.clone(),
                        e.source_format,
                        e.source_path.clone(),
                        call,
                        e.lc_section.clone(),
                        e.publishing.ids.clone(),
                        e.provenance.source_sha256.clone(),
                    )
                },
            );
        let related_item_ids = self.direct_related_docs(page.item_id.as_str());
        RetrieveHit {
            item_id: page.item_id.clone(),
            ko_id: page.page_ko_id.clone(),
            title,
            authors,
            source_format,
            source_path,
            call_number,
            lc_section,
            ids,
            page_uri: Some(page.page_uri.clone()),
            page_number: Some(page.page_number),
            char_start: Some(page.char_start),
            char_end: Some(page.char_end),
            heading: page.heading.clone(),
            snippet,
            cas_blake3: page.content_blake3.clone(),
            source_sha256: sha256,
            score,
            source_ranks,
            source_scores,
            related_item_ids,
        }
    }

    fn build_hit_from_item(
        &self,
        item_id: &str,
        entry_map: &BTreeMap<String, &LibraryEntry>,
        snippet_override: Option<String>,
        score: f64,
        source_ranks: BTreeMap<String, usize>,
        source_scores: BTreeMap<String, f64>,
    ) -> Option<RetrieveHit> {
        if let Some(first_uri) = self.first_page_uri(item_id)
            && let Ok(page) = self.page_index.get_page(&first_uri)
        {
            let snippet = snippet_override.unwrap_or_else(|| extract_excerpt(&page.text, &[], 240));
            return Some(self.build_hit_from_page(
                page,
                entry_map,
                snippet,
                score,
                source_ranks,
                source_scores,
            ));
        }
        let entry = entry_map.get(item_id).copied()?;
        let cas = self.cas.lookup(item_id);
        Some(RetrieveHit {
            item_id: entry.book_id.clone(),
            ko_id: cas.map_or_else(String::new, |c| c.ko_id.clone()),
            title: entry.title.clone(),
            authors: entry.authors.clone(),
            source_format: entry.source_format,
            source_path: entry.source_path.clone(),
            call_number: resolve_entry_call_number(entry).format_single_line(),
            lc_section: entry.lc_section.clone(),
            ids: entry.publishing.ids.clone(),
            page_uri: None,
            page_number: None,
            char_start: None,
            char_end: None,
            heading: None,
            snippet: snippet_override.unwrap_or_else(|| entry.title.clone()),
            cas_blake3: entry.provenance.source_blake3.clone(),
            source_sha256: entry.provenance.source_sha256.clone(),
            score,
            source_ranks,
            source_scores,
            related_item_ids: self.direct_related_docs(item_id),
        })
    }

    fn direct_related_docs(&self, item_id: &str) -> Vec<String> {
        self.graph
            .neighbors(item_id, 2, None)
            .map(|ns| {
                ns.into_iter()
                    .filter(|n| n.node.kind == GraphNodeKind::Document && n.node.id != item_id)
                    .map(|n| n.node.id)
                    .take(5)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn first_page_uri(&self, item_id: &str) -> Option<String> {
        self.page_index
            .item_pages
            .get(item_id)
            .and_then(|v| v.first().cloned())
    }

    fn page_text_map(&self) -> BTreeMap<String, &str> {
        self.page_index
            .pages
            .iter()
            .map(|(k, v)| (k.clone(), v.text.as_str()))
            .collect()
    }
}
