//! Pure-Rust Okapi BM25 full-text lexical inverted index (`k1 = 1.2`, `b = 0.75`).
//!
//! Indexes both document-level bibliographic metadata (title, authors, ISBN/ASIN/DOI,
//! LC call number, tags, subjects) with field boosts and page-level passages
//! (`page://<doc_id>/p<N>`), supporting multi-term queries, exact quoted phrases,
//! negation terms (`-term`), and centered excerpt snippet extraction.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::ItemId;
use crate::lc_catalog::resolve_entry_call_number;
use crate::store::LibraryEntry;

use super::page_index::PageRecord;

/// Standard Okapi BM25 term-frequency saturation parameter.
pub const DEFAULT_BM25_K1: f64 = 1.2;
/// Standard Okapi BM25 document-length normalization parameter.
pub const DEFAULT_BM25_B: f64 = 0.75;

/// One BM25 indexed passage unit (corresponding to one `page://` record).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bm25DocumentMeta {
    /// Stable passage key (`page://<doc_short>/p<N>`).
    pub page_uri: String,
    /// Owning catalog item identifier.
    pub item_id: ItemId,
    /// Weighted token length of this indexed document.
    pub doc_len: f64,
    /// Lowercased searchable text used for phrase verification and snippet extraction.
    pub body_lower: String,
}

/// One scored BM25 search result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bm25Hit {
    /// Matched `page://` URI.
    pub page_uri: String,
    /// Parent catalog item identifier.
    pub item_id: ItemId,
    /// Okapi BM25 relevance score.
    pub score: f64,
    /// Query terms that matched inside this document.
    pub matched_terms: Vec<String>,
    /// Extracted excerpt snippet around the best matching region.
    pub snippet: String,
}

/// Persistent Okapi BM25 inverted index (`retrieval/bm25.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bm25Index {
    /// Term frequency saturation (`k1`).
    pub k1: f64,
    /// Length normalization (`b`).
    pub b: f64,
    /// Indexed passage metadata keyed by `page_uri`.
    #[serde(default)]
    pub docs: BTreeMap<String, Bm25DocumentMeta>,
    /// Inverted postings: `term -> (page_uri -> weighted_term_freq)`.
    #[serde(default)]
    pub postings: BTreeMap<String, BTreeMap<String, f64>>,
    /// Average weighted document length across `docs`.
    #[serde(default)]
    pub avg_doc_len: f64,
}

impl Default for Bm25Index {
    fn default() -> Self {
        Self {
            k1: DEFAULT_BM25_K1,
            b: DEFAULT_BM25_B,
            docs: BTreeMap::new(),
            postings: BTreeMap::new(),
            avg_doc_len: 0.0,
        }
    }
}

impl Bm25Index {
    /// Index one catalog entry's pages into the inverted index, replacing any prior pages for `entry.book_id`.
    pub fn index_entry_pages(&mut self, entry: &LibraryEntry, pages: &[PageRecord]) {
        self.remove_item(&entry.book_id);
        let meta_tokens = build_weighted_metadata_tokens(entry);

        for page in pages {
            let mut tf: BTreeMap<String, f64> = BTreeMap::new();
            let mut doc_len = 0.0f64;

            // Apply bibliographic field boosts on every page so identifier/author queries hit cleanly.
            let meta_scale = if page.page_number == 1 { 1.0 } else { 0.35 };
            for (tok, weight) in &meta_tokens {
                let w = weight * meta_scale;
                *tf.entry(tok.clone()).or_insert(0.0) += w;
                doc_len += w;
            }
            if let Some(heading) = &page.heading {
                for tok in tokenize(heading) {
                    *tf.entry(tok).or_insert(0.0) += 1.8;
                    doc_len += 1.8;
                }
            }
            for tok in tokenize(&page.text) {
                *tf.entry(tok).or_insert(0.0) += 1.0;
                doc_len += 1.0;
            }

            for (term, freq) in tf {
                self.postings
                    .entry(term)
                    .or_default()
                    .insert(page.page_uri.clone(), freq);
            }
            let combined_lower = format!(
                "{} {} {}",
                entry.title.to_ascii_lowercase(),
                page.heading.as_deref().unwrap_or("").to_ascii_lowercase(),
                page.text.to_ascii_lowercase()
            );
            self.docs.insert(
                page.page_uri.clone(),
                Bm25DocumentMeta {
                    page_uri: page.page_uri.clone(),
                    item_id: entry.book_id.clone(),
                    doc_len: doc_len.max(1.0),
                    body_lower: combined_lower,
                },
            );
        }
        self.recompute_avg_len();
    }

