//! Structured deterministic Page Indexing (`page://<doc_id>/p<N>`) for AI agents.
//!
//! Aligns with the Genesis OSM Edge Page Index modality ("list then open, before
//! hybrid"): long documents are split into overlapping character-bounded pages
//! with stable `page://` URIs, heading breadcrumbs, deterministic `ko:chunk:*`
//! IDs, and parent `ItemId` linkage so agents fetch exact passages instead of
//! loading entire books into context.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::{ItemId, MediaFormat};
use crate::osm_edge::derive_ko_id;
use crate::store::LibraryEntry;

use super::page_extract::extract_epub_chapters;
pub use super::page_extract::extract_indexable_text;
pub(crate) use super::page_extract::inspect_epub_metrics;

/// Default target character length per indexed page (`modality-page-index.md`).
pub const DEFAULT_PAGE_SIZE_HINT: usize = 4_000;
/// Default character overlap between consecutive pages for sentence continuity.
pub const DEFAULT_PAGE_OVERLAP_CHARS: usize = 200;

/// Configuration controlling deterministic page segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageIndexConfig {
    /// Approximate Unicode character count per page (minimum 200).
    pub page_size_hint: usize,
    /// Trailing characters repeated at the start of the next page (strictly `< page_size_hint / 2`).
    pub overlap_chars: usize,
}

impl Default for PageIndexConfig {
    fn default() -> Self {
        Self {
            page_size_hint: DEFAULT_PAGE_SIZE_HINT,
            overlap_chars: DEFAULT_PAGE_OVERLAP_CHARS,
        }
    }
}

/// One addressable indexed page belonging to a cataloged [`LibraryEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRecord {
    /// Stable agent-addressable URI (`page://<doc_short_id>/p<1-based>`).
    pub page_uri: String,
    /// Parent catalog item identifier.
    pub item_id: ItemId,
    /// Deterministic KO v6.0 chunk identifier (`ko:chunk:<hex16>:<hex16>`).
    pub page_ko_id: String,
    /// 1-based page number within the document.
    pub page_number: usize,
    /// Total indexed pages for the parent document.
    pub total_pages: usize,
    /// Start Unicode character offset within extracted document text.
    pub char_start: usize,
    /// Exclusive end Unicode character offset within extracted document text.
    pub char_end: usize,
    /// Nearest section heading preceding or starting on this page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// Word count on this page.
    pub word_count: usize,
    /// Lowercase 64-hex BLAKE3 digest of `text`.
    pub content_blake3: String,
    /// Full normalized plain text of this page.
    pub text: String,
}

/// Lightweight page outline returned by [`PageIndex::list_pages`] ("list then open").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageOutlineItem {
    /// Stable URI (`page://<doc_short_id>/p<N>`).
    pub page_uri: String,
    /// Parent item identifier.
    pub item_id: ItemId,
    /// Deterministic `ko:chunk:*` identifier.
    pub page_ko_id: String,
    /// 1-based page number.
    pub page_number: usize,
    /// Total pages in parent item.
    pub total_pages: usize,
    /// Start Unicode character offset.
    pub char_start: usize,
    /// End Unicode character offset.
    pub char_end: usize,
    /// Optional section heading breadcrumb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// Word count on this page.
    pub word_count: usize,
    /// Lowercase 64-hex BLAKE3 digest of page text.
    pub content_blake3: String,
    /// First ~160 characters for rapid agent triage without loading full page bodies.
    pub preview: String,
}

/// Persistent Page Index mapping `page://` URIs and parent `ItemId`s (`retrieval/pages.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageIndex {
    /// Active chunking configuration.
    #[serde(default)]
    pub config: PageIndexConfig,
    /// All pages keyed by `page_uri`.
    #[serde(default)]
    pub pages: BTreeMap<String, PageRecord>,
    /// Ordered list of `page_uri`s per parent `ItemId` wire string.
    #[serde(default)]
    pub item_pages: BTreeMap<String, Vec<String>>,
}

impl PageIndex {
    /// Construct an empty page index with custom chunking settings.
    pub fn with_config(config: PageIndexConfig) -> Result<Self, LibraryError> {
        validate_page_config(config)?;
        Ok(Self {
            config,
            pages: BTreeMap::new(),
            item_pages: BTreeMap::new(),
        })
    }

