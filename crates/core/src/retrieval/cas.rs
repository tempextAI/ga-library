//! Content-Addressed Storage (CAS) BLAKE3/SHA-256 index, deduplication ledger,
//! and byte-level integrity verification for `ga-library-core`.

use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::frontmatter::sha256_hex;
use crate::item::ItemId;
use crate::osm_edge::derive_ko_id;
use crate::store::LibraryEntry;

/// Content-addressed record linking cryptographic digests to a cataloged item and its source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasEntry {
    /// Canonical catalog item identifier (`blake3:<hex64>`).
    pub item_id: ItemId,
    /// Lowercase 64-character hex BLAKE3 digest of raw source bytes.
    pub blake3: String,
    /// Lowercase 64-character hex SHA-256 digest of raw source bytes.
    pub sha256: String,
    /// Deterministic KO v6.0 identifier (`ko:<type>:<hex16>:<hex16>`).
    pub ko_id: String,
    /// Exact payload size in bytes.
    pub size_bytes: u64,
    /// Canonical source path on local storage.
    pub source_path: PathBuf,
    /// Human title of the item.
    pub title: String,
    /// IANA media type.
    pub media_type: String,
}

/// Cryptographic integrity verification status for one CAS-addressed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CasIntegrityStatus {
    /// On-disk bytes match the recorded BLAKE3 and SHA-256 digests.
    Verified,
    /// On-disk bytes exist but no longer match the recorded BLAKE3 digest.
    DigestMismatch {
        /// Recorded BLAKE3 digest.
        expected_blake3: String,
        /// Freshly computed BLAKE3 digest from disk.
        actual_blake3: String,
    },
    /// Source file is no longer present at its recorded path.
    MissingSource,
}

/// Per-item verification receipt emitted by [`CasIndex::verify_item`] and [`CasIndex::verify_all`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasVerifyReport {
    /// Item identifier checked.
    pub item_id: ItemId,
    /// Recorded source path.
    pub source_path: PathBuf,
    /// Recorded BLAKE3 digest.
    pub expected_blake3: String,
    /// Computed BLAKE3 digest when source bytes could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_blake3: Option<String>,
    /// Verification outcome.
    pub status: CasIntegrityStatus,
}

/// Persistent Content-Addressed Storage lookup and deduplication index (`retrieval/cas.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasIndex {
    /// Primary map keyed by 64-hex lowercase BLAKE3 digest.
    #[serde(default)]
    pub by_blake3: BTreeMap<String, CasEntry>,
    /// Secondary lookup map from 64-hex SHA-256 to 64-hex BLAKE3.
    #[serde(default)]
    pub by_sha256: BTreeMap<String, String>,
    /// Secondary lookup map from `ItemId` wire string (`blake3:...`) to 64-hex BLAKE3.
    #[serde(default)]
    pub by_item_id: BTreeMap<String, String>,
    /// Additional filesystem paths observed with identical BLAKE3 content bytes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub duplicate_paths: BTreeMap<String, Vec<PathBuf>>,
}

impl CasIndex {
    /// Index one [`LibraryEntry`] and its raw bytes into the CAS lookup table.
    pub fn insert_entry(
        &mut self,
        entry: &LibraryEntry,
        payload_bytes: &[u8],
    ) -> Result<CasEntry, LibraryError> {
        let blake3_hex = if is_hex64(&entry.provenance.source_blake3) {
            entry.provenance.source_blake3.clone()
        } else {
            blake3::hash(payload_bytes).to_hex().to_string()
        };
        let sha256 = if is_hex64(&entry.provenance.source_sha256) {
            entry.provenance.source_sha256.clone()
        } else {
            sha256_hex(payload_bytes)
        };
        let ko_id = derive_ko_id("doc", payload_bytes)?;
        let record = CasEntry {
            item_id: entry.book_id.clone(),
            blake3: blake3_hex.clone(),
            sha256: sha256.clone(),
            ko_id,
            size_bytes: payload_bytes.len() as u64,
            source_path: entry.source_path.clone(),
            title: entry.title.clone(),
            media_type: entry.source_format.mime_type().to_string(),
        };

        if let Some(existing) = self.by_blake3.get(&blake3_hex) {
            if existing.source_path != entry.source_path {
                let dups = self.duplicate_paths.entry(blake3_hex.clone()).or_default();
                if !dups.contains(&entry.source_path) {
                    dups.push(entry.source_path.clone());
                }
            }
            return Ok(existing.clone());
        }
        self.by_sha256.insert(sha256, blake3_hex.clone());
        self.by_item_id
            .insert(entry.book_id.as_str().to_string(), blake3_hex.clone());
        self.by_blake3.insert(blake3_hex, record.clone());
        Ok(record)
    }

