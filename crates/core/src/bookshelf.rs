//! Elegant, flexible Bookshelf query, filtering, tagging, collection, sorting,
//! and Grid/Table view-mode engine over [`crate::LibraryEntry`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::item::MediaFormat;
use crate::lc_catalog::{lc_class_to_salon_department, resolve_entry_call_number};
use crate::lc_taxonomy::CANONICAL_LOC_SECTIONS;
use crate::store::LibraryEntry;

/// High-level media type category for filtering the Bookshelf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookshelfCategory {
    /// Show every item in the local library.
    #[default]
    All,
    /// Reflowable e-books and fiction (`EPUB`, `MOBI`, `AZW3`, `KFX`, `FB2`, `TXT`).
    Books,
    /// Documents, specs, papers, and web articles (`PDF`, `DOCX`, `ODT`, `Markdown`, `HTML`).
    Documents,
    /// Digital visual narratives and comics (`CBZ`, `DiViNa`).
    Comics,
    /// W3C/Readium Audiobooks, DAISY Digital Talking Books, and EPUB Media Overlays.
    Audiobooks,
}

impl BookshelfCategory {
    /// Ordered categories for top filter tabs.
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Books,
        Self::Documents,
        Self::Comics,
        Self::Audiobooks,
    ];

    /// Parse a category identifier from API or CLI arguments.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "books" | "book" | "ebooks" => Some(Self::Books),
            "documents" | "docs" | "doc" => Some(Self::Documents),
            "comics" | "comic" | "divina" | "manga" => Some(Self::Comics),
            "audiobooks" | "audio" | "daisy" | "talking_books" | "overlays" => {
                Some(Self::Audiobooks)
            }
            _ => None,
        }
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Books => "books",
            Self::Documents => "documents",
            Self::Comics => "comics",
            Self::Audiobooks => "audiobooks",
        }
    }

    /// Concise display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Books => "Books",
            Self::Documents => "Docs",
            Self::Comics => "Comics",
            Self::Audiobooks => "Audio/DAISY",
        }
    }

    /// Return `true` when `entry` belongs to this category.
    #[must_use]
    pub const fn matches(self, entry: &LibraryEntry) -> bool {
        match self {
            Self::All => true,
            Self::Books => matches!(
                entry.source_format,
                MediaFormat::Epub
                    | MediaFormat::Mobi
                    | MediaFormat::Azw3
                    | MediaFormat::Kfx
                    | MediaFormat::Fb2
                    | MediaFormat::PlainText
            ),
            Self::Documents => matches!(
                entry.source_format,
                MediaFormat::Pdf
                    | MediaFormat::Docx
                    | MediaFormat::Odt
                    | MediaFormat::Markdown
                    | MediaFormat::Okf
                    | MediaFormat::ObsidianNote
                    | MediaFormat::ObsidianCanvas
                    | MediaFormat::Html
            ),
            Self::Comics => matches!(entry.source_format, MediaFormat::Cbz | MediaFormat::DiViNa),
            Self::Audiobooks => {
                matches!(
                    entry.source_format,
                    MediaFormat::Audiobook | MediaFormat::Daisy
                ) || entry.has_media_overlay
            }
        }
    }
}

/// Reading-progress or curation status filter on the Bookshelf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookshelfStatus {
    /// Include items regardless of progress.
    #[default]
    All,
    /// Active in-progress books (`> 0%` and `< 98%`).
    Reading,
    /// Unopened or at `0%`.
    Unread,
    /// Completed (`>= 98%`).
    Finished,
    /// Starred favorites.
    Favorites,
    /// Books with one or more bookmarks or highlights/notes.
    Annotated,
}

