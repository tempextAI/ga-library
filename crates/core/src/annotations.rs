//! Provenance-linked reader **Highlights, Annotations, Quotes, and Bookmarks**
//! (`<home>/annotations.json`) bridging human reading (`ga-reader`, `ga-library desktop`)
//! into agent retrieval, budgeted [`crate::AgentContextPack`]s, OKF v0.2, Obsidian Vault
//! callouts, and Genesis OSM Edge KO v6.0 knowledge graphs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::ItemId;
use crate::store::{LibraryStore, now_epoch_secs};

/// Schema version for `<home>/annotations.json`.
pub const ANNOTATIONS_SCHEMA_VERSION: u32 = 1;

/// Maximum characters stored for one highlighted excerpt (`32 KiB`).
pub const MAX_ANNOTATION_QUOTE_CHARS: usize = 32_768;

/// Maximum characters stored for one reader marginalia note (`32 KiB`).
pub const MAX_ANNOTATION_NOTE_CHARS: usize = 32_768;

/// Kind of provenance-linked reader annotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationKind {
    /// Highlighted passage with optional marginalia commentary.
    #[default]
    Highlight,
    /// Standalone reader note anchored to a document or `page://` URI.
    Note,
    /// Exact saved place marker (document, page, or EPUB CFI).
    Bookmark,
    /// Curated citation quote for direct reuse in research outputs.
    Quote,
}

impl AnnotationKind {
    /// Stable lowercase wire identifier.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Highlight => "highlight",
            Self::Note => "note",
            Self::Bookmark => "bookmark",
            Self::Quote => "quote",
        }
    }

    /// Parse a wire name (`highlight`, `note`, `bookmark`, `quote`).
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "highlight" | "hl" => Some(Self::Highlight),
            "note" | "marginalia" => Some(Self::Note),
            "bookmark" | "mark" => Some(Self::Bookmark),
            "quote" | "citation" => Some(Self::Quote),
            _ => None,
        }
    }
}

/// Evening Bookshop highlight ink color palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationColor {
    /// Warm amber highlighter ink (default).
    #[default]
    Amber,
    /// Antique brass accent.
    Brass,
    /// Botanical sage green.
    Sage,
    /// Terracotta clay mark.
    Terracotta,
    /// Slate blue margin ink.
    Slate,
}

impl AnnotationColor {
    /// Stable lowercase wire identifier.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Amber => "amber",
            Self::Brass => "brass",
            Self::Sage => "sage",
            Self::Terracotta => "terracotta",
            Self::Slate => "slate",
        }
    }

    /// Parse a wire color name (`amber`, `brass`, `sage`, `terracotta`, `slate`).
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "amber" | "yellow" | "gold" => Some(Self::Amber),
            "brass" => Some(Self::Brass),
            "sage" | "green" => Some(Self::Sage),
            "terracotta" | "red" | "rust" => Some(Self::Terracotta),
            "slate" | "blue" => Some(Self::Slate),
            _ => None,
        }
    }
}

/// One persisted provenance-linked highlight, marginalia note, quote, or bookmark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationRecord {
    /// Deterministic identifier (`ann:<16-hex>`).
    pub annotation_id: String,
    /// Owning catalog item identifier (`blake3:...`).
    pub item_id: ItemId,
    /// Annotation kind (`highlight`, `note`, `bookmark`, `quote`).
    #[serde(default)]
    pub kind: AnnotationKind,
    /// Visual ink color token (`amber`, `brass`, `sage`, `terracotta`, `slate`).
    #[serde(default)]
    pub color: AnnotationColor,
    /// Optional exact `page://<doc>/p<N>` URI linking directly to the indexed page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_uri: Option<String>,
    /// Optional 1-based physical or indexed page number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<usize>,
    /// Optional EPUB CFI or PDF anchor string for `ga-reader` deep-linking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfi: Option<String>,
    /// Optional Unicode char start offset within the anchored page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_start: Option<usize>,
    /// Optional exclusive Unicode char end offset within the anchored page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_end: Option<usize>,
    /// Lowercase 64-hex BLAKE3 provenance digest of the source file or anchored page.
    pub source_cas_blake3: String,
    /// Exact highlighted or quoted excerpt text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// Human or agent marginalia note / commentary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Normalized lowercase deduplicated tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Creation timestamp (Unix epoch seconds).
    #[serde(default)]
    pub created_at_epoch_secs: u64,
    /// Last modification timestamp (Unix epoch seconds).
    #[serde(default)]
    pub updated_at_epoch_secs: u64,
}

