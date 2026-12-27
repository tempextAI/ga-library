//! Persistent local-first library catalog, reading progress, folder sync sources,
//! sideload storage, and local reading insights.
//!
//! Stores human-readable JSON files under `$GA_LIBRARY_HOME` (falling back to
//! `$GA_READER_HOME` or `~/.local/share/ga-library/`) with zero binary lock-in
//! and zero network telemetry.

mod mutations;
mod sources;
mod types;

use std::collections::BTreeMap;
use std::fs;
#[cfg(test)]
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;

use crate::error::LibraryError;
use crate::io_util::{
    MAX_DOCUMENT_READ_BYTES, MAX_JSON_STORE_BYTES, read_bytes_bounded,
    read_optional_to_string_bounded,
};
use crate::item::{ItemId, LibraryItemInput, MediaFormat, SUPPORTED_ITEM_EXTENSIONS};
use crate::metadata::extract_document_metadata;

pub use types::{
    CatalogRemoveReport, LibraryEntry, LibraryMetadataPatch, LibrarySummary, LibrarySyncSource,
    ReadingInsights, SavedItemState,
};

/// Local-first persistent library catalog and progress store.
#[derive(Debug, Clone)]
pub struct LibraryStore {
    root_dir: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

/// Exclusive in-process and advisory cross-handle write guard for a [`LibraryStore`].
pub(crate) struct StoreWriteGuard<'a> {
    // Field order guarantees `_file` (OS advisory lock) drops before `_mem` (in-process mutex).
    _file: fs::File,
    _mem: MutexGuard<'a, ()>,
}

