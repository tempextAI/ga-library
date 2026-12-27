//! Incremental BLAKE3-diffed synchronization helpers for [`RetrievalEngine`].

use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::fs;

use crate::error::LibraryError;
use crate::store::{LibraryEntry, LibraryStore, now_epoch_secs};

use super::RetrievalEngine;
use super::bm25::Bm25Index;
use super::cas::CasIndex;
use super::graph::KnowledgeGraph;
use super::page_index::PageIndex;
use super::types::{
    RetrievalMeta, RetrievalSyncDelta, compute_catalog_fingerprint, compute_entry_fingerprint,
};

impl RetrievalEngine {
    /// Incrementally synchronize CAS, Page Index, BM25, and Knowledge Graph against `store`.
    ///
    /// - When the catalog fingerprint is unchanged, performs zero disk payload reads.
    /// - When per-item fingerprints exist, reads and re-indexes only added or modified entries
    ///   and prunes removed entries without touching unchanged documents.
    /// - Falls back to a full rebuild on first sync or when upgrading a pre-incremental `meta.json`.
    pub fn sync_incremental(
        &mut self,
        store: &LibraryStore,
    ) -> Result<RetrievalSyncDelta, LibraryError> {
        let entries = store.list_entries()?;
        let catalog_fp = compute_catalog_fingerprint(&entries);
        if self.meta.catalog_fingerprint == catalog_fp && !catalog_fp.is_empty() {
            return Ok(RetrievalSyncDelta {
                unchanged: entries.len(),
                ..RetrievalSyncDelta::default()
            });
        }

        let has_prior_item_fps =
            !self.meta.item_fingerprints.is_empty() || self.meta.catalog_fingerprint.is_empty();
        let is_legacy_without_fps =
            !self.meta.catalog_fingerprint.is_empty() && self.meta.item_fingerprints.is_empty();

        if is_legacy_without_fps || (!has_prior_item_fps && !entries.is_empty()) {
            self.rebuild_with_entries(&entries, catalog_fp)?;
            return Ok(RetrievalSyncDelta {
                added: entries.len(),
                full_rebuild: true,
                ..RetrievalSyncDelta::default()
            });
        }

        let mut next_fps: BTreeMap<String, String> = BTreeMap::new();
        let mut entry_by_id: BTreeMap<String, &LibraryEntry> = BTreeMap::new();
        for entry in &entries {
            let id = entry.book_id.as_str().to_string();
            next_fps.insert(id.clone(), compute_entry_fingerprint(entry));
            entry_by_id.insert(id, entry);
        }

        let mut delta = RetrievalSyncDelta::default();
        let prev_ids: Vec<String> = self.meta.item_fingerprints.keys().cloned().collect();
        for old_id in prev_ids {
            if !next_fps.contains_key(&old_id)
                && let Some(item_id) = crate::item::ItemId::parse(old_id)
            {
                self.cas.remove_item(&item_id);
                self.page_index.remove_item(&item_id);
                self.bm25.remove_item(&item_id);
                delta.removed += 1;
            }
        }

        for (id, fp) in &next_fps {
            let prev_fp = self.meta.item_fingerprints.get(id);
            if prev_fp == Some(fp) {
                delta.unchanged += 1;
                continue;
            }
            if let Some(entry) = entry_by_id.get(id).copied() {
                let prev_cas = self.cas.lookup(entry.book_id.as_str()).cloned();
                if prev_fp.is_some() {
                    self.cas.remove_item(&entry.book_id);
                    delta.updated += 1;
                } else {
                    delta.added += 1;
                }
                let payload = read_entry_payload(entry, "RetrievalEngine::sync_incremental")?;
                let doc_pages = match payload {
                    Some(bytes) => {
                        self.cas.insert_entry(entry, &bytes)?;
                        self.page_index.index_entry(entry, &bytes)?
                    }
                    None => {
                        if let Some(existing) = prev_cas
                            && existing.blake3 == entry.provenance.source_blake3
                        {
                            self.cas.insert_preserved(existing);
                        }
                        self.page_index.index_entry(entry, &[])?
                    }
                };
                self.bm25.index_entry_pages(entry, &doc_pages);
            }
        }

        let valid_items: BTreeSet<String> = next_fps.keys().cloned().collect();
        self.vectors.retain_items(&valid_items);
        self.graph = KnowledgeGraph::build_from_catalog(&entries, &self.page_index);
        self.meta = RetrievalMeta {
            catalog_fingerprint: catalog_fp,
            updated_at_epoch_secs: now_epoch_secs(),
            item_fingerprints: next_fps,
        };
        self.save_all()?;
        Ok(delta)
    }