impl BookshelfStatus {
    /// Ordered status filter tabs.
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Reading,
        Self::Unread,
        Self::Finished,
        Self::Favorites,
        Self::Annotated,
    ];

    /// Parse a status filter token.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "reading" | "active" => Some(Self::Reading),
            "unread" | "new" => Some(Self::Unread),
            "finished" | "done" | "completed" => Some(Self::Finished),
            "favorites" | "fav" | "starred" => Some(Self::Favorites),
            "annotated" | "notes" => Some(Self::Annotated),
            _ => None,
        }
    }

    /// Wire name for programmatic control.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Reading => "reading",
            Self::Unread => "unread",
            Self::Finished => "finished",
            Self::Favorites => "favorites",
            Self::Annotated => "annotated",
        }
    }

    /// Concise display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Any",
            Self::Reading => "Reading",
            Self::Unread => "Unread",
            Self::Finished => "Done",
            Self::Favorites => "Fav",
            Self::Annotated => "Notes",
        }
    }

    /// True when `entry` satisfies this status filter.
    #[must_use]
    pub fn matches(self, entry: &LibraryEntry) -> bool {
        match self {
            Self::All => true,
            Self::Reading => entry.progress_pct > 0.5 && entry.progress_pct < 98.0,
            Self::Unread => entry.progress_pct <= 0.5,
            Self::Finished => entry.progress_pct >= 98.0,
            Self::Favorites => entry.favorite,
            Self::Annotated => entry.bookmark_count > 0 || entry.highlight_count > 0,
        }
    }
}

/// Sort order for the Bookshelf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookshelfSort {
    /// Most recently opened first (default).
    #[default]
    Recent,
    /// Alphabetical by title.
    Title,
    /// Alphabetical by primary author.
    Author,
    /// Highest reading completion percentage first.
    Progress,
    /// Grouped by source format label.
    Format,
    /// Longest word count first.
    Length,
    /// Library of Congress call-number shelf order (`QA76.73 .R87 2026`).
    CallNumber,
}

impl BookshelfSort {
    /// Ordered sort options.
    pub const ALL: [Self; 7] = [
        Self::Recent,
        Self::Title,
        Self::Author,
        Self::Progress,
        Self::Format,
        Self::Length,
        Self::CallNumber,
    ];

    /// Parse a sort mode name.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "recent" | "opened" => Some(Self::Recent),
            "title" => Some(Self::Title),
            "author" => Some(Self::Author),
            "progress" => Some(Self::Progress),
            "format" | "type" => Some(Self::Format),
            "length" | "words" => Some(Self::Length),
            "call_number" | "call-number" | "call" | "lc" | "shelf" => Some(Self::CallNumber),
            _ => None,
        }
    }

    /// Wire identifier.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Title => "title",
            Self::Author => "author",
            Self::Progress => "progress",
            Self::Format => "format",
            Self::Length => "length",
            Self::CallNumber => "call_number",
        }
    }

    /// Short display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Title => "Title",
            Self::Author => "Author",
            Self::Progress => "Progress",
            Self::Format => "Type",
            Self::Length => "Length",
            Self::CallNumber => "LC Call#",
        }
    }
}

/// Visual layout mode for the Bookshelf (`Grid` cards, vertical `SpineStacks`, dense `Table` rows, or optional LC `CardCatalog`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookshelfViewMode {
    /// Editorial cover/metadata cards in a responsive grid (default).
    #[default]
    Grid,
    /// Standing clothbound book and periodical spines on oak bookcase shelves.
    SpineStacks,
    /// Dense metadata table (Title, Author, Format, Tags, Progress).
    Table,
    /// Optional Library of Congress 3×5 Card Catalog notation view.
    CardCatalog,
}

impl BookshelfViewMode {
    /// Parse a view mode name.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "grid" | "cards" | "shelves" => Some(Self::Grid),
            "spines" | "spine_stacks" | "spine-stacks" | "stacks" | "bookcase" => {
                Some(Self::SpineStacks)
            }
            "table" | "list" | "ledger" => Some(Self::Table),
            "card_catalog" | "card-catalog" | "lc-cards" | "lc_cards" | "catalog" | "lc" => {
                Some(Self::CardCatalog)
            }
            _ => None,
        }
    }

    /// Wire identifier.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::SpineStacks => "spine_stacks",
            Self::Table => "table",
            Self::CardCatalog => "card_catalog",
        }
    }
}