/// Validated input payload for creating one provenance-linked [`AnnotationRecord`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationInput {
    /// Catalog item ID (`blake3:...`) or unambiguous prefix.
    pub item_id: String,
    /// Annotation kind (defaults to `Highlight`).
    #[serde(default)]
    pub kind: AnnotationKind,
    /// Highlight color (defaults to `Amber`).
    #[serde(default)]
    pub color: AnnotationColor,
    /// Optional exact `page://<doc>/p<N>` URI.
    #[serde(default)]
    pub page_uri: Option<String>,
    /// Optional 1-based page number.
    #[serde(default)]
    pub page_number: Option<usize>,
    /// Optional EPUB CFI or reader anchor.
    #[serde(default)]
    pub cfi: Option<String>,
    /// Optional character start offset.
    #[serde(default)]
    pub char_start: Option<usize>,
    /// Optional exclusive character end offset.
    #[serde(default)]
    pub char_end: Option<usize>,
    /// Optional highlighted excerpt.
    #[serde(default)]
    pub quote: Option<String>,
    /// Optional marginalia commentary.
    #[serde(default)]
    pub note: Option<String>,
    /// Optional tags.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Filter criteria for [`LibraryStore::list_annotations`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationFilter {
    /// Optional exact item ID or prefix.
    #[serde(default)]
    pub item_id: Option<String>,
    /// Optional annotation kind filter.
    #[serde(default)]
    pub kind: Option<AnnotationKind>,
    /// Optional tag filter (case-insensitive).
    #[serde(default)]
    pub tag: Option<String>,
    /// Optional case-insensitive substring query over `quote`, `note`, `page_uri`, `cfi`, and `tags`.
    #[serde(default)]
    pub query: Option<String>,
    /// Optional Reading Bag name limiting results to items held in that bag.
    #[serde(default)]
    pub reading_bag: Option<String>,
}

/// Persistent annotation collection stored atomically at `<home>/annotations.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationStore {
    /// File schema version (`1`).
    #[serde(default = "default_annotations_schema_version")]
    pub schema_version: u32,
    /// Persisted annotations keyed by `annotation_id`.
    #[serde(default)]
    pub annotations: BTreeMap<String, AnnotationRecord>,
}

const fn default_annotations_schema_version() -> u32 {
    ANNOTATIONS_SCHEMA_VERSION
}

impl Default for AnnotationStore {
    fn default() -> Self {
        Self {
            schema_version: ANNOTATIONS_SCHEMA_VERSION,
            annotations: BTreeMap::new(),
        }
    }
}

/// Validate a `page://<slug>/p<N>` URI when supplied on an annotation.
pub fn validate_annotation_page_uri(uri: &str) -> Result<String, LibraryError> {
    let trimmed = uri.trim();
    let Some(rest) = trimmed.strip_prefix("page://") else {
        return Err(LibraryError::InvalidInput {
            context: "validate_annotation_page_uri".to_string(),
            reason: format!("page_uri '{trimmed}' must start with 'page://'"),
        });
    };
    let Some((slug, page_part)) = rest.split_once("/p") else {
        return Err(LibraryError::InvalidInput {
            context: "validate_annotation_page_uri".to_string(),
            reason: format!("page_uri '{trimmed}' must match 'page://<doc>/p<N>'"),
        });
    };
    let page_num = page_part.parse::<usize>().ok().filter(|&n| n >= 1);
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || page_num.is_none()
    {
        return Err(LibraryError::InvalidInput {
            context: "validate_annotation_page_uri".to_string(),
            reason: format!(
                "page_uri '{trimmed}' has invalid document slug or 1-based page number"
            ),
        });
    }
    Ok(trimmed.to_string())
}