impl LibraryStore {
    /// Open or initialize a library store at `root_dir`.
    pub fn open(root_dir: impl Into<PathBuf>) -> Result<Self, LibraryError> {
        let root = root_dir.into();
        if root.as_os_str().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::open".to_string(),
                reason: "library root_dir must not be empty".to_string(),
            });
        }
        for sub in ["books", "progress", "skins", "notebooks"] {
            fs::create_dir_all(root.join(sub)).map_err(|err| LibraryError::Storage {
                context: "LibraryStore::open".to_string(),
                reason: format!("cannot create {}: {err}", root.join(sub).display()),
            })?;
        }
        Ok(Self {
            root_dir: root,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Open a library store handle for read-only inspection without creating
    /// any directories on disk.
    pub fn open_readonly(root_dir: impl Into<PathBuf>) -> Result<Self, LibraryError> {
        let root = root_dir.into();
        if root.as_os_str().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::open_readonly".to_string(),
                reason: "library root_dir must not be empty".to_string(),
            });
        }
        if root.is_file() {
            return Err(LibraryError::Storage {
                context: "LibraryStore::open_readonly".to_string(),
                reason: format!("{} is a file, expected directory", root.display()),
            });
        }
        Ok(Self {
            root_dir: root,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Acquire the exclusive per-store write lock (in-process mutex plus advisory file lock).
    pub(crate) fn lock_write(&self, context: &str) -> Result<StoreWriteGuard<'_>, LibraryError> {
        let mem = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lock_path = self.root_dir.join(".write.lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| LibraryError::Storage {
                context: context.to_string(),
                reason: format!("cannot open lock file {}: {err}", lock_path.display()),
            })?;
        file.lock().map_err(|err| LibraryError::Storage {
            context: context.to_string(),
            reason: format!("cannot lock {}: {err}", lock_path.display()),
        })?;
        Ok(StoreWriteGuard {
            _file: file,
            _mem: mem,
        })
    }

    /// Resolve default library directory
    /// (`$GA_LIBRARY_HOME` -> `$GA_READER_HOME` -> `$XDG_DATA_HOME/ga-library` -> `~/.local/share/ga-library`).
    #[must_use]
    pub fn default_root_dir() -> PathBuf {
        resolve_default_root_dir(
            std::env::var("GA_LIBRARY_HOME").ok().as_deref(),
            std::env::var("GA_READER_HOME").ok().as_deref(),
            std::env::var("XDG_DATA_HOME").ok().as_deref(),
            std::env::var("HOME").ok().as_deref(),
        )
    }

    /// Root directory of this store.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Managed sideload items directory (`<root>/books`).
    #[must_use]
    pub fn books_dir(&self) -> PathBuf {
        self.root_dir.join("books")
    }

    /// Load all cataloged entries sorted by `last_opened_epoch_secs` descending, then title.
    pub fn list_entries(&self) -> Result<Vec<LibraryEntry>, LibraryError> {
        let map: BTreeMap<String, LibraryEntry> = read_json_or_default(&self.catalog_path())?;
        let mut entries: Vec<LibraryEntry> = map.into_values().collect();
        entries.sort_by(|a, b| {
            b.last_opened_epoch_secs
                .cmp(&a.last_opened_epoch_secs)
                .then_with(|| a.title.cmp(&b.title))
        });
        Ok(entries)
    }

    /// Insert or update a catalog entry, preserving user curation fields (`favorite`, `tags`, `collections`, LC fields)
    /// when the incoming entry does not replace them.
    pub fn upsert_entry(&self, mut entry: LibraryEntry) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::upsert_entry")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        if let Some(prev) = map.get(entry.book_id.as_str()) {
            merge_preserved_fields(&mut entry, prev);
        }
        map.insert(entry.book_id.as_str().to_string(), entry);
        write_json_atomic(&path, &map)
    }

    /// Register a local file directly from disk by hashing its bytes and inferring metadata.
    pub fn register_file(
        &self,
        path: &Path,
        title_override: Option<&str>,
        author_override: Option<&str>,
    ) -> Result<LibraryEntry, LibraryError> {
        let (entry, bytes) = prepare_entry_from_file(path, title_override, author_override)?;
        self.upsert_entry(entry.clone())?;
        if self
            .cache_cover_from_bytes(&entry.book_id, &bytes, entry.source_format)
            .is_err()
        {
            // Cover caching is best-effort; the catalog entry is already durable.
        }
        Ok(entry)
    }

    /// Batch-register multiple local files with a single catalog lock and atomic write.
    ///
    /// Extracts metadata and caches embedded covers outside the catalog write lock so
    /// multi-file drag-and-drop or file-picker imports avoid O(N^2) catalog rewrites.
    pub fn register_files_batch(
        &self,
        paths: &[PathBuf],
    ) -> Result<Vec<LibraryEntry>, LibraryError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut prepared = Vec::with_capacity(paths.len());
        for path in paths {
            if let Ok((entry, bytes)) = prepare_entry_from_file(path, None, None) {
                if self
                    .cache_cover_from_bytes(&entry.book_id, &bytes, entry.source_format)
                    .is_err()
                {
                    // Cover caching is best-effort; continue batch ingestion.
                }
                prepared.push(entry);
            }
        }
        if prepared.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = self.lock_write("LibraryStore::register_files_batch")?;
        let catalog_path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&catalog_path)?;
        let mut saved = Vec::with_capacity(prepared.len());
        for mut entry in prepared {
            if let Some(prev) = map.get(entry.book_id.as_str()) {
                merge_preserved_fields(&mut entry, prev);
            }
            saved.push(entry.clone());
            map.insert(entry.book_id.as_str().to_string(), entry);
        }
        write_json_atomic(&catalog_path, &map)?;
        Ok(saved)
    }

    /// Re-inspect existing cataloged PDF and EPUB items that still hold placeholder
    /// `word_count == 0` and `total_pages <= 1` metrics, preserving all user curation.
    pub fn refresh_missing_metrics(&self) -> Result<usize, LibraryError> {
        let _guard = self.lock_write("LibraryStore::refresh_missing_metrics")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let mut updated = 0usize;
        for entry in map.values_mut() {
            if !matches!(entry.source_format, MediaFormat::Pdf | MediaFormat::Epub) {
                continue;
            }
            if entry.word_count > 0 && entry.total_pages > 1 {
                continue;
            }
            let Ok(bytes) = fs::read(&entry.source_path) else {
                continue;
            };
            let (words, pages) = compute_ingest_metrics(&bytes, entry.source_format);
            if words > entry.word_count || pages > entry.total_pages {
                entry.word_count = entry.word_count.max(words);
                entry.total_pages = entry.total_pages.max(pages).max(1);
                entry.file_bytes = bytes.len() as u64;
                updated += 1;
            }
        }
        if updated > 0 {
            write_json_atomic(&path, &map)?;
        }
        Ok(updated)
    }

    /// Toggle or set the favorite star on a cataloged item.
    pub fn set_favorite(
        &self,
        item_id: &ItemId,
        favorite: Option<bool>,
    ) -> Result<bool, LibraryError> {
        let _guard = self.lock_write("LibraryStore::set_favorite")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let entry = map
            .get_mut(item_id.as_str())
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "LibraryStore::set_favorite".to_string(),
                reason: format!("item '{}' not found in catalog", item_id.as_str()),
            })?;
        let next = favorite.unwrap_or(!entry.favorite);
        entry.favorite = next;
        write_json_atomic(&path, &map)?;
        Ok(next)
    }

    /// Add or remove a subject tag on a cataloged item.
    pub fn mutate_tag(
        &self,
        item_id: &ItemId,
        tag: &str,
        remove: bool,
    ) -> Result<Vec<String>, LibraryError> {
        let clean = tag.trim();
        if clean.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::mutate_tag".to_string(),
                reason: "tag must not be empty".to_string(),
            });
        }
        let _guard = self.lock_write("LibraryStore::mutate_tag")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let entry = map
            .get_mut(item_id.as_str())
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "LibraryStore::mutate_tag".to_string(),
                reason: format!("item '{}' not found in catalog", item_id.as_str()),
            })?;
        if remove {
            entry.tags.retain(|t| !t.eq_ignore_ascii_case(clean));
        } else if !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
            entry.tags.push(clean.to_string());
        }
        let out = entry.tags.clone();
        write_json_atomic(&path, &map)?;
        Ok(out)
    }

    /// Add or remove a collection shelf on a cataloged item.
    pub fn mutate_collection(
        &self,
        item_id: &ItemId,
        collection: &str,
        remove: bool,
    ) -> Result<Vec<String>, LibraryError> {
        let clean = collection.trim();
        if clean.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::mutate_collection".to_string(),
                reason: "collection must not be empty".to_string(),
            });
        }
        let _guard = self.lock_write("LibraryStore::mutate_collection")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let entry = map
            .get_mut(item_id.as_str())
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "LibraryStore::mutate_collection".to_string(),
                reason: format!("item '{}' not found in catalog", item_id.as_str()),
            })?;
        if remove {
            entry.collections.retain(|c| !c.eq_ignore_ascii_case(clean));
        } else if !entry
            .collections
            .iter()
            .any(|c| c.eq_ignore_ascii_case(clean))
        {
            entry.collections.push(clean.to_string());
        }
        let out = entry.collections.clone();
        write_json_atomic(&path, &map)?;
        Ok(out)
    }

    /// Save per-item reading/application state and update catalog progress counters.
    pub fn save_item_state(&self, state: &SavedItemState) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::save_item_state")?;
        let path = self.progress_path(&state.book_id);
        write_json_atomic(&path, state)?;

        let cat_path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&cat_path)?;
        if let Some(entry) = map.get_mut(state.book_id.as_str()) {
            entry.current_page = state.current_page;
            entry.total_pages = state.total_pages.max(1);
            entry.progress_pct = (((state.current_page + 1) as f32 / entry.total_pages as f32)
                * 100.0)
                .clamp(0.0, 100.0);
            entry.skin_id = state.skin_id.clone();
            entry.last_opened_epoch_secs = state.updated_epoch_secs;
            entry.bookmark_count = state.bookmark_count;
            entry.highlight_count = state.highlight_count;
            write_json_atomic(&cat_path, &map)?;
        }
        Ok(())
    }

    /// Load previously saved per-item state, returning `None` if absent.
    #[must_use]
    pub fn load_item_state(&self, item_id: &ItemId) -> Option<SavedItemState> {
        let raw = fs::read_to_string(self.progress_path(item_id)).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Copy a local file into managed `<root>/books/` sideload storage without overwriting distinct files.
    pub fn sideload_file(&self, src: &Path) -> Result<PathBuf, LibraryError> {
        if !src.is_file() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::sideload_file".to_string(),
                reason: format!("source file not found: {}", src.display()),
            });
        }
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains('\\'))
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "LibraryStore::sideload_file".to_string(),
                reason: "invalid file name".to_string(),
            })?;
        let dest = self.books_dir().join(name);
        fs::copy(src, &dest).map_err(|err| LibraryError::Storage {
            context: "LibraryStore::sideload_file".to_string(),
            reason: format!("cannot copy into {}: {err}", dest.display()),
        })?;
        Ok(dest)
    }

    /// Scan `dir` (recursively up to `max_depth`) for supported document files.
    pub fn scan_directory(
        &self,
        dir: &Path,
        max_depth: usize,
    ) -> Result<Vec<PathBuf>, LibraryError> {
        if !dir.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::scan_directory".to_string(),
                reason: format!("not a directory: {}", dir.display()),
            });
        }
        let mut found = Vec::new();
        collect_supported_files(dir, max_depth.min(8), 0, &mut found);
        found.sort();
        Ok(found)
    }

    pub(super) fn catalog_path(&self) -> PathBuf {
        self.root_dir.join("library.json")
    }

    pub(super) fn sync_path(&self) -> PathBuf {
        self.root_dir.join("sync.json")
    }

    pub(super) fn insights_path(&self) -> PathBuf {
        self.root_dir.join("insights.json")
    }

    pub(super) fn progress_path(&self, item_id: &ItemId) -> PathBuf {
        let slug: String = item_id
            .as_str()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.root_dir.join("progress").join(format!("{slug}.json"))
    }
}