    /// Extract clean readable text from `entry` + `payload_bytes`, segment into overlapping
    /// addressable pages, and replace any prior pages for `entry.book_id`.
    pub fn index_entry(
        &mut self,
        entry: &LibraryEntry,
        payload_bytes: &[u8],
    ) -> Result<Vec<PageRecord>, LibraryError> {
        validate_page_config(self.config)?;
        self.remove_item(&entry.book_id);

        let doc_short = short_doc_slug(&entry.book_id);
        let segments = build_entry_page_segments(entry, payload_bytes, self.config);
        let total_pages = segments.len().max(1);
        let mut created = Vec::with_capacity(total_pages);
        let mut uris = Vec::with_capacity(total_pages);

        for (idx, seg) in segments.into_iter().enumerate() {
            let page_number = idx + 1;
            let page_uri = format!("page://{doc_short}/p{page_number}");
            let page_ko_id = derive_ko_id("chunk", seg.text.as_bytes())?;
            let content_blake3 = blake3::hash(seg.text.as_bytes()).to_hex().to_string();
            let word_count = seg.text.split_whitespace().count();
            let rec = PageRecord {
                page_uri: page_uri.clone(),
                item_id: entry.book_id.clone(),
                page_ko_id,
                page_number,
                total_pages,
                char_start: seg.char_start,
                char_end: seg.char_end,
                heading: seg.heading,
                word_count,
                content_blake3,
                text: seg.text,
            };
            uris.push(page_uri.clone());
            self.pages.insert(page_uri, rec.clone());
            created.push(rec);
        }
        self.item_pages
            .insert(entry.book_id.as_str().to_string(), uris);
        Ok(created)
    }

    /// Remove all indexed pages belonging to `item_id`.
    pub fn remove_item(&mut self, item_id: &ItemId) {
        if let Some(old_uris) = self.item_pages.remove(item_id.as_str()) {
            for uri in old_uris {
                self.pages.remove(&uri);
            }
        }
    }

    /// Return lightweight outlines for all pages of `item_id` (or prefix match).
    #[must_use]
    pub fn list_pages(&self, item_id_or_prefix: &str) -> Vec<PageOutlineItem> {
        let needle = item_id_or_prefix.trim();
        let uris = self.item_pages.get(needle).or_else(|| {
            self.item_pages
                .iter()
                .find(|(k, _)| k.starts_with(needle) || k.ends_with(needle))
                .map(|(_, v)| v)
        });
        let Some(uris) = uris else {
            return Vec::new();
        };
        uris.iter()
            .filter_map(|u| self.pages.get(u))
            .map(page_to_outline)
            .collect()
    }

    /// Open a single indexed page by its exact `page://` URI.
    pub fn get_page(&self, page_uri: &str) -> Result<&PageRecord, LibraryError> {
        let trimmed = page_uri.trim();
        if !trimmed.starts_with("page://") {
            return Err(LibraryError::InvalidInput {
                context: "PageIndex::get_page".to_string(),
                reason: format!("page URI '{trimmed}' must start with 'page://'"),
            });
        }
        self.pages
            .get(trimmed)
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "PageIndex::get_page".to_string(),
                reason: format!("page URI '{trimmed}' not found in page index"),
            })
    }

    /// Total number of indexed pages across all cataloged documents.
    #[must_use]
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    /// Return `true` when no pages are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }
}

/// Derive the compact 16-hex document slug used inside `page://<slug>/p<N>`.
#[must_use]
pub fn short_doc_slug(item_id: &ItemId) -> String {
    let bare = item_id
        .as_str()
        .strip_prefix("blake3:")
        .unwrap_or(item_id.as_str());
    let slug: String = bare
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    if slug.is_empty() {
        "doc".to_string()
    } else {
        slug
    }
}

fn validate_page_config(cfg: PageIndexConfig) -> Result<(), LibraryError> {
    if cfg.page_size_hint < 200 {
        return Err(LibraryError::InvalidInput {
            context: "PageIndexConfig".to_string(),
            reason: format!(
                "page_size_hint ({}) must be at least 200 characters",
                cfg.page_size_hint
            ),
        });
    }
    if cfg.overlap_chars * 2 >= cfg.page_size_hint {
        return Err(LibraryError::InvalidInput {
            context: "PageIndexConfig".to_string(),
            reason: format!(
                "overlap_chars ({}) must be strictly less than half of page_size_hint ({})",
                cfg.overlap_chars, cfg.page_size_hint
            ),
        });
    }
    Ok(())
}

fn page_to_outline(rec: &PageRecord) -> PageOutlineItem {
    let compact: String = rec
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    PageOutlineItem {
        page_uri: rec.page_uri.clone(),
        item_id: rec.item_id.clone(),
        page_ko_id: rec.page_ko_id.clone(),
        page_number: rec.page_number,
        total_pages: rec.total_pages,
        char_start: rec.char_start,
        char_end: rec.char_end,
        heading: rec.heading.clone(),
        word_count: rec.word_count,
        content_blake3: rec.content_blake3.clone(),
        preview: compact,
    }
}

struct PageSegment {
    char_start: usize,
    char_end: usize,
    heading: Option<String>,
    text: String,
}

fn build_entry_page_segments(
    entry: &LibraryEntry,
    payload_bytes: &[u8],
    cfg: PageIndexConfig,
) -> Vec<PageSegment> {
    if entry.source_format == MediaFormat::Pdf
        && let Some(pdf_pages) = super::pdf_pages::extract_pdf_pages(payload_bytes)
        && !pdf_pages.is_empty()
    {
        return build_pdf_aligned_segments(pdf_pages);
    }
    if entry.source_format == MediaFormat::Epub
        && let Some(chapters) = extract_epub_chapters(payload_bytes)
        && !chapters.is_empty()
    {
        return build_epub_chapter_segments(chapters, cfg);
    }
    let extracted = extract_indexable_text(entry, payload_bytes);
    segment_text_pages(&extracted, cfg)
}