/// Active interactive and agent-controllable Bookshelf filter state.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BookshelfFilter {
    /// Media category filter (`All`, `Books`, `Documents`, `Comics`, `Audiobooks`).
    #[serde(default)]
    pub category: BookshelfCategory,
    /// Reading status filter (`All`, `Reading`, `Unread`, `Finished`, `Favorites`, `Annotated`).
    #[serde(default)]
    pub status: BookshelfStatus,
    /// Optional active tag filter (`#tag`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Optional active collection/shelf filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// Optional Library of Congress department filter (`"A"`, `"H"`, `"Q"`, `"T"`, `"Z"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Optional free-text search query matching title, author, tag, collection, narrator, or format.
    #[serde(default)]
    pub query: String,
    /// Active sort order.
    #[serde(default)]
    pub sort: BookshelfSort,
    /// Active view layout (`Grid` vs `Table`).
    #[serde(default)]
    pub view_mode: BookshelfViewMode,
    /// Zero-based shelf pagination page index for browsing large libraries.
    #[serde(default)]
    pub shelf_page: usize,
}

/// Deterministic filtered & sorted Bookshelf view model with facet counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookshelfSnapshot {
    /// Matching books after applying category, status, tag, collection, search, and sort.
    pub entries: Vec<LibraryEntry>,
    /// All distinct non-internal tags across the full library (for filter pills).
    pub available_tags: Vec<String>,
    /// All distinct collections across the full library.
    pub available_collections: Vec<String>,
    /// Per-category item counts across the full library (`"all"`, `"books"`, `"documents"`, `"comics"`, `"audiobooks"`).
    pub category_counts: BTreeMap<String, usize>,
    /// Per-LC-section item counts across the full library (`"A"`, `"H"`, `"Q"`, `"T"`, `"Z"`).
    pub lc_counts: BTreeMap<String, usize>,
    /// Total cataloged books before filtering.
    pub total_books: usize,
}

/// Filter, facet-count, and sort `entries` deterministically according to `filter`.
#[must_use]
pub fn filter_bookshelf(entries: &[LibraryEntry], filter: &BookshelfFilter) -> BookshelfSnapshot {
    let mut category_counts = BTreeMap::new();
    for cat in BookshelfCategory::ALL {
        let count = entries.iter().filter(|e| cat.matches(e)).count();
        category_counts.insert(cat.wire_name().to_string(), count);
    }
    let mut lc_counts = BTreeMap::new();
    for sec in CANONICAL_LOC_SECTIONS {
        let count = entries
            .iter()
            .filter(|e| {
                e.lc_section.as_deref().is_some_and(|code| {
                    code.eq_ignore_ascii_case(sec.code)
                        || lc_class_to_salon_department(code).eq_ignore_ascii_case(sec.code)
                })
            })
            .count();
        lc_counts.insert(sec.code.to_string(), count);
    }

    let mut tag_set = BTreeSet::new();
    let mut col_set = BTreeSet::new();
    for entry in entries {
        for t in &entry.tags {
            if !is_internal_meta_tag(t) {
                tag_set.insert(t.clone());
            }
        }
        for c in &entry.collections {
            if !c.trim().is_empty() {
                col_set.insert(c.clone());
            }
        }
    }

    let needle = filter.query.trim().to_ascii_lowercase();
    let mut filtered: Vec<LibraryEntry> = entries
        .iter()
        .filter(|e| filter.category.matches(e))
        .filter(|e| filter.status.matches(e))
        .filter(|e| {
            filter
                .tag
                .as_deref()
                .is_none_or(|t| e.tags.iter().any(|et| et.eq_ignore_ascii_case(t)))
        })
        .filter(|e| {
            filter
                .collection
                .as_deref()
                .is_none_or(|c| e.collections.iter().any(|ec| ec.eq_ignore_ascii_case(c)))
        })
        .filter(|e| {
            filter.lc_section.as_deref().is_none_or(|sec| {
                e.lc_section.as_deref().is_some_and(|code| {
                    code.eq_ignore_ascii_case(sec)
                        || lc_class_to_salon_department(code).eq_ignore_ascii_case(sec)
                })
            })
        })
        .filter(|e| matches_free_text(e, &needle))
        .cloned()
        .collect();

    filtered.sort_by(|a, b| match filter.sort {
        BookshelfSort::Recent => b
            .last_opened_epoch_secs
            .cmp(&a.last_opened_epoch_secs)
            .then_with(|| a.title.cmp(&b.title)),
        BookshelfSort::Title => a
            .title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase()),
        BookshelfSort::Author => {
            let aa = a
                .authors
                .first()
                .map_or("", String::as_str)
                .to_ascii_lowercase();
            let ba = b
                .authors
                .first()
                .map_or("", String::as_str)
                .to_ascii_lowercase();
            aa.cmp(&ba).then_with(|| a.title.cmp(&b.title))
        }
        BookshelfSort::Progress => b
            .progress_pct
            .total_cmp(&a.progress_pct)
            .then_with(|| a.title.cmp(&b.title)),
        BookshelfSort::Format => a
            .source_format
            .label()
            .cmp(b.source_format.label())
            .then_with(|| a.title.cmp(&b.title)),
        BookshelfSort::Length => b
            .word_count
            .cmp(&a.word_count)
            .then_with(|| a.title.cmp(&b.title)),
        BookshelfSort::CallNumber => resolve_entry_call_number(a)
            .cmp(&resolve_entry_call_number(b))
            .then_with(|| a.title.cmp(&b.title)),
    });

    BookshelfSnapshot {
        entries: filtered,
        available_tags: tag_set.into_iter().collect(),
        available_collections: col_set.into_iter().collect(),
        category_counts,
        lc_counts,
        total_books: entries.len(),
    }
}