fn clean_opt_text(
    raw: Option<String>,
    max_chars: usize,
    field: &str,
) -> Result<Option<String>, LibraryError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(LibraryError::InvalidInput {
            context: "AnnotationInput".to_string(),
            reason: format!("{field} exceeds maximum length of {max_chars} characters"),
        });
    }
    Ok(Some(trimmed.to_string()))
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in tags {
        let clean = raw.trim().trim_start_matches('#').to_ascii_lowercase();
        if !clean.is_empty() && seen.insert(clean.clone()) {
            out.push(clean);
        }
    }
    out
}

impl LibraryStore {
    /// Path to persisted annotations (`<home>/annotations.json`).
    #[must_use]
    pub fn annotations_path(&self) -> PathBuf {
        self.root_dir().join("annotations.json")
    }

    /// Load `<home>/annotations.json`, returning an empty store when absent.
    pub fn load_annotations(&self) -> Result<AnnotationStore, LibraryError> {
        let path = self.annotations_path();
        let raw = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(AnnotationStore::default());
            }
            Err(err) => {
                return Err(LibraryError::Storage {
                    context: "load_annotations".to_string(),
                    reason: format!("cannot read {}: {err}", path.display()),
                });
            }
        };
        serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
            context: "load_annotations".to_string(),
            reason: format!("corrupt {}: {err}", path.display()),
        })
    }

    /// Atomically persist `<home>/annotations.json` via write-temp + rename.
    pub fn save_annotations(&self, store: &AnnotationStore) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::save_annotations")?;
        self.save_annotations_unlocked(store)
    }

    pub(crate) fn save_annotations_unlocked(
        &self,
        store: &AnnotationStore,
    ) -> Result<(), LibraryError> {
        crate::store::write_json_atomic(&self.annotations_path(), store)
    }

    /// Create and persist one provenance-linked highlight, note, quote, or bookmark.
    pub fn add_annotation(&self, input: AnnotationInput) -> Result<AnnotationRecord, LibraryError> {
        let needle = input.item_id.trim();
        let page_uri = match input.page_uri.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(validate_annotation_page_uri(raw)?),
            _ => None,
        };
        let inferred_page = page_uri.as_deref().and_then(|u| {
            u.rsplit_once("/p")
                .and_then(|(_, n)| n.parse::<usize>().ok())
        });
        let page_number = input.page_number.or(inferred_page);
        if let Some(0) = page_number {
            return Err(LibraryError::InvalidInput {
                context: "add_annotation".to_string(),
                reason: "page_number must be 1-based (>= 1)".to_string(),
            });
        }
        if let (Some(start), Some(end)) = (input.char_start, input.char_end)
            && start > end
        {
            return Err(LibraryError::InvalidInput {
                context: "add_annotation".to_string(),
                reason: format!("char_start ({start}) must be <= char_end ({end})"),
            });
        }

        let quote = clean_opt_text(input.quote, MAX_ANNOTATION_QUOTE_CHARS, "quote")?;
        let note = clean_opt_text(input.note, MAX_ANNOTATION_NOTE_CHARS, "note")?;
        let cfi = clean_opt_text(input.cfi, 1024, "cfi")?;
        if input.kind != AnnotationKind::Bookmark && quote.is_none() && note.is_none() {
            return Err(LibraryError::InvalidInput {
                context: "add_annotation".to_string(),
                reason: format!(
                    "{} annotation requires a non-empty quote or note",
                    input.kind.wire_name()
                ),
            });
        }

        let _guard = self.lock_write("LibraryStore::add_annotation")?;
        let entries = self.list_entries()?;
        let entry = entries
            .iter()
            .find(|e| {
                e.book_id.as_str() == needle
                    || (!needle.is_empty() && e.book_id.as_str().starts_with(needle))
            })
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "add_annotation".to_string(),
                reason: format!("catalog item '{needle}' not found"),
            })?;

        let tags = normalize_tags(&input.tags);
        let now = now_epoch_secs();
        let source_cas_blake3 = entry.provenance.source_blake3.clone();
        let fingerprint = format!(
            "{}|{}|{}|{}|{}|{}|{now}",
            entry.book_id.as_str(),
            input.kind.wire_name(),
            page_uri.as_deref().unwrap_or(""),
            cfi.as_deref().unwrap_or(""),
            quote.as_deref().unwrap_or(""),
            note.as_deref().unwrap_or(""),
        );
        let digest = blake3::hash(fingerprint.as_bytes()).to_hex().to_string();
        let mut store = self.load_annotations()?;
        let mut annotation_id = format!("ann:{}", &digest[..16]);
        const MAX_ID_PROBES: usize = 1_024;
        for collision_idx in 1usize..=MAX_ID_PROBES {
            if !store.annotations.contains_key(&annotation_id) {
                break;
            }
            let salted = blake3::hash(format!("{fingerprint}|{collision_idx}").as_bytes())
                .to_hex()
                .to_string();
            annotation_id = format!("ann:{}", &salted[..16]);
        }

        let record = AnnotationRecord {
            annotation_id: annotation_id.clone(),
            item_id: entry.book_id.clone(),
            kind: input.kind,
            color: input.color,
            page_uri,
            page_number,
            cfi,
            char_start: input.char_start,
            char_end: input.char_end,
            source_cas_blake3,
            quote,
            note,
            tags,
            created_at_epoch_secs: now,
            updated_at_epoch_secs: now,
        };
        store.annotations.insert(annotation_id, record.clone());
        self.save_annotations_unlocked(&store)?;
        Ok(record)
    }

    /// List persisted annotations matching `filter`, ordered newest first then by `annotation_id`.
    pub fn list_annotations(
        &self,
        filter: &AnnotationFilter,
    ) -> Result<Vec<AnnotationRecord>, LibraryError> {
        let store = self.load_annotations()?;
        let bag_set: Option<BTreeSet<String>> = match filter.reading_bag.as_deref() {
            Some(bag_name) if !bag_name.trim().is_empty() => {
                let bag = self.load_reading_bag(Some(bag_name))?;
                Some(bag.item_ids.into_iter().collect())
            }
            _ => None,
        };
        let item_needle = filter
            .item_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let tag_needle = filter
            .tag
            .as_deref()
            .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let query_needle = filter
            .query
            .as_deref()
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut results: Vec<AnnotationRecord> = store
            .annotations
            .into_values()
            .filter(|rec| {
                if let Some(allowed) = &bag_set
                    && !allowed.contains(rec.item_id.as_str())
                {
                    return false;
                }
                if let Some(id_q) = item_needle
                    && rec.item_id.as_str() != id_q
                    && !rec.item_id.as_str().starts_with(id_q)
                {
                    return false;
                }
                if let Some(kind) = filter.kind
                    && rec.kind != kind
                {
                    return false;
                }
                if let Some(tag_q) = &tag_needle
                    && !rec.tags.iter().any(|t| t == tag_q)
                {
                    return false;
                }
                if let Some(q) = &query_needle {
                    let hay = format!(
                        "{} {} {} {} {}",
                        rec.quote.as_deref().unwrap_or(""),
                        rec.note.as_deref().unwrap_or(""),
                        rec.page_uri.as_deref().unwrap_or(""),
                        rec.cfi.as_deref().unwrap_or(""),
                        rec.tags.join(" ")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(q) {
                        return false;
                    }
                }
                true
            })
            .collect();
        results.sort_by(|a, b| {
            b.created_at_epoch_secs
                .cmp(&a.created_at_epoch_secs)
                .then_with(|| a.annotation_id.cmp(&b.annotation_id))
        });
        Ok(results)
    }

    /// Return all annotations belonging to any catalog ID in `item_ids`.
    pub fn annotations_for_items(
        &self,
        item_ids: &[String],
    ) -> Result<Vec<AnnotationRecord>, LibraryError> {
        let allowed: BTreeSet<&str> = item_ids.iter().map(String::as_str).collect();
        let all = self.list_annotations(&AnnotationFilter::default())?;
        Ok(all
            .into_iter()
            .filter(|a| allowed.contains(a.item_id.as_str()))
            .collect())
    }

    /// Delete one persisted annotation by exact `annotation_id`. Returns `true` if removed.
    pub fn delete_annotation(&self, annotation_id: &str) -> Result<bool, LibraryError> {
        let key = annotation_id.trim();
        if key.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "delete_annotation".to_string(),
                reason: "annotation_id must not be empty".to_string(),
            });
        }
        let _guard = self.lock_write("LibraryStore::delete_annotation")?;
        let mut store = self.load_annotations()?;
        let removed = store.annotations.remove(key).is_some();
        if removed {
            self.save_annotations_unlocked(&store)?;
        }
        Ok(removed)
    }
}