fn build_pdf_aligned_segments(pdf_pages: Vec<String>) -> Vec<PageSegment> {
    let mut out = Vec::with_capacity(pdf_pages.len());
    let mut char_cursor = 0usize;
    for (idx, page_text) in pdf_pages.into_iter().enumerate() {
        let len = page_text.chars().count();
        let page_num = idx + 1;
        out.push(PageSegment {
            char_start: char_cursor,
            char_end: char_cursor + len,
            heading: Some(format!("Page {page_num}")),
            text: page_text,
        });
        char_cursor = char_cursor.saturating_add(len).saturating_add(2);
    }
    out
}

fn build_epub_chapter_segments(
    chapters: Vec<(Option<String>, String)>,
    cfg: PageIndexConfig,
) -> Vec<PageSegment> {
    let mut out = Vec::new();
    let mut char_cursor = 0usize;
    for (chapter_title, body) in chapters {
        let ch_len = body.chars().count();
        let sub_segs = segment_text_pages(&body, cfg);
        for mut seg in sub_segs {
            seg.char_start = char_cursor.saturating_add(seg.char_start);
            seg.char_end = char_cursor.saturating_add(seg.char_end);
            if seg.heading.is_none() {
                seg.heading.clone_from(&chapter_title);
            }
            out.push(seg);
        }
        char_cursor = char_cursor.saturating_add(ch_len).saturating_add(2);
    }
    out
}

fn segment_text_pages(text: &str, cfg: PageIndexConfig) -> Vec<PageSegment> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec![PageSegment {
            char_start: 0,
            char_end: 0,
            heading: None,
            text: String::new(),
        }];
    }
    let char_offsets: Vec<usize> = trimmed.char_indices().map(|(b, _)| b).collect();
    let total_chars = char_offsets.len();
    let est_pages = (total_chars / cfg.page_size_hint.max(1))
        .saturating_add(1)
        .min(4_096);
    let mut out = Vec::with_capacity(est_pages);
    let mut start_char = 0usize;
    let mut running_heading: Option<String> = None;

    const MAX_PAGES_PER_DOC: usize = 50_000;
    for _ in 0..MAX_PAGES_PER_DOC {
        if start_char >= total_chars {
            break;
        }
        let target_end = (start_char + cfg.page_size_hint).min(total_chars);
        let end_char = if target_end < total_chars {
            choose_clean_break(trimmed, &char_offsets, start_char, target_end)
        } else {
            total_chars
        };
        let byte_start = char_offsets[start_char];
        let byte_end = if end_char < total_chars {
            char_offsets[end_char]
        } else {
            trimmed.len()
        };
        let slice = trimmed[byte_start..byte_end].trim();
        let page_heading = find_first_heading(slice).or_else(|| running_heading.clone());
        if let Some(last_h) = find_last_heading(slice) {
            running_heading = Some(last_h);
        }
        out.push(PageSegment {
            char_start: start_char,
            char_end: end_char,
            heading: page_heading,
            text: slice.to_string(),
        });
        if end_char >= total_chars {
            break;
        }
        let next_start = end_char.saturating_sub(cfg.overlap_chars);
        start_char = if next_start <= start_char {
            end_char
        } else {
            next_start
        };
    }
    out
}

fn choose_clean_break(
    text: &str,
    char_offsets: &[usize],
    start_char: usize,
    target_end: usize,
) -> usize {
    let min_break = start_char + (target_end - start_char) / 2;
    let window_start_byte = char_offsets[min_break];
    let window_end_byte = char_offsets[target_end];
    let window = &text[window_start_byte..window_end_byte];

    if let Some(rel) = window.rfind("\n\n") {
        return byte_to_char_idx(char_offsets, window_start_byte + rel + 2).max(min_break);
    }
    if let Some(rel) = window.rfind('\n') {
        return byte_to_char_idx(char_offsets, window_start_byte + rel + 1).max(min_break);
    }
    if let Some(rel) = window.rfind(". ") {
        return byte_to_char_idx(char_offsets, window_start_byte + rel + 2).max(min_break);
    }
    if let Some(rel) = window.rfind(' ') {
        return byte_to_char_idx(char_offsets, window_start_byte + rel + 1).max(min_break);
    }
    target_end
}

fn byte_to_char_idx(char_offsets: &[usize], byte_pos: usize) -> usize {
    match char_offsets.binary_search(&byte_pos) {
        Ok(i) => i,
        Err(i) => i,
    }
}

pub(super) fn find_first_heading(slice: &str) -> Option<String> {
    slice.lines().find_map(extract_markdown_heading_line)
}

fn find_last_heading(slice: &str) -> Option<String> {
    slice.lines().rev().find_map(extract_markdown_heading_line)
}

fn extract_markdown_heading_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = trimmed[hashes..].trim();
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    None
}

#[cfg(test)]
#[path = "page_index_tests.rs"]
mod tests;