    pub(super) fn rebuild_with_entries(
        &mut self,
        entries: &[LibraryEntry],
        fingerprint: String,
    ) -> Result<(), LibraryError> {
        let mut cas = CasIndex::default();
        let mut pages = PageIndex::with_config(self.page_index.config)?;
        let mut bm25 = Bm25Index::default();
        let mut valid_items = BTreeSet::new();
        let mut item_fingerprints = BTreeMap::new();

        for entry in entries {
            let id_str = entry.book_id.as_str().to_string();
            valid_items.insert(id_str.clone());
            item_fingerprints.insert(id_str, compute_entry_fingerprint(entry));
            let payload = read_entry_payload(entry, "RetrievalEngine::rebuild_with_entries")?;
            let doc_pages = match payload {
                Some(bytes) => {
                    cas.insert_entry(entry, &bytes)?;
                    pages.index_entry(entry, &bytes)?
                }
                None => {
                    if let Some(existing) = self.cas.lookup(entry.book_id.as_str()).cloned()
                        && existing.blake3 == entry.provenance.source_blake3
                    {
                        cas.insert_preserved(existing);
                    }
                    pages.index_entry(entry, &[])?
                }
            };
            bm25.index_entry_pages(entry, &doc_pages);
        }
        let graph = KnowledgeGraph::build_from_catalog(entries, &pages);
        self.vectors.retain_items(&valid_items);

        self.cas = cas;
        self.page_index = pages;
        self.bm25 = bm25;
        self.graph = graph;
        self.meta = RetrievalMeta {
            catalog_fingerprint: fingerprint,
            updated_at_epoch_secs: now_epoch_secs(),
            item_fingerprints,
        };
        self.save_all()
    }
}

fn read_entry_payload(
    entry: &LibraryEntry,
    context: &str,
) -> Result<Option<Vec<u8>>, LibraryError> {
    crate::io_util::read_optional_bytes_bounded(
        &entry.source_path,
        crate::io_util::MAX_DOCUMENT_READ_BYTES,
        context,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_incremental_and_read_entry_payload_negative_witnesses()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let store = LibraryStore::open(tmp.path().join("lib"))?;
        let mut engine = RetrievalEngine::open_dir(store.root_dir().join("retrieval"))?;

        // Direct read_entry_payload Storage error witness (directory cannot be read as file).
        let seed_file = tmp.path().join("seed.md");
        let seed_bytes = b"# Seed Monograph\n\nBody text for real CAS verification.\n";
        fs::write(&seed_file, seed_bytes)?;
        let mut dir_entry = store.register_file(&seed_file, Some("Dir Witness"), Some("Author"))?;
        let real_id = dir_entry.book_id.as_str().to_string();

        // Sync while file exists: CAS records real file size and real ko_id.
        engine.sync_incremental(&store)?;
        let initial_cas = engine
            .cas
            .lookup(&real_id)
            .cloned()
            .ok_or("expected initial CAS entry")?;
        assert_eq!(initial_cas.size_bytes, seed_bytes.len() as u64);

        // Delete source file and update metadata so sync_incremental re-indexes the entry.
        // CAS must preserve the real ko_id/size_bytes rather than fabricating from title bytes.
        fs::remove_file(&seed_file)?;
        let mut renamed = store
            .list_entries()?
            .into_iter()
            .next()
            .ok_or("missing seeded entry")?;
        renamed.title = "Title Only".to_string();
        store.upsert_entry(renamed)?;
        engine.sync_incremental(&store)?;
        let preserved = engine
            .cas
            .lookup(&real_id)
            .cloned()
            .ok_or("expected preserved CAS entry after source deletion")?;
        assert_eq!(preserved.ko_id, initial_cas.ko_id);
        assert_eq!(preserved.size_bytes, seed_bytes.len() as u64);

        // A brand-new retrieval engine indexing a missing file must NOT fabricate a title-bytes CAS entry.
        let mut fresh_engine = RetrievalEngine::open_dir(tmp.path().join("fresh-retrieval"))?;
        fresh_engine.sync_incremental(&store)?;
        assert!(
            fresh_engine.cas.lookup(&real_id).is_none(),
            "missing source file must not fabricate CAS entry from title bytes"
        );

        dir_entry.source_path = tmp.path().to_path_buf();
        assert!(matches!(
            read_entry_payload(&dir_entry, "test"),
            Err(LibraryError::Storage { .. })
        ));

        // Direct sync_incremental Format error witness (corrupt library.json).
        fs::write(store.root_dir().join("library.json"), "{bad json")?;
        assert!(matches!(
            engine.sync_incremental(&store),
            Err(LibraryError::Format { .. })
        ));
        Ok(())
    }
}