    /// Remove all indexed passages belonging to `item_id`.
    pub fn remove_item(&mut self, item_id: &ItemId) {
        let to_remove: BTreeSet<String> = self
            .docs
            .iter()
            .filter(|(_, meta)| &meta.item_id == item_id)
            .map(|(k, _)| k.clone())
            .collect();
        if to_remove.is_empty() {
            return;
        }
        for uri in &to_remove {
            self.docs.remove(uri);
        }
        self.postings.retain(|_, docs_map| {
            docs_map.retain(|uri, _| !to_remove.contains(uri));
            !docs_map.is_empty()
        });
        self.recompute_avg_len();
    }

    /// Execute an Okapi BM25 query over the indexed corpus, optionally restricting results
    /// to `allowed_items` (when faceted LC/tag/collection filters are active).
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        allowed_items: Option<&BTreeSet<String>>,
        page_texts: &BTreeMap<String, &str>,
    ) -> Result<Vec<Bm25Hit>, LibraryError> {
        let parsed = parse_bm25_query(query)?;
        let n_docs = self.docs.len() as f64;
        if n_docs <= 0.0 || limit == 0 {
            return Ok(Vec::new());
        }
        let avgdl = self.avg_doc_len.max(1.0);
        let mut scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut matched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for term in &parsed.positive_terms {
            let Some(postings) = self.postings.get(term) else {
                continue;
            };
            let df = postings.len() as f64;
            let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln();
            for (page_uri, &tf) in postings {
                let Some(meta) = self.docs.get(page_uri) else {
                    continue;
                };
                if let Some(allowed) = allowed_items
                    && !allowed.contains(meta.item_id.as_str())
                {
                    continue;
                }
                let denom = tf + self.k1 * (1.0 - self.b + self.b * (meta.doc_len / avgdl));
                let contrib = idf * ((tf * (self.k1 + 1.0)) / denom.max(f64::EPSILON));
                *scores.entry(page_uri.clone()).or_insert(0.0) += contrib;
                matched
                    .entry(page_uri.clone())
                    .or_default()
                    .insert(term.clone());
            }
        }

        let mut hits = Vec::new();
        for (page_uri, mut score) in scores {
            let Some(meta) = self.docs.get(&page_uri) else {
                continue;
            };
            if parsed
                .excluded_terms
                .iter()
                .any(|neg| meta.body_lower.contains(neg))
            {
                continue;
            }
            if !parsed
                .phrases
                .iter()
                .all(|phrase| meta.body_lower.contains(phrase))
            {
                continue;
            }
            if !parsed.phrases.is_empty() {
                score *= 1.25;
            }
            let terms_vec: Vec<String> = matched
                .remove(&page_uri)
                .map(|s| s.into_iter().collect())
                .unwrap_or_default();
            let raw_text = page_texts.get(&page_uri).copied().unwrap_or("");
            let snippet = extract_excerpt(raw_text, &terms_vec, 240);
            hits.push(Bm25Hit {
                page_uri,
                item_id: meta.item_id.clone(),
                score,
                matched_terms: terms_vec,
                snippet,
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.page_uri.cmp(&b.page_uri))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    /// Number of unique lexical terms in the inverted index.
    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.postings.len()
    }

    /// Number of indexed page documents.
    #[must_use]
    pub fn doc_count(&self) -> usize {
        self.docs.len()
    }

    fn recompute_avg_len(&mut self) {
        if self.docs.is_empty() {
            self.avg_doc_len = 0.0;
        } else {
            let sum: f64 = self.docs.values().map(|d| d.doc_len).sum();
            self.avg_doc_len = sum / self.docs.len() as f64;
        }
    }
}

struct ParsedBm25Query {
    positive_terms: Vec<String>,
    phrases: Vec<String>,
    excluded_terms: Vec<String>,
}

fn parse_bm25_query(query: &str) -> Result<ParsedBm25Query, LibraryError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(LibraryError::InvalidInput {
            context: "Bm25Index::search".to_string(),
            reason: "search query must not be empty".to_string(),
        });
    }
    let mut phrases = Vec::new();
    let mut remainder = String::new();
    let mut in_quote = false;
    let mut cur_phrase = String::new();

    for ch in trimmed.chars() {
        if ch == '"' {
            if in_quote {
                let clean = cur_phrase.trim().to_ascii_lowercase();
                if !clean.is_empty() {
                    phrases.push(clean);
                }
                cur_phrase.clear();
            }
            in_quote = !in_quote;
        } else if in_quote {
            cur_phrase.push(ch);
        } else {
            remainder.push(ch);
        }
    }
    if in_quote && !cur_phrase.trim().is_empty() {
        remainder.push(' ');
        remainder.push_str(&cur_phrase);
    }

    let mut positive_set = BTreeSet::new();
    let mut excluded_terms = Vec::new();
    for phrase in &phrases {
        for tok in tokenize(phrase) {
            positive_set.insert(tok);
        }
    }
    let mut negate_next = false;
    for raw_word in remainder.split_whitespace() {
        if raw_word.eq_ignore_ascii_case("NOT") {
            negate_next = true;
            continue;
        }
        if raw_word.eq_ignore_ascii_case("AND") || raw_word.eq_ignore_ascii_case("OR") {
            continue;
        }
        let is_neg = negate_next || raw_word.starts_with('-');
        negate_next = false;
        let word = raw_word.trim_start_matches('-');
        for tok in tokenize(word) {
            if is_neg {
                excluded_terms.push(tok);
            } else {
                positive_set.insert(tok);
            }
        }
    }
    let positive_terms: Vec<String> = positive_set.into_iter().collect();
    if positive_terms.is_empty() {
        return Err(LibraryError::InvalidInput {
            context: "Bm25Index::search".to_string(),
            reason: "search query produced zero searchable tokens".to_string(),
        });
    }
    Ok(ParsedBm25Query {
        positive_terms,
        phrases,
        excluded_terms,
    })
}