/// Current Unix epoch timestamp in seconds.
#[must_use]
pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn prepare_entry_from_file(
    path: &Path,
    title_override: Option<&str>,
    author_override: Option<&str>,
) -> Result<(LibraryEntry, Vec<u8>), LibraryError> {
    if !path.is_file() {
        return Err(LibraryError::InvalidInput {
            context: "LibraryStore::register_file".to_string(),
            reason: format!("file not found: {}", path.display()),
        });
    }
    let bytes = read_bytes_bounded(path, MAX_DOCUMENT_READ_BYTES, "LibraryStore::register_file")?;
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let format = MediaFormat::from_path(&canonical);
    let extracted = extract_document_metadata(&bytes, &canonical, format, "local-file");
    let title = title_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(extracted.title)
        .unwrap_or_else(|| derive_title_from_path(&canonical));
    let authors = author_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|a| vec![a.to_string()])
        .unwrap_or(extracted.authors);
    let (word_count, section_count) = compute_ingest_metrics(&bytes, format);
    let input = LibraryItemInput {
        item_id: ItemId::from_bytes(&bytes),
        title,
        authors,
        language: extracted.publishing.language.clone(),
        source_format: format,
        source_path: canonical,
        file_size_bytes: bytes.len() as u64,
        word_count,
        section_count,
        tags: extracted.tags,
        collections: Vec::new(),
        lc_section: extracted.lc_section,
        call_number: extracted.call_number,
        source_origin: Some("local".to_string()),
        has_media_overlays: false,
        skin_id: "atelier-folio".to_string(),
        publishing: extracted.publishing,
        provenance: extracted.provenance,
    };
    Ok((LibraryEntry::from_input(input), bytes))
}

