//! Atomic catalog metadata updates and clean catalog entry removal for [`LibraryStore`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::error::LibraryError;
use crate::item::ItemId;

use super::{
    CatalogRemoveReport, LibraryEntry, LibraryMetadataPatch, LibraryStore, now_epoch_secs,
    read_json_or_default, write_json_atomic,
};

impl LibraryStore {
    /// Drop catalog rows that point at `source_path` under an item ID other than `keep`.
    ///
    /// Item IDs are content hashes, so re-registering an edited file adds a new row.
    /// Folder watch and manual sync call this to retire the stale row. Only `library.json`
    /// changes; progress, bags, and annotations stay under the old ID as provenance.
    pub fn retire_superseded_entries(
        &self,
        source_path: &Path,
        keep: &ItemId,
    ) -> Result<usize, LibraryError> {
        let _guard = self.lock_write("LibraryStore::retire_superseded_entries")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let before = map.len();
        map.retain(|id, entry| id == keep.as_str() || entry.source_path != source_path);
        let retired = before.saturating_sub(map.len());
        if retired > 0 {
            write_json_atomic(&path, &map)?;
        }
        Ok(retired)
    }

    /// Resolve an exact `blake3:...` item ID, unambiguous ID prefix, or source BLAKE3 prefix.
    pub fn resolve_entry_id(&self, id_or_prefix: &str) -> Result<ItemId, LibraryError> {
        let needle = id_or_prefix.trim();
        if needle.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::resolve_entry_id".to_string(),
                reason: "item_id must not be empty".to_string(),
            });
        }
        let entries = self.list_entries()?;
        if let Some(exact) = entries.iter().find(|e| e.book_id.as_str() == needle) {
            return Ok(exact.book_id.clone());
        }
        let matches: Vec<&LibraryEntry> = entries
            .iter()
            .filter(|e| {
                e.book_id.as_str().starts_with(needle)
                    || e.provenance.source_blake3.starts_with(needle)
            })
            .collect();
        match matches.as_slice() {
            [only] => Ok(only.book_id.clone()),
            [] => Err(LibraryError::InvalidInput {
                context: "LibraryStore::resolve_entry_id".to_string(),
                reason: format!("catalog item '{needle}' not found"),
            }),
            _ => Err(LibraryError::InvalidInput {
                context: "LibraryStore::resolve_entry_id".to_string(),
                reason: format!(
                    "item prefix '{needle}' is ambiguous ({} matches)",
                    matches.len()
                ),
            }),
        }
    }

    /// Apply a structured metadata patch (`title`, `authors`, `lc_section`, `call_number`,
    /// `favorite`, tags, and collections) atomically to one cataloged item.
    pub fn update_metadata(
        &self,
        item_id: &ItemId,
        patch: &LibraryMetadataPatch,
    ) -> Result<LibraryEntry, LibraryError> {
        let _guard = self.lock_write("LibraryStore::update_metadata")?;
        let path = self.catalog_path();
        let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
        let entry = map
            .get_mut(item_id.as_str())
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "LibraryStore::update_metadata".to_string(),
                reason: format!("item '{}' not found in catalog", item_id.as_str()),
            })?;
        apply_metadata_patch(entry, patch)?;
        let updated = entry.clone();
        write_json_atomic(&path, &map)?;
        Ok(updated)
    }

    /// Remove a cataloged entry from `library.json`, its progress file, all Reading Table Bags,
    /// its provenance-linked annotations, and active retrieval indices without deleting the
    /// underlying source file on disk.
    pub fn remove_entry(&self, item_id: &ItemId) -> Result<CatalogRemoveReport, LibraryError> {
        let (progress_removed, bags_updated, annotations_removed) = {
            let _guard = self.lock_write("LibraryStore::remove_entry")?;
            let path = self.catalog_path();
            let mut map: BTreeMap<String, LibraryEntry> = read_json_or_default(&path)?;
            if map.remove(item_id.as_str()).is_none() {
                return Ok(CatalogRemoveReport {
                    item_id: item_id.as_str().to_string(),
                    removed: false,
                    progress_removed: false,
                    bags_updated: 0,
                    annotations_removed: 0,
                    retrieval_synced: false,
                });
            }
            write_json_atomic(&path, &map)?;

            let prog_path = self.progress_path(item_id);
            let progress_removed = match fs::remove_file(&prog_path) {
                Ok(()) => true,
                Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                Err(err) => {
                    return Err(LibraryError::Storage {
                        context: "LibraryStore::remove_entry".to_string(),
                        reason: format!("cannot remove {}: {err}", prog_path.display()),
                    });
                }
            };

            let mut bags_updated = 0usize;
            if self.reading_bags_path().is_file() {
                let mut bag_store = self.load_reading_bags()?;
                for bag in bag_store.bags.values_mut() {
                    let before = bag.item_ids.len();
                    bag.item_ids.retain(|id| id != item_id.as_str());
                    if bag.item_ids.len() != before {
                        bag.updated_at_epoch_secs = now_epoch_secs();
                        bags_updated += 1;
                    }
                }
                if bags_updated > 0 {
                    self.save_reading_bags_unlocked(&bag_store)?;
                }
            }

            let mut annotations_removed = 0usize;
            if self.annotations_path().is_file() {
                let mut ann_store = self.load_annotations()?;
                let before = ann_store.annotations.len();
                ann_store
                    .annotations
                    .retain(|_, rec| rec.item_id != *item_id);
                annotations_removed = before.saturating_sub(ann_store.annotations.len());
                if annotations_removed > 0 {
                    self.save_annotations_unlocked(&ann_store)?;
                }
            }

            (progress_removed, bags_updated, annotations_removed)
        };

        let retrieval_dir = self.root_dir().join("retrieval");
        let retrieval_synced = if retrieval_dir.join("meta.json").is_file() {
            let mut engine = crate::retrieval::RetrievalEngine::open_dir(&retrieval_dir)?;
            let _delta = engine.sync_incremental(self)?;
            true
        } else {
            false
        };

        Ok(CatalogRemoveReport {
            item_id: item_id.as_str().to_string(),
            removed: true,
            progress_removed,
            bags_updated,
            annotations_removed,
            retrieval_synced,
        })
    }
}