fn matches_free_text(entry: &LibraryEntry, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    entry.title.to_ascii_lowercase().contains(needle)
        || entry
            .authors
            .iter()
            .any(|a| a.to_ascii_lowercase().contains(needle))
        || entry
            .tags
            .iter()
            .any(|t| t.to_ascii_lowercase().contains(needle))
        || entry
            .collections
            .iter()
            .any(|c| c.to_ascii_lowercase().contains(needle))
        || entry
            .narrator
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains(needle))
        || entry
            .lc_section
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(needle))
        || entry
            .call_number
            .as_deref()
            .is_some_and(|c| c.to_ascii_lowercase().contains(needle))
        || entry
            .source_origin
            .as_deref()
            .is_some_and(|o| o.to_ascii_lowercase().contains(needle))
        || entry
            .source_format
            .label()
            .to_ascii_lowercase()
            .contains(needle)
        || entry
            .publishing
            .ids
            .isbn_13
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .ids
            .isbn_10
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .ids
            .asin
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .ids
            .doi
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .ids
            .lccn
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .publisher
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .series
            .as_ref()
            .is_some_and(|s| s.name.to_ascii_lowercase().contains(needle))
        || entry
            .publishing
            .subjects
            .iter()
            .any(|s| s.heading.to_ascii_lowercase().contains(needle))
}