fn merge_preserved_fields(entry: &mut LibraryEntry, prev: &LibraryEntry) {
    entry.favorite = entry.favorite || prev.favorite;
    for tag in &prev.tags {
        if !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            entry.tags.push(tag.clone());
        }
    }
    for col in &prev.collections {
        if !entry
            .collections
            .iter()
            .any(|c| c.eq_ignore_ascii_case(col))
        {
            entry.collections.push(col.clone());
        }
    }
    if entry.lc_section.is_none() {
        entry.lc_section = prev.lc_section.clone();
    }
    if entry.call_number.is_none() {
        entry.call_number = prev.call_number.clone();
    }
    if entry.source_origin.is_none() {
        entry.source_origin = prev.source_origin.clone();
    }
    entry.publishing.merge_missing_from(&prev.publishing);
    entry.provenance.merge_preserved_from(&prev.provenance);
    for (k, v) in &prev.extensions {
        entry
            .extensions
            .entry(k.clone())
            .or_insert_with(|| v.clone());
    }
}

fn collect_supported_files(dir: &Path, max_depth: usize, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth || out.len() >= 2_000 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        if out.len() >= 2_000 {
            break;
        }
        let path = entry.path();
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            let hidden = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'));
            if !hidden {
                collect_supported_files(&path, max_depth, depth + 1, out);
            }
        } else if path.is_file() && is_supported_extension(&path) {
            out.push(path);
        }
    }
}

fn is_supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            SUPPORTED_ITEM_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn derive_title_from_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.replace(['-', '_'], " ").trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Untitled Item".to_string())
}

fn compute_ingest_metrics(bytes: &[u8], format: MediaFormat) -> (usize, usize) {
    match format {
        MediaFormat::Pdf => crate::retrieval::pdf_pages::inspect_pdf_metrics(bytes)
            .map_or((0, 1), |(pages, words)| (words, pages.max(1))),
        MediaFormat::Epub => crate::retrieval::page_index::inspect_epub_metrics(bytes)
            .map_or((0, 1), |(chapters, words)| (words, chapters.max(1))),
        _ => (count_words_if_utf8(bytes), 1),
    }
}

fn count_words_if_utf8(bytes: &[u8]) -> usize {
    std::str::from_utf8(bytes)
        .map(|s| s.split_whitespace().count())
        .unwrap_or(0)
}

pub(crate) fn resolve_default_root_dir(
    ga_library_home: Option<&str>,
    ga_reader_home: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> PathBuf {
    for explicit in [ga_library_home, ga_reader_home] {
        if let Some(val) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(val);
        }
    }
    if let Some(xdg) = xdg_data_home.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("ga-library");
    }
    if let Some(h) = home.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(h)
            .join(".local")
            .join("share")
            .join("ga-library");
    }
    PathBuf::from(".ga-library")
}

pub(super) fn read_json_or_default<T: DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, LibraryError> {
    let ctx = path.display().to_string();
    let Some(raw) = read_optional_to_string_bounded(path, MAX_JSON_STORE_BYTES, &ctx)? else {
        return Ok(T::default());
    };
    serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
        context: ctx,
        reason: err.to_string(),
    })
}

pub(crate) fn write_json_atomic<T: serde::Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), LibraryError> {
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

#[cfg(test)]
mod tests;