fn build_weighted_metadata_tokens(entry: &LibraryEntry) -> Vec<(String, f64)> {
    let mut out = Vec::with_capacity(16 + entry.authors.len() * 2 + entry.tags.len());
    for tok in tokenize(&entry.title) {
        out.push((tok, 3.0));
    }
    for author in &entry.authors {
        for tok in tokenize(author) {
            out.push((tok, 2.2));
        }
    }
    for tag in &entry.tags {
        for tok in tokenize(tag) {
            out.push((tok, 2.0));
        }
    }
    for col in &entry.collections {
        for tok in tokenize(col) {
            out.push((tok, 1.6));
        }
    }
    for subj in &entry.publishing.subjects {
        for tok in tokenize(&subj.heading) {
            out.push((tok, 1.8));
        }
    }
    let call = resolve_entry_call_number(entry).format_single_line();
    for tok in tokenize(&call) {
        out.push((tok, 2.4));
    }
    let ids = &entry.publishing.ids;
    for id_opt in [
        ids.isbn_13.as_deref(),
        ids.isbn_10.as_deref(),
        ids.asin.as_deref(),
        ids.doi.as_deref(),
        ids.lccn.as_deref(),
        ids.oclc.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        for tok in tokenize(id_opt) {
            out.push((tok, 3.2));
        }
    }
    for val in entry.provenance.raw_metadata.values() {
        let text = match val {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => continue,
        };
        for tok in tokenize(&text) {
            out.push((tok, 1.8));
        }
    }
    out
}

/// Tokenize text into lowercase alphanumeric terms, preserving bibliographic codes.
#[must_use]
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            if cur.len() >= 2 || cur.chars().all(|c| c.is_ascii_digit()) {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if !cur.is_empty() && (cur.len() >= 2 || cur.chars().all(|c| c.is_ascii_digit())) {
        out.push(cur);
    }
    out
}

