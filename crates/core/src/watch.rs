//! Bounded polling folder watch for zero-config auto-ingest.
//!
//! [`LibraryStore::watch_tick`] compares a cheap `(length, mtime)` snapshot of
//! every saved sync source against the previous snapshot. It registers new or
//! changed documents in local folders, re-syncs changed OKF bundles and Obsidian
//! vaults, backfills covers, and refreshes retrieval indices only when something
//! changed. Every walk is bounded by depth, file count, and per-tick ingest caps.
//! Item IDs are content hashes, so an edited file gets a new ID; the tick retires
//! the stale catalog row for the same path and keeps its notes as provenance.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::obsidian::sync_obsidian_vault_into_store;
use crate::okf::sync_okf_bundle_into_store;
use crate::retrieval::RetrievalEngine;
use crate::store::{LibraryStore, LibrarySyncSource};

/// Default polling interval in seconds.
pub const DEFAULT_WATCH_INTERVAL_SECS: u64 = 10;
/// Smallest accepted polling interval in seconds.
pub const MIN_WATCH_INTERVAL_SECS: u64 = 1;
/// Largest accepted polling interval in seconds (1 day).
pub const MAX_WATCH_INTERVAL_SECS: u64 = 86_400;
/// Maximum documents registered in one tick; the rest wait for the next tick.
pub const MAX_WATCH_INGEST_PER_TICK: usize = 500;

const FOLDER_SCAN_DEPTH: usize = 5;
const BUNDLE_SCAN_DEPTH: usize = 8;
const MAX_BUNDLE_FILES: usize = 20_000;

/// Cheap change fingerprint for one file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    /// File length in bytes.
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch (`0` when unavailable).
    pub modified_ns: u64,
}

/// Aggregate change fingerprint for one OKF bundle or Obsidian vault directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleStamp {
    /// Number of visible files walked.
    pub file_count: u64,
    /// Sum of visible file lengths in bytes.
    pub total_len: u64,
    /// Latest visible file modification time in nanoseconds.
    pub newest_modified_ns: u64,
}

/// Snapshot of every watched sync source, carried between ticks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchSnapshot {
    /// Per-document stamps for local folder sources.
    pub files: BTreeMap<PathBuf, FileStamp>,
    /// Aggregate stamps for OKF bundle and Obsidian vault sources.
    pub bundles: BTreeMap<PathBuf, BundleStamp>,
}

/// Outcome of one watch tick.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchTickReport {
    /// Sync sources whose directories existed and were scanned.
    pub sources_scanned: usize,
    /// Documents seen across local folder sources.
    pub files_seen: usize,
    /// New or changed documents registered into the catalog.
    pub files_ingested: usize,
    /// Documents that failed to register (retried next tick).
    pub files_failed: usize,
    /// Stale catalog rows retired because their source file changed content.
    pub entries_retired: usize,
    /// OKF bundles and Obsidian vaults re-synced after a change.
    pub bundles_resynced: usize,
    /// Covers newly cached after ingest.
    pub covers_cached: usize,
    /// Whether retrieval indices were refreshed this tick.
    pub retrieval_synced: bool,
    /// True when the per-tick ingest cap deferred work to the next tick.
    pub deferred: bool,
}

impl WatchTickReport {
    /// Whether this tick changed the catalog.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.files_ingested > 0 || self.bundles_resynced > 0
    }
}

/// Clamp a requested polling interval into the supported range.
#[must_use]
pub fn clamp_watch_interval_secs(requested: u64) -> u64 {
    requested.clamp(MIN_WATCH_INTERVAL_SECS, MAX_WATCH_INTERVAL_SECS)
}

impl LibraryStore {
    /// Run one bounded watch tick against `previous` and return the next snapshot.
    ///
    /// Folder documents absent from `previous` are ingested only when the catalog
    /// has no entry at the same canonical path and length, so the first tick
    /// catches up on uncataloged files without re-hashing the whole library.
    /// Bundles absent from `previous` are recorded as a baseline, not re-synced.
    pub fn watch_tick(
        &self,
        previous: &WatchSnapshot,
    ) -> Result<(WatchSnapshot, WatchTickReport), LibraryError> {
        self.watch_tick_with_limit(previous, MAX_WATCH_INGEST_PER_TICK)
    }