pub(super) fn apply_metadata_patch(
    entry: &mut LibraryEntry,
    patch: &LibraryMetadataPatch,
) -> Result<(), LibraryError> {
    if let Some(raw_title) = patch.title.as_deref() {
        let clean = raw_title.trim();
        if clean.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::update_metadata".to_string(),
                reason: "title must not be empty".to_string(),
            });
        }
        entry.title = clean.to_string();
    }
    if let Some(authors) = patch.authors.as_ref() {
        entry.authors = authors
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if let Some(raw_lc) = patch.lc_section.as_deref() {
        let Some(sec) = crate::lc_taxonomy::normalize_lc_section(raw_lc) else {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::update_metadata".to_string(),
                reason: format!("invalid LC section '{raw_lc}'"),
            });
        };
        entry.lc_section = Some(sec.to_string());
        if patch.call_number.is_none() {
            entry.call_number = Some(format!("{}.1", crate::lc_taxonomy::lc_call_prefix(sec)));
        }
    }
    if let Some(raw_call) = patch.call_number.as_deref() {
        let clean = raw_call.trim();
        if clean.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::update_metadata".to_string(),
                reason: "call_number must not be empty".to_string(),
            });
        }
        entry.call_number = Some(clean.to_string());
    }
    if let Some(fav) = patch.favorite {
        entry.favorite = fav;
    }
    for tag in &patch.remove_tags {
        let clean = tag.trim();
        if !clean.is_empty() {
            entry.tags.retain(|t| !t.eq_ignore_ascii_case(clean));
        }
    }
    for tag in &patch.add_tags {
        let clean = tag.trim();
        if !clean.is_empty() && !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
            entry.tags.push(clean.to_string());
        }
    }
    for col in &patch.remove_collections {
        let clean = col.trim();
        if !clean.is_empty() {
            entry.collections.retain(|c| !c.eq_ignore_ascii_case(clean));
        }
    }
    for col in &patch.add_collections {
        let clean = col.trim();
        if !clean.is_empty()
            && !entry
                .collections
                .iter()
                .any(|c| c.eq_ignore_ascii_case(clean))
        {
            entry.collections.push(clean.to_string());
        }
    }
    entry.provenance.updated_at_epoch_secs = now_epoch_secs();
    Ok(())
}