/// Group annotations by owning `ItemId` wire string for exporter lookups.
#[must_use]
pub fn group_annotations_by_item(
    annotations: &[AnnotationRecord],
) -> BTreeMap<String, Vec<AnnotationRecord>> {
    let mut grouped: BTreeMap<String, Vec<AnnotationRecord>> = BTreeMap::new();
    for ann in annotations {
        grouped
            .entry(ann.item_id.as_str().to_string())
            .or_default()
            .push(ann.clone());
    }
    grouped
}

/// Render a provenance-verified Markdown section of reader highlights and notes
/// suitable for Google OKF v0.2 concept bodies and [`crate::AgentContextPack`].
#[must_use]
pub fn render_annotations_markdown_section(annotations: &[AnnotationRecord]) -> String {
    if annotations.is_empty() {
        return String::new();
    }
    let mut lines = vec!["## Reader Highlights & Notes".to_string(), String::new()];
    for ann in annotations {
        let loc = format_annotation_locator(ann);
        lines.push(format!(
            "- **{}** (`{}`{}) | `blake3:{}`",
            ann.kind.wire_name(),
            ann.annotation_id,
            loc,
            ann.source_cas_blake3
        ));
        if let Some(q) = ann.quote.as_deref() {
            lines.push(format!("  > {q}"));
        }
        if let Some(n) = ann.note.as_deref() {
            lines.push(format!("  - Note: {n}"));
        }
        if !ann.tags.is_empty() {
            let tag_list = ann
                .tags
                .iter()
                .map(|t| format!("`#{t}`"))
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("  - Tags: {tag_list}"));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Render native Obsidian callout blocks (`> [!quote]` / `> [!note]`) for exported vault notes.
#[must_use]
pub fn render_annotations_obsidian_callouts(annotations: &[AnnotationRecord]) -> String {
    if annotations.is_empty() {
        return String::new();
    }
    let mut lines = vec!["## Reader Highlights & Notes".to_string(), String::new()];
    for ann in annotations {
        let callout = match ann.kind {
            AnnotationKind::Highlight | AnnotationKind::Quote => "quote",
            AnnotationKind::Note => "note",
            AnnotationKind::Bookmark => "tip",
        };
        let loc = format_annotation_locator(ann);
        lines.push(format!(
            "> [!{callout}] {} ({}{})",
            ann.kind.wire_name(),
            ann.annotation_id,
            loc
        ));
        if let Some(q) = ann.quote.as_deref() {
            for qline in q.lines() {
                lines.push(format!("> {qline}"));
            }
        }
        if let Some(n) = ann.note.as_deref() {
            lines.push(format!("> — *Note:* {n}"));
        }
        if !ann.tags.is_empty() {
            let hashtags = ann
                .tags
                .iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("> {hashtags}"));
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

fn format_annotation_locator(ann: &AnnotationRecord) -> String {
    let mut parts = Vec::new();
    if let Some(uri) = ann.page_uri.as_deref() {
        parts.push(uri.to_string());
    } else if let Some(p) = ann.page_number {
        parts.push(format!("p.{p}"));
    }
    if let Some(cfi) = ann.cfi.as_deref() {
        parts.push(format!("cfi:{cfi}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" @ {}", parts.join(" | "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_persist_filter_render_and_enforce_negative_witnesses()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let store = LibraryStore::open(tmp.path().join("lib"))?;
        let doc = tmp.path().join("essay.md");
        fs::write(&doc, "# Memory\n\nProvenance anchors every citation.\n")?;
        let entry = store.register_file(&doc, Some("Provenance Essay"), Some("Tempext"))?;

        assert_eq!(
            AnnotationKind::parse_name("highlight"),
            Some(AnnotationKind::Highlight)
        );
        assert_eq!(AnnotationKind::parse_name("unknown"), None);
        assert_eq!(
            AnnotationColor::parse_name("sage"),
            Some(AnnotationColor::Sage)
        );
        assert_eq!(AnnotationColor::parse_name("neon"), None);

        let slug = crate::retrieval::short_doc_slug(&entry.book_id);
        let page_uri = format!("page://{slug}/p1");
        let rec = store.add_annotation(AnnotationInput {
            item_id: entry.book_id.as_str().to_string(),
            kind: AnnotationKind::Highlight,
            color: AnnotationColor::Amber,
            page_uri: Some(page_uri.clone()),
            page_number: None,
            cfi: Some("epubcfi(/6/2!/4/2/1:0)".to_string()),
            char_start: Some(0),
            char_end: Some(34),
            quote: Some("Provenance anchors every citation.".to_string()),
            note: Some("Core thesis for research brief.".to_string()),
            tags: vec!["#Provenance".to_string(), "research".to_string()],
        })?;
        assert!(rec.annotation_id.starts_with("ann:"));
        assert_eq!(rec.page_number, Some(1));
        assert_eq!(rec.source_cas_blake3, entry.provenance.source_blake3);
        assert_eq!(
            rec.tags,
            vec!["provenance".to_string(), "research".to_string()]
        );

        let bm = store.add_annotation(AnnotationInput {
            item_id: entry.book_id.as_str().to_string(),
            kind: AnnotationKind::Bookmark,
            page_number: Some(2),
            ..AnnotationInput::default()
        })?;
        assert_eq!(bm.kind, AnnotationKind::Bookmark);

        let filtered = store.list_annotations(&AnnotationFilter {
            tag: Some("provenance".to_string()),
            query: Some("thesis".to_string()),
            ..AnnotationFilter::default()
        })?;
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].annotation_id, rec.annotation_id);
        assert!(store.annotations_path().ends_with("annotations.json"));
        let grouped = group_annotations_by_item(&filtered);
        assert_eq!(grouped.get(entry.book_id.as_str()).map(Vec::len), Some(1));

        let md = render_annotations_markdown_section(&filtered);
        assert!(md.contains("Reader Highlights & Notes"));
        assert!(md.contains(&page_uri));
        let obs = render_annotations_obsidian_callouts(&filtered);
        assert!(obs.contains("> [!quote]"));
        assert!(obs.contains("#provenance"));

        assert!(store.delete_annotation(&bm.annotation_id)?);
        assert!(!store.delete_annotation(&bm.annotation_id)?);

        // Direct typed negative-path witnesses.
        assert!(matches!(
            validate_annotation_page_uri("http://bad"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            validate_annotation_page_uri("page://abc/p0"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.add_annotation(AnnotationInput {
                item_id: "missing-id".to_string(),
                quote: Some("text".to_string()),
                ..AnnotationInput::default()
            }),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.add_annotation(AnnotationInput {
                item_id: entry.book_id.as_str().to_string(),
                kind: AnnotationKind::Note,
                ..AnnotationInput::default()
            }),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.add_annotation(AnnotationInput {
                item_id: entry.book_id.as_str().to_string(),
                quote: Some("x".to_string()),
                char_start: Some(10),
                char_end: Some(5),
                ..AnnotationInput::default()
            }),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.delete_annotation("   "),
            Err(LibraryError::InvalidInput { .. })
        ));
        let overlong = "a".repeat(MAX_ANNOTATION_QUOTE_CHARS + 1);
        assert!(matches!(
            clean_opt_text(Some(overlong), MAX_ANNOTATION_QUOTE_CHARS, "quote"),
            Err(LibraryError::InvalidInput { .. })
        ));

        let corrupt_root = tmp.path().join("corrupt-ann");
        let corrupt_store = LibraryStore::open(&corrupt_root)?;
        fs::write(corrupt_root.join("annotations.json"), "{bad")?;
        assert!(matches!(
            corrupt_store.load_annotations(),
            Err(LibraryError::Format { .. })
        ));
        assert!(matches!(
            corrupt_store.list_annotations(&AnnotationFilter::default()),
            Err(LibraryError::Format { .. })
        ));
        assert!(matches!(
            corrupt_store.annotations_for_items(&[entry.book_id.as_str().to_string()]),
            Err(LibraryError::Format { .. })
        ));

        let blocked_dir = tmp.path().join("blocked-ann");
        let blocked_store = LibraryStore::open(&blocked_dir)?;
        fs::create_dir_all(blocked_dir.join("annotations.json.tmp"))?;
        assert!(matches!(
            blocked_store.save_annotations(&AnnotationStore::default()),
            Err(LibraryError::Storage { .. })
        ));
        assert!(matches!(
            blocked_store.save_annotations_unlocked(&AnnotationStore::default()),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