    /// Re-insert a previously verified [`CasEntry`] when a catalog item's source
    /// file is temporarily absent on disk, avoiding fabricated hashes from title bytes.
    pub(crate) fn insert_preserved(&mut self, record: CasEntry) {
        let blake3_hex = record.blake3.clone();
        self.by_sha256
            .insert(record.sha256.clone(), blake3_hex.clone());
        self.by_item_id
            .insert(record.item_id.as_str().to_string(), blake3_hex.clone());
        self.by_blake3.entry(blake3_hex).or_insert(record);
    }

    /// Remove an indexed catalog item from the CAS lookup maps.
    pub fn remove_item(&mut self, item_id: &ItemId) {
        let Some(blake3_hex) = self.by_item_id.remove(item_id.as_str()) else {
            return;
        };
        let still_referenced = self.by_item_id.values().any(|b| b == &blake3_hex);
        if !still_referenced {
            if let Some(removed) = self.by_blake3.remove(&blake3_hex) {
                self.by_sha256.remove(&removed.sha256);
            }
            self.duplicate_paths.remove(&blake3_hex);
        }
    }

    /// Look up a CAS entry by `blake3:<hex>`, `sha256:<hex>`, full 64-hex digest,
    /// `ItemId`, or an unambiguous hex prefix of at least 8 characters.
    #[must_use]
    pub fn lookup(&self, query: &str) -> Option<&CasEntry> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(b3) = self.by_item_id.get(trimmed) {
            return self.by_blake3.get(b3);
        }
        let lower = trimmed.to_ascii_lowercase();
        let bare = lower
            .strip_prefix("blake3:")
            .or_else(|| lower.strip_prefix("sha256:"))
            .unwrap_or(lower.as_str());

        if let Some(hit) = self.by_blake3.get(bare) {
            return Some(hit);
        }
        if let Some(b3) = self.by_sha256.get(bare) {
            return self.by_blake3.get(b3);
        }
        if bare.len() >= 8 && bare.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut b3_matches = self
                .by_blake3
                .iter()
                .filter(|(k, _)| k.starts_with(bare))
                .map(|(_, v)| v);
            if let Some(first) = b3_matches.next()
                && b3_matches.next().is_none()
            {
                return Some(first);
            }
            let mut sha_matches = self
                .by_sha256
                .iter()
                .filter(|(k, _)| k.starts_with(bare))
                .filter_map(|(_, b3)| self.by_blake3.get(b3));
            if let Some(first) = sha_matches.next()
                && sha_matches.next().is_none()
            {
                return Some(first);
            }
        }
        None
    }

    /// Verify on-disk byte integrity for one CAS-addressed item (`item_id` or digest).
    pub fn verify_item(&self, item_or_hash: &str) -> Result<CasVerifyReport, LibraryError> {
        let entry = self
            .lookup(item_or_hash)
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "CasIndex::verify_item".to_string(),
                reason: format!("CAS entry '{item_or_hash}' not found"),
            })?;
        verify_cas_entry(entry)
    }

    /// Verify on-disk byte integrity across every recorded CAS item.
    pub fn verify_all(&self) -> Result<Vec<CasVerifyReport>, LibraryError> {
        let mut reports = Vec::with_capacity(self.by_blake3.len());
        for entry in self.by_blake3.values() {
            reports.push(verify_cas_entry(entry)?);
        }
        Ok(reports)
    }

    /// Total unique content-addressed blobs indexed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_blake3.len()
    }

    /// Return `true` when no CAS entries are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_blake3.is_empty()
    }
}

/// Return `true` when `query` looks like a direct CAS digest or `blake3:`/`sha256:` URI.
#[must_use]
pub fn looks_like_cas_query(query: &str) -> bool {
    let lower = query.trim().to_ascii_lowercase();
    if lower.starts_with("blake3:") || lower.starts_with("sha256:") {
        return true;
    }
    lower.len() == 64 && lower.bytes().all(|b| b.is_ascii_hexdigit())
}