/// Extract a clean centered excerpt around the earliest matching query term.
#[must_use]
pub fn extract_excerpt(text: &str, terms: &[String], max_chars: usize) -> String {
    let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let lower = normalized.to_ascii_lowercase();
    let mut hit_byte = None;
    for t in terms {
        if let Some(pos) = lower.find(t) {
            hit_byte = Some(hit_byte.map_or(pos, |prev: usize| prev.min(pos)));
        }
    }
    let chars: Vec<char> = normalized.chars().collect();
    let match_char = hit_byte
        .map(|b| lower[..b.min(lower.len())].chars().count())
        .unwrap_or(0);
    let half = max_chars / 2;
    let start = match_char.saturating_sub(half / 2);
    let end = (start + max_chars).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    out.push_str(slice.trim());
    if end < chars.len() {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::LibraryStore;
    use crate::retrieval::page_index::PageIndex;

    #[test]
    fn bm25_ranks_exact_terms_phrases_exclusions_and_bibliographic_ids()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = LibraryStore::open(dir.path().join("lib"))?;
        let f1 = dir.path().join("rust.md");
        let f2 = dir.path().join("cooking.md");
        fs::write(
            &f1,
            "---\ntitle: Rust Borrow Checker\nisbn_13: 9780131103627\n---\n# Ownership\n\nDeterministic lifetimes prevent dangling pointers and data races.\n",
        )?;
        fs::write(
            &f2,
            "---\ntitle: Sourdough Baking\n---\n# Fermentation\n\nNatural levain starter develops deep flavor overnight.\n",
        )?;
        let e1 = store.register_file(&f1, None, None)?;
        let e2 = store.register_file(&f2, None, None)?;

        let mut pages = PageIndex::default();
        let b1 = crate::io_util::read_bytes_bounded(&f1, 1_048_576, "bm25_test")?;
        let b2 = crate::io_util::read_bytes_bounded(&f2, 1_048_576, "bm25_test")?;
        let p1 = pages.index_entry(&e1, &b1)?;
        let p2 = pages.index_entry(&e2, &b2)?;

        let mut bm25 = Bm25Index::default();
        bm25.index_entry_pages(&e1, &p1);
        bm25.index_entry_pages(&e2, &p2);
        assert_eq!(bm25.doc_count(), 2);
        assert!(bm25.vocab_size() > 10);

        let text_map: BTreeMap<String, &str> = pages
            .pages
            .iter()
            .map(|(k, v)| (k.clone(), v.text.as_str()))
            .collect();

        // Exact term query ranks Rust document first.
        let hits = bm25.search("dangling pointers lifetimes", 5, None, &text_map)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item_id, e1.book_id);
        assert!(hits[0].score > 0.0);
        assert!(hits[0].snippet.contains("lifetimes"));

        // Exact ISBN bibliographic lookup works via BM25 boost.
        let isbn_hits = bm25.search("9780131103627", 5, None, &text_map)?;
        assert_eq!(isbn_hits.len(), 1);
        assert_eq!(isbn_hits[0].item_id, e1.book_id);

        // Quoted phrase & exclusion operator.
        let phrase_hits = bm25.search("\"data races\" -sourdough", 5, None, &text_map)?;
        assert_eq!(phrase_hits.len(), 1);
        let excluded = bm25.search("lifetimes -dangling", 5, None, &text_map)?;
        assert!(excluded.is_empty());

        // Direct tests for tokenize, extract_excerpt, and parse_bm25_query error witness.
        assert_eq!(
            tokenize("Rust-2024 QA76.73"),
            vec!["rust", "2024", "qa76", "73"]
        );
        assert!(
            extract_excerpt("One two three four five six", &["three".to_string()], 12)
                .contains("three")
        );
        assert!(matches!(
            parse_bm25_query(""),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            bm25.search("", 5, None, &text_map),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            bm25.search("   !!!   ", 5, None, &text_map),
            Err(LibraryError::InvalidInput { .. })
        ));
        Ok(())
    }
}