fn is_internal_meta_tag(tag: &str) -> bool {
    tag.starts_with("a11y:")
        || tag.starts_with("media-overlay:")
        || tag.starts_with("media:")
        || tag.starts_with("epub:")
        || tag.starts_with("page-progression:")
        || tag.starts_with("writing-mode:")
        || tag.starts_with("divina:")
        || tag.starts_with("rendition:")
        || tag.starts_with("landmark:")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::item::ItemId;

    use super::*;

    fn mk_entry(
        id: &str,
        title: &str,
        fmt: MediaFormat,
        pct: f32,
        (fav, overlay): (bool, bool),
        tags: &[&str],
        cols: &[&str],
    ) -> LibraryEntry {
        LibraryEntry {
            book_id: ItemId::from_bytes(id.as_bytes()),
            title: title.to_string(),
            authors: vec!["Tempext Press".to_string()],
            source_path: PathBuf::from(format!("{id}.book")),
            source_format: fmt,
            genre: "document".to_string(),
            word_count: 10_000,
            file_bytes: 4096,
            current_page: 1,
            total_pages: 10,
            progress_pct: pct,
            skin_id: "folio-press".to_string(),
            last_opened_epoch_secs: 100,
            bookmark_count: usize::from(fav),
            highlight_count: 0,
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            collections: cols.iter().map(|s| (*s).to_string()).collect(),
            favorite: fav,
            has_media_overlay: overlay,
            narrator: if overlay {
                Some("Daniel".to_string())
            } else {
                None
            },
            lc_section: None,
            call_number: None,
            source_origin: Some("local".to_string()),
            publishing: Default::default(),
            provenance: Default::default(),
            extensions: BTreeMap::new(),
        }
    }

    #[test]
    fn bookshelf_filters_by_category_status_tag_collection_search_and_sort() {
        let mut b4 = mk_entry(
            "b4",
            "Architecture Spec",
            MediaFormat::Markdown,
            20.0,
            (false, false),
            &["rust"],
            &["Work"],
        );
        b4.lc_section = Some("T".to_string());
        b4.call_number = Some("T10.4".to_string());
        b4.source_origin = Some("lc-archive".to_string());
        let shelf = vec![
            mk_entry(
                "b1",
                "Zeta Novel",
                MediaFormat::Epub,
                45.0,
                (true, true),
                &["fiction", "a11y:hazard:none"],
                &["Favorites"],
            ),
            mk_entry(
                "b2",
                "Alpha Comic",
                MediaFormat::DiViNa,
                0.0,
                (false, false),
                &["manga"],
                &["Comics"],
            ),
            mk_entry(
                "b3",
                "Audio Odyssey",
                MediaFormat::Audiobook,
                100.0,
                (false, true),
                &["classics"],
                &["Listen"],
            ),
            b4,
        ];

        let all = filter_bookshelf(&shelf, &BookshelfFilter::default());
        assert!(!BookshelfCategory::All.label().is_empty());
        assert!(!BookshelfStatus::All.label().is_empty());
        assert!(!BookshelfSort::Recent.label().is_empty());
        assert_eq!(all.total_books, 4);
        assert_eq!(all.category_counts["audiobooks"], 2); // Audiobook + EPUB with media overlay!
        assert_eq!(all.category_counts["comics"], 1);
        assert_eq!(all.lc_counts["T"], 1);
        assert_eq!(all.lc_counts["Q"], 0);
        assert!(!all.available_tags.iter().any(|t| t.starts_with("a11y:")));

        let lc_t = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                lc_section: Some("T".to_string()),
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(lc_t.entries.len(), 1);
        assert_eq!(lc_t.entries[0].title, "Architecture Spec");

        let by_call = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                query: "T10.4".to_string(),
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(by_call.entries.len(), 1);
        assert_eq!(by_call.entries[0].title, "Architecture Spec");

        let comics = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                category: BookshelfCategory::Comics,
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(comics.entries.len(), 1);
        assert_eq!(comics.entries[0].title, "Alpha Comic");

        let by_tag = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                tag: Some("rust".to_string()),
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(by_tag.entries.len(), 1);
        assert_eq!(by_tag.entries[0].title, "Architecture Spec");

        let favs = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                status: BookshelfStatus::Favorites,
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(favs.entries.len(), 1);
        assert_eq!(favs.entries[0].title, "Zeta Novel");

        let sorted = filter_bookshelf(
            &shelf,
            &BookshelfFilter {
                sort: BookshelfSort::Title,
                ..BookshelfFilter::default()
            },
        );
        assert_eq!(sorted.entries[0].title, "Alpha Comic");

        assert_eq!(
            BookshelfCategory::parse_name("daisy"),
            Some(BookshelfCategory::Audiobooks)
        );
        assert_eq!(BookshelfCategory::parse_name("nope"), None);
        assert_eq!(
            BookshelfStatus::parse_name("fav"),
            Some(BookshelfStatus::Favorites)
        );
        assert_eq!(BookshelfStatus::parse_name("nope"), None);
        assert_eq!(
            BookshelfSort::parse_name("type"),
            Some(BookshelfSort::Format)
        );
        assert_eq!(BookshelfSort::parse_name("nope"), None);
        assert_eq!(
            BookshelfViewMode::parse_name("list"),
            Some(BookshelfViewMode::Table)
        );
        assert_eq!(
            BookshelfViewMode::parse_name("spines"),
            Some(BookshelfViewMode::SpineStacks)
        );
        assert_eq!(
            BookshelfViewMode::parse_name("spine-stacks"),
            Some(BookshelfViewMode::SpineStacks)
        );
        assert_eq!(BookshelfViewMode::parse_name("nope"), None);
        assert_eq!(BookshelfCategory::Audiobooks.wire_name(), "audiobooks");
        assert_eq!(BookshelfStatus::Favorites.wire_name(), "favorites");
        assert_eq!(BookshelfSort::Format.wire_name(), "format");
        assert_eq!(BookshelfViewMode::Table.wire_name(), "table");
        assert_eq!(BookshelfViewMode::SpineStacks.wire_name(), "spine_stacks");
    }
}