fn verify_cas_entry(entry: &CasEntry) -> Result<CasVerifyReport, LibraryError> {
    let Some(actual_blake3) = crate::io_util::blake3_optional_file_streaming(
        &entry.source_path,
        "CasIndex::verify_item",
    )?
    else {
        return Ok(CasVerifyReport {
            item_id: entry.item_id.clone(),
            source_path: entry.source_path.clone(),
            expected_blake3: entry.blake3.clone(),
            actual_blake3: None,
            status: CasIntegrityStatus::MissingSource,
        });
    };
    let status = if actual_blake3 == entry.blake3 {
        CasIntegrityStatus::Verified
    } else {
        CasIntegrityStatus::DigestMismatch {
            expected_blake3: entry.blake3.clone(),
            actual_blake3: actual_blake3.clone(),
        }
    };
    Ok(CasVerifyReport {
        item_id: entry.item_id.clone(),
        source_path: entry.source_path.clone(),
        expected_blake3: entry.blake3.clone(),
        actual_blake3: Some(actual_blake3),
        status,
    })
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LibraryStore;

    #[test]
    fn cas_index_lookup_dedup_and_tamper_detection_work() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let store = LibraryStore::open(dir.path().join("lib"))?;
        let f1 = dir.path().join("doc1.md");
        let f2 = dir.path().join("doc2.md");
        let payload = b"# CAS Integrity\n\nImmutable content-addressed document.\n";
        fs::write(&f1, payload)?;
        fs::write(&f2, payload)?;

        let e1 = store.register_file(&f1, Some("Doc One"), Some("Ada"))?;
        let mut e2 = e1.clone();
        e2.source_path = f2.clone();

        let mut cas = CasIndex::default();
        assert!(cas.is_empty());
        let rec = cas.insert_entry(&e1, payload)?;
        cas.insert_entry(&e2, payload)?;
        assert_eq!(cas.len(), 1);
        assert_eq!(cas.duplicate_paths.get(&rec.blake3).map(Vec::len), Some(1));

        assert!(looks_like_cas_query(&format!("blake3:{}", rec.blake3)));
        assert!(looks_like_cas_query(&rec.sha256));
        assert!(!looks_like_cas_query("rust ownership"));

        // Exact BLAKE3, SHA-256, ItemId, and >=8-char prefix lookups.
        assert_eq!(cas.lookup(e1.book_id.as_str()), Some(&rec));
        assert_eq!(cas.lookup(&rec.blake3), Some(&rec));
        assert_eq!(cas.lookup(&format!("sha256:{}", rec.sha256)), Some(&rec));
        assert_eq!(cas.lookup(&rec.blake3[..12]), Some(&rec));
        assert_eq!(cas.lookup(&rec.sha256[..12]), Some(&rec));
        assert!(cas.lookup("").is_none());
        assert!(cas.lookup("nonexistent").is_none());

        // Intact verification.
        let ok_rep = cas.verify_item(&rec.blake3)?;
        assert_eq!(ok_rep.status, CasIntegrityStatus::Verified);
        assert_eq!(cas.verify_all()?.len(), 1);

        // Tamper detection.
        fs::write(&f1, b"tampered content")?;
        let bad_rep = cas.verify_item(e1.book_id.as_str())?;
        assert!(matches!(
            bad_rep.status,
            CasIntegrityStatus::DigestMismatch { .. }
        ));

        // Missing source detection.
        fs::remove_file(&f1)?;
        let missing_rep = cas.verify_item(&rec.blake3)?;
        assert_eq!(missing_rep.status, CasIntegrityStatus::MissingSource);

        // Negative witnesses: unknown item + unreadable directory source (EISDIR -> Storage).
        assert!(matches!(
            cas.verify_item("blake3:deadbeef"),
            Err(LibraryError::InvalidInput { .. })
        ));
        let mut dir_entry = rec.clone();
        dir_entry.source_path = dir.path().to_path_buf();
        assert!(matches!(
            verify_cas_entry(&dir_entry),
            Err(LibraryError::Storage { .. })
        ));
        let mut bad_cas = CasIndex::default();
        bad_cas.by_blake3.insert(rec.blake3.clone(), dir_entry);
        assert!(matches!(
            bad_cas.verify_all(),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