    /// Run one watch tick registering at most `max_ingest` documents (minimum `1`).
    pub fn watch_tick_with_limit(
        &self,
        previous: &WatchSnapshot,
        max_ingest: usize,
    ) -> Result<(WatchSnapshot, WatchTickReport), LibraryError> {
        let max_ingest = max_ingest.clamp(1, MAX_WATCH_INGEST_PER_TICK);
        let sources = self.list_sync_sources()?;
        let cataloged: BTreeSet<(PathBuf, u64)> = self
            .list_entries()?
            .into_iter()
            .map(|e| (e.source_path, e.file_bytes))
            .collect();
        let mut next = WatchSnapshot::default();
        let mut report = WatchTickReport::default();
        for source in &sources {
            match source {
                LibrarySyncSource::LocalFolder { path, .. }
                | LibrarySyncSource::CalibreLibrary { path, .. }
                    if path.is_dir() =>
                {
                    report.sources_scanned += 1;
                    self.watch_folder(
                        path,
                        previous,
                        &cataloged,
                        max_ingest,
                        &mut next,
                        &mut report,
                    );
                }
                LibrarySyncSource::OkfBundle { path, .. } if path.is_dir() => {
                    report.sources_scanned += 1;
                    if bundle_changed(path, previous, &mut next)
                        && sync_okf_bundle_into_store(self, path, false).is_ok()
                    {
                        report.bundles_resynced += 1;
                    }
                }
                LibrarySyncSource::ObsidianVault { path, .. } if path.is_dir() => {
                    report.sources_scanned += 1;
                    if bundle_changed(path, previous, &mut next)
                        && sync_obsidian_vault_into_store(self, path, false).is_ok()
                    {
                        report.bundles_resynced += 1;
                    }
                }
                _ => {}
            }
        }
        if report.changed() {
            report.covers_cached = self.refresh_missing_covers().unwrap_or(0);
            report.retrieval_synced = RetrievalEngine::open_synced(self).is_ok();
        }
        Ok((next, report))
    }

    fn watch_folder(
        &self,
        dir: &Path,
        previous: &WatchSnapshot,
        cataloged: &BTreeSet<(PathBuf, u64)>,
        max_ingest: usize,
        next: &mut WatchSnapshot,
        report: &mut WatchTickReport,
    ) {
        let Ok(files) = self.scan_directory(dir, FOLDER_SCAN_DEPTH) else {
            return;
        };
        for file in files {
            let Some(stamp) = file_stamp(&file) else {
                continue;
            };
            report.files_seen += 1;
            let changed = match previous.files.get(&file) {
                Some(prev) => *prev != stamp,
                None => {
                    let canonical = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
                    !cataloged.contains(&(canonical, stamp.len))
                }
            };
            if !changed {
                next.files.insert(file, stamp);
                continue;
            }
            if report.files_ingested + report.files_failed >= max_ingest {
                // Leave it out of the snapshot so the next tick retries it.
                report.deferred = true;
                continue;
            }
            match self.register_file(&file, None, None) {
                Ok(entry) => {
                    report.files_ingested += 1;
                    report.entries_retired += self
                        .retire_superseded_entries(&entry.source_path, &entry.book_id)
                        .unwrap_or(0);
                    next.files.insert(file, stamp);
                }
                Err(_) => report.files_failed += 1,
            }
        }
    }
}

fn bundle_changed(dir: &Path, previous: &WatchSnapshot, next: &mut WatchSnapshot) -> bool {
    let stamp = bundle_stamp(dir);
    let changed = previous.bundles.get(dir).is_some_and(|prev| *prev != stamp);
    next.bundles.insert(dir.to_path_buf(), stamp);
    changed
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(FileStamp {
        len: meta.len(),
        modified_ns: modified_ns(&meta),
    })
}

fn modified_ns(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

fn bundle_stamp(dir: &Path) -> BundleStamp {
    let mut stamp = BundleStamp::default();
    walk_bundle(dir, 0, &mut stamp);
    stamp
}

fn walk_bundle(dir: &Path, depth: usize, stamp: &mut BundleStamp) {
    if depth > BUNDLE_SCAN_DEPTH {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        if stamp.file_count >= MAX_BUNDLE_FILES as u64 {
            return;
        }
        let path = entry.path();
        let hidden = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'));
        if hidden || path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            walk_bundle(&path, depth + 1, stamp);
        } else if let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            stamp.file_count += 1;
            stamp.total_len = stamp.total_len.saturating_add(meta.len());
            stamp.newest_modified_ns = stamp.newest_modified_ns.max(modified_ns(&meta));
        }
    }
}

#[cfg(test)]
mod tests;
