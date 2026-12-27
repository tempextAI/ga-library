//! Persistent catalog entry, reading insights, saved item state, and sync source types.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::item::{ItemId, LibraryItemInput, MediaFormat};
use crate::metadata::{ProvenanceRecord, PublishingMetadata};

use super::now_epoch_secs;

/// Strictly local, zero-telemetry daily activity and streak summary (`insights.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingInsights {
    /// Total pages or units stepped across local sessions.
    pub total_pages_turned: u64,
    /// Total estimated words consumed across local sessions.
    pub total_words_read: u64,
    /// Total items reached >= 95% completion.
    pub books_completed: u64,
    /// Consecutive calendar days with activity (UTC day numbers).
    pub current_streak_days: u32,
    /// Longest consecutive day streak recorded locally.
    pub longest_streak_days: u32,
    /// Last active UTC day number (`epoch_secs / 86_400`).
    pub last_active_day: u64,
    /// Per-UTC-day activity counts (`day_number -> units`, bounded to latest 365 days).
    #[serde(default)]
    pub daily_pages: BTreeMap<u64, u32>,
}

impl ReadingInsights {
    /// Record one local reading/activity progress tick.
    pub fn record_activity(
        &mut self,
        now_secs: u64,
        pages_delta: u32,
        words_delta: u64,
        finished_item: bool,
    ) {
        let day = now_secs / 86_400;
        self.total_pages_turned = self
            .total_pages_turned
            .saturating_add(u64::from(pages_delta));
        self.total_words_read = self.total_words_read.saturating_add(words_delta);
        if finished_item {
            self.books_completed = self.books_completed.saturating_add(1);
        }
        if self.last_active_day == 0 {
            self.current_streak_days = 1;
        } else if day == self.last_active_day.saturating_add(1) {
            self.current_streak_days = self.current_streak_days.saturating_add(1);
        } else if day > self.last_active_day.saturating_add(1) {
            self.current_streak_days = 1;
        }
        if self.current_streak_days > self.longest_streak_days {
            self.longest_streak_days = self.current_streak_days;
        }
        self.last_active_day = day;
        let entry = self.daily_pages.entry(day).or_insert(0);
        *entry = entry.saturating_add(pages_delta.max(1));
        const MAX_PRUNE_STEPS: usize = 512;
        for _ in 0..MAX_PRUNE_STEPS {
            if self.daily_pages.len() <= 365 {
                break;
            }
            if let Some(oldest) = self.daily_pages.keys().next().copied() {
                self.daily_pages.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

/// Catalog metadata record persisted for one item in `library.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryEntry {
    /// Content-addressed BLAKE3 item ID (serialized as `book_id` for `ga-reader` compatibility).
    #[serde(alias = "item_id")]
    pub book_id: ItemId,
    /// Display title.
    pub title: String,
    /// Authors or creators.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Source file path on local storage.
    pub source_path: PathBuf,
    /// Detected media format.
    pub source_format: MediaFormat,
    /// Optional host-application genre label (for example `"technical_manual"`, `"essay"`, `"note"`).
    #[serde(default = "default_genre")]
    pub genre: String,
    /// Total word count.
    #[serde(default)]
    pub word_count: usize,
    /// File size on disk in bytes.
    #[serde(default)]
    pub file_bytes: u64,
    /// Last saved zero-based page or position index.
    #[serde(default)]
    pub current_page: usize,
    /// Total pages or sections at last save.
    #[serde(default = "default_total_pages")]
    pub total_pages: usize,
    /// Completion percentage (`0.0..=100.0`).
    #[serde(default)]
    pub progress_pct: f32,
    /// Preferred skin or theme ID chosen by the host application.
    #[serde(default = "default_skin")]
    pub skin_id: String,
    /// Last opened Unix epoch seconds.
    #[serde(default)]
    pub last_opened_epoch_secs: u64,
    /// Bookmark count.
    #[serde(default)]
    pub bookmark_count: usize,
    /// Highlight/note count.
    #[serde(default)]
    pub highlight_count: usize,
    /// Subject tags shown as filter pills on the Bookshelf.
    #[serde(default)]
    pub tags: Vec<String>,
    /// User-curated shelves or collections.
    #[serde(default)]
    pub collections: Vec<String>,
    /// True when starred as a favorite.
    #[serde(default)]
    pub favorite: bool,
    /// True when synchronized audio/text overlays or audiobook tracks exist.
    #[serde(default)]
    pub has_media_overlay: bool,
    /// Optional narrator credit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator: Option<String>,
    /// Optional Library of Congress main class letter (`A`, `H`, `Q`, `T`, `Z`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Optional Library of Congress call number (for example `"T10.1"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_number: Option<String>,
    /// Optional catalog origin (`"lc-archive"`, `"okf-bundle"`, `"obsidian-vault"`, `"local"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_origin: Option<String>,
    /// Ubiquitous digital-publishing bibliographic metadata (ISBN, ASIN, DOI, EPUB UID, publisher, series, subjects, rights).
    #[serde(default, skip_serializing_if = "PublishingMetadata::is_default_empty")]
    pub publishing: PublishingMetadata,
    /// Mandatory cryptographic and source provenance retained across every ingest and export.
    #[serde(default, skip_serializing_if = "ProvenanceRecord::is_empty")]
    pub provenance: ProvenanceRecord,
    /// Extensible application-specific metadata bag (ignored by core filters, preserved across saves).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

impl LibraryEntry {
    /// Construct a fresh [`LibraryEntry`] from an application-agnostic [`LibraryItemInput`].
    #[must_use]
    pub fn from_input(input: LibraryItemInput) -> Self {
        let has_media_overlay = input.has_media_overlays
            || matches!(
                input.source_format,
                MediaFormat::Audiobook | MediaFormat::Daisy
            );
        Self {
            book_id: input.item_id,
            title: input.title,
            authors: input.authors,
            source_path: input.source_path,
            source_format: input.source_format,
            genre: default_genre(),
            word_count: input.word_count,
            file_bytes: input.file_size_bytes,
            current_page: 0,
            total_pages: input.section_count.max(1),
            progress_pct: 0.0,
            skin_id: input.skin_id,
            last_opened_epoch_secs: now_epoch_secs(),
            bookmark_count: 0,
            highlight_count: 0,
            tags: input.tags,
            collections: input.collections,
            favorite: false,
            has_media_overlay,
            narrator: None,
            lc_section: input.lc_section,
            call_number: input.call_number,
            source_origin: input.source_origin.or_else(|| Some("local".to_string())),
            publishing: input.publishing,
            provenance: input.provenance,
            extensions: BTreeMap::new(),
        }
    }
}

fn default_genre() -> String {
    "document".to_string()
}

const fn default_total_pages() -> usize {
    1
}

fn default_skin() -> String {
    "atelier-folio".to_string()
}

/// Persisted per-item reading/application state (`progress/<id>.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedItemState {
    /// Owning item identifier.
    #[serde(alias = "item_id")]
    pub book_id: ItemId,
    /// Zero-based active page or section index.
    pub current_page: usize,
    /// Total pages at last save.
    pub total_pages: usize,
    /// Optional reflow-safe anchor string (for example CFI or XPointer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_anchor: Option<String>,
    /// Active theme or skin identifier.
    pub skin_id: String,
    /// Bookmark count mirrored to the catalog summary.
    #[serde(default)]
    pub bookmark_count: usize,
    /// Highlight/note count mirrored to the catalog summary.
    #[serde(default)]
    pub highlight_count: usize,
    /// Opaque host-application payload (typography, annotations, decks, etc.).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub app_state: Value,
    /// Last updated Unix epoch seconds.
    pub updated_epoch_secs: u64,
}

/// Sync or transfer integration source configured in `sync.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibrarySyncSource {
    /// Watched local folder scanned for supported files.
    LocalFolder {
        /// Human label.
        label: String,
        /// Directory path scanned for supported files.
        path: PathBuf,
    },
    /// Local Calibre library directory.
    CalibreLibrary {
        /// Human label.
        label: String,
        /// Root Calibre library path.
        path: PathBuf,
    },
    /// Google Open Knowledge Format (OKF) documentary bundle (`okf-base.yaml`) or vault (`okf-vault.json`).
    OkfBundle {
        /// Human label.
        label: String,
        /// Bundle or vault root directory path.
        path: PathBuf,
        /// Optional explicit manifest path (`okf-base.yaml` or `okf-vault.json`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manifest: Option<PathBuf>,
    },
    /// Obsidian Vault root directory (`.obsidian/`).
    ObsidianVault {
        /// Human label.
        label: String,
        /// Vault root directory path.
        path: PathBuf,
    },
    /// Single-binary `genesis-osm` Edge store (partition >= `0x10000`, zero HTTP wrapper).
    OsmEdgeStore {
        /// Human label.
        label: String,
        /// Local `genesis-osm` store directory path.
        store_path: PathBuf,
        /// Target Edge application partition ID (`0x10000` / `65536` default).
        #[serde(default = "default_osm_edge_partition")]
        partition_id: u64,
    },
    /// Optional loopback `osm-http` cross-library search endpoint (legacy compatibility).
    OsmHttp {
        /// Human label.
        label: String,
        /// Loopback HTTP base URL.
        base_url: String,
    },
}

const fn default_osm_edge_partition() -> u64 {
    0x10000
}

/// Storage capacity and library inventory snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySummary {
    /// Root library directory on disk.
    pub root_dir: PathBuf,
    /// Managed sideload items directory (`<root>/books`).
    pub books_dir: PathBuf,
    /// Total cataloged items.
    pub item_count: usize,
    /// Total bytes across cataloged items.
    pub total_item_bytes: u64,
    /// Total saved bookmarks across the library.
    pub total_bookmarks: usize,
    /// Total saved highlights and notes across the library.
    pub total_highlights: usize,
}

/// Structured metadata update applied atomically by [`crate::LibraryStore::update_metadata`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryMetadataPatch {
    /// Replace display title (must be non-empty after trimming).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Replace primary authors list when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<Vec<String>>,
    /// Replace Library of Congress main class letter (`A`..`Z`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Replace Library of Congress call number (must be non-empty after trimming).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_number: Option<String>,
    /// Set favorite star explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Tags to add (case-insensitive deduplication).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_tags: Vec<String>,
    /// Tags to remove (case-insensitive match).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_tags: Vec<String>,
    /// Collections to add (case-insensitive deduplication).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_collections: Vec<String>,
    /// Collections to remove (case-insensitive match).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_collections: Vec<String>,
}

/// Cleanup report returned by [`crate::LibraryStore::remove_entry`].
///
/// Removing a catalog entry never deletes the original document file on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRemoveReport {
    /// Canonical `blake3:...` identifier of the removed entry.
    pub item_id: String,
    /// Whether an entry existed and was deleted from `library.json`.
    pub removed: bool,
    /// Whether a per-item progress file (`progress/<slug>.json`) was removed.
    pub progress_removed: bool,
    /// Number of Reading Table Bags pruned of this item ID.
    pub bags_updated: usize,
    /// Number of provenance-linked annotations removed for this item ID.
    pub annotations_removed: usize,
    /// Whether existing retrieval indices were incrementally synchronized.
    pub retrieval_synced: bool,
}
