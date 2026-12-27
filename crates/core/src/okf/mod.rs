//! Google Open Knowledge Format (OKF) documentary bundle (`okf-base.yaml` /
//! `okf-vault.json`) parser, validator, bidirectional catalog sync, `okflint`-clean
//! bundle exporter, and Genesis `schemas/object-classes/okf.schema.json` validator.

mod export;
mod manifest;
mod object_class;
mod scan;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub use export::{
    export_entries_to_okf_bundle, export_entries_with_annotations_to_okf_bundle,
    export_store_to_okf_bundle,
};
pub use manifest::{
    OkfManifest, OkfRootConfig, OkfTypeConfig, OkfVaultBundleRef, OkfVaultManifest,
    load_okf_manifest, load_okf_vault,
};
pub use object_class::{OkfLifecycle, OkfObjectAttributes, OkfObjectKind};
pub(crate) use scan::epoch_to_iso_date;
pub(crate) use scan::slugify_token;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::LibraryError;
use crate::item::{ItemId, LibraryItemInput, MediaFormat};
use crate::lc_taxonomy::classify_lc_section;
use crate::metadata::extract_document_metadata;
use crate::store::{LibraryEntry, LibraryStore};

use scan::{
    check_reserved_index, check_reserved_log, make_root_relative_path, parse_okf_concept,
    walk_bundle_files,
};

/// Maximum concepts scanned per OKF bundle (`2,000`).
const MAX_OKF_CONCEPTS: usize = 2_000;

/// Integrity status of an OKF page's declared `class.okf.content_hash` vs actual body SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OkfHashStatus {
    /// Declared SHA-256 matches actual body bytes (or full file bytes).
    Verified,
    /// Declared SHA-256 disagrees with current file content.
    Mismatch,
    /// Concept frontmatter omits `class.okf.content_hash`.
    Absent,
}

/// Validation diagnostic produced during OKF bundle scanning (`F001`, `F002`, `F101`, `F102`, `F105`, `R001`, `R002`, `W08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfDiagnostic {
    /// OKF / `okflint` rule code (`F001`, `F002`, `F101`, `F102`, `F105`, `R001`, `R002`, `W08`).
    pub code: String,
    /// Severity (`"error"` or `"warning"`).
    pub severity: String,
    /// Bundle-relative file path.
    pub file: String,
    /// Actionable description.
    pub message: String,
}

/// One parsed OKF concept Markdown document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OkfConceptDocument {
    /// Owning bundle identifier.
    pub bundle_id: String,
    /// Stable concept identifier (`class.okf.concept_id`, `id`, or normalized path).
    pub concept_id: String,
    /// Declared OKF frontmatter `type`.
    pub doc_type: String,
    /// Resolved title.
    pub title: String,
    /// Primary authors.
    pub authors: Vec<String>,
    /// Normalized tags.
    pub tags: Vec<String>,
    /// Canonical root-relative path starting with `/` (e.g. `"/concepts/retrieval.md"`).
    pub relative_path: String,
    /// Absolute local filesystem path.
    pub source_path: PathBuf,
    /// Declared `class.okf.content_hash` if present.
    pub declared_content_hash: Option<String>,
    /// Computed lowercase 64-hex SHA-256 over body bytes after frontmatter.
    pub computed_body_sha256: String,
    /// Computed lowercase 64-hex SHA-256 over complete file bytes.
    pub computed_file_sha256: String,
    /// Hash verification status.
    pub hash_status: OkfHashStatus,
    /// Outbound wikilinks (`[[target]]`) and Markdown links (`[label](target)`).
    pub outbound_links: Vec<String>,
    /// Estimated word count.
    pub word_count: usize,
    /// Raw file size in bytes.
    pub file_bytes: u64,
}

/// Complete scan and compliance report over one OKF bundle directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OkfBundleScan {
    /// Bundle identifier slug.
    pub bundle_id: String,
    /// Bundle root directory.
    pub root_dir: PathBuf,
    /// Loaded `okf-base.yaml` manifest (when present).
    pub manifest: Option<OkfManifest>,
    /// Discovered reserved index path.
    pub index_path: Option<PathBuf>,
    /// Discovered reserved log path.
    pub log_path: Option<PathBuf>,
    /// Parsed concept Markdown documents.
    pub concepts: Vec<OkfConceptDocument>,
    /// Non-Markdown bundle assets (PDFs, images, datasets).
    pub assets: Vec<PathBuf>,
    /// Compliance diagnostics.
    pub diagnostics: Vec<OkfDiagnostic>,
}

impl OkfBundleScan {
    /// Return `true` when zero error-severity OKF compliance diagnostics were recorded.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.diagnostics.iter().any(|d| d.severity == "error")
    }
}

/// Result summary of syncing an OKF bundle or vault into [`LibraryStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfSyncReport {
    /// Bundle identifier.
    pub bundle_id: String,
    /// Number of OKF concepts indexed into the catalog.
    pub concepts_indexed: usize,
    /// Number of non-Markdown assets indexed.
    pub assets_indexed: usize,
    /// Number of concepts whose SHA-256 content hash matched.
    pub verified_hashes: usize,
    /// Number of error diagnostics detected during scan.
    pub error_count: usize,
    /// True when the bundle was newly saved into `sync.json`.
    pub source_registered: bool,
}

/// Result summary of exporting a [`LibraryStore`] to a valid Google OKF bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfExportReport {
    /// Output bundle directory.
    pub output_dir: PathBuf,
    /// Path to generated `okf-base.yaml`.
    pub manifest_path: PathBuf,
    /// Path to generated `INDEX.md`.
    pub index_path: PathBuf,
    /// Path to generated `LOG.md`.
    pub log_path: PathBuf,
    /// Number of concept files written.
    pub concepts_written: usize,
}

/// Return `true` when `dir` contains an `okf-base.yaml` bundle manifest or `okf-vault.json`.
#[must_use]
pub fn is_okf_bundle_dir(dir: &Path) -> bool {
    dir.is_dir() && (dir.join("okf-base.yaml").is_file() || dir.join("okf-vault.json").is_file())
}

/// Scan and validate an OKF bundle directory (`okf-base.yaml` optional but recommended).
pub fn scan_okf_bundle(dir: &Path) -> Result<OkfBundleScan, LibraryError> {
    if !dir.is_dir() {
        return Err(LibraryError::InvalidInput {
            context: "scan_okf_bundle".to_string(),
            reason: format!("not a directory: {}", dir.display()),
        });
    }
    let canonical_root = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let manifest_path = canonical_root.join("okf-base.yaml");
    let manifest = if manifest_path.is_file() {
        Some(load_okf_manifest(&manifest_path)?)
    } else {
        None
    };

    let bundle_id = manifest
        .as_ref()
        .map(|m| slugify_token(&m.base_name))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            canonical_root
                .file_name()
                .and_then(|n| n.to_str())
                .map(slugify_token)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "okf-bundle".to_string());

    let reserved_index = manifest
        .as_ref()
        .map_or_else(|| "index.md".to_string(), |m| m.reserved_index.clone());
    let reserved_log = manifest
        .as_ref()
        .map_or_else(|| "log.md".to_string(), |m| m.reserved_log.clone());

    let roots: Vec<OkfRootConfig> = manifest.as_ref().map_or_else(
        || {
            vec![OkfRootConfig {
                path: canonical_root.clone(),
                exclude_patterns: Vec::new(),
            }]
        },
        |m| m.roots.clone(),
    );

    let mut index_path: Option<PathBuf> = None;
    let mut log_path: Option<PathBuf> = None;
    let mut concepts = Vec::new();
    let mut assets = Vec::new();
    let mut diagnostics = Vec::new();
    let mut seen_files = BTreeSet::new();

    for root_cfg in &roots {
        let root_canon = fs::canonicalize(&root_cfg.path).unwrap_or_else(|_| root_cfg.path.clone());
        if !root_canon.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        walk_bundle_files(&root_canon, &root_cfg.exclude_patterns, 0, &mut files);
        files.sort();

        for file_path in files {
            if concepts.len() >= MAX_OKF_CONCEPTS {
                break;
            }
            if !seen_files.insert(file_path.clone()) {
                continue;
            }
            let file_name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name == "okf-base.yaml" || file_name == "okf-vault.json" {
                continue;
            }
            let rel_path = make_root_relative_path(&root_canon, &file_path);
            let is_root_file = file_path.parent() == Some(root_canon.as_path());

            let ext = file_path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if !matches!(ext.as_deref(), Some("md" | "markdown")) {
                assets.push(file_path);
                continue;
            }

            let Ok(raw) = fs::read_to_string(&file_path) else {
                continue;
            };
            if file_name == reserved_index {
                if index_path.is_none() {
                    index_path = Some(file_path.clone());
                }
                check_reserved_index(&rel_path, &raw, is_root_file, &mut diagnostics);
                continue;
            }
            if file_name == reserved_log {
                if log_path.is_none() {
                    log_path = Some(file_path.clone());
                }
                check_reserved_log(&rel_path, &raw, &mut diagnostics);
                continue;
            }

            let concept = parse_okf_concept(
                &bundle_id,
                &rel_path,
                &file_path,
                &raw,
                manifest.as_ref(),
                &mut diagnostics,
            );
            concepts.push(concept);
        }
    }

    Ok(OkfBundleScan {
        bundle_id,
        root_dir: canonical_root,
        manifest,
        index_path,
        log_path,
        concepts,
        assets,
        diagnostics,
    })
}

/// Sync an OKF bundle (or multi-bundle `okf-vault.json`) into [`LibraryStore`], retaining
/// all digital-publishing metadata, cryptographic hashes, and OKF extensions.
pub fn sync_okf_bundle_into_store(
    store: &LibraryStore,
    dir: &Path,
    register_source: bool,
) -> Result<OkfSyncReport, LibraryError> {
    let vault_file = dir.join("okf-vault.json");
    if vault_file.is_file() {
        let vault = load_okf_vault(&vault_file)?;
        let mut total_concepts = 0usize;
        let mut total_assets = 0usize;
        let mut total_verified = 0usize;
        let mut total_errors = 0usize;
        for b in &vault.bundles {
            let sub = sync_single_okf_bundle(store, &b.path, false)?;
            total_concepts += sub.concepts_indexed;
            total_assets += sub.assets_indexed;
            total_verified += sub.verified_hashes;
            total_errors += sub.error_count;
        }
        let source_registered = if register_source {
            store.register_okf_bundle(dir, Some(vault_file))?
        } else {
            false
        };
        return Ok(OkfSyncReport {
            bundle_id: slugify_token(&vault.name),
            concepts_indexed: total_concepts,
            assets_indexed: total_assets,
            verified_hashes: total_verified,
            error_count: total_errors,
            source_registered,
        });
    }
    sync_single_okf_bundle(store, dir, register_source)
}

fn sync_single_okf_bundle(
    store: &LibraryStore,
    dir: &Path,
    register_source: bool,
) -> Result<OkfSyncReport, LibraryError> {
    let scan = scan_okf_bundle(dir)?;
    let mut concepts_indexed = 0usize;
    let mut verified_hashes = 0usize;

    for concept in &scan.concepts {
        let Ok(bytes) = fs::read(&concept.source_path) else {
            continue;
        };
        let extracted =
            extract_document_metadata(&bytes, &concept.source_path, MediaFormat::Okf, "okf-bundle");
        let (lc_sec, default_call, _) = classify_lc_section(&scan.bundle_id, &concept.title, None);
        let lc_section = extracted.lc_section.unwrap_or_else(|| lc_sec.to_string());
        let call_number = extracted
            .call_number
            .unwrap_or_else(|| default_call.clone());

        let mut tags = concept.tags.clone();
        for t in extracted.tags {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
        }
        if !tags.iter().any(|t| t.eq_ignore_ascii_case("okf")) {
            tags.push("okf".to_string());
        }
        let type_tag = format!("okf-type:{}", concept.doc_type);
        if !concept.doc_type.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(&type_tag)) {
            tags.push(type_tag);
        }

        let input = LibraryItemInput {
            item_id: ItemId::from_bytes(&bytes),
            title: concept.title.clone(),
            authors: if concept.authors.is_empty() {
                extracted.authors
            } else {
                concept.authors.clone()
            },
            language: extracted.publishing.language.clone(),
            source_format: MediaFormat::Okf,
            source_path: concept.source_path.clone(),
            file_size_bytes: concept.file_bytes,
            word_count: concept.word_count,
            section_count: 1,
            tags,
            collections: vec![format!("okf:{}", scan.bundle_id)],
            lc_section: Some(lc_section),
            call_number: Some(call_number),
            source_origin: Some("okf-bundle".to_string()),
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: extracted.publishing,
            provenance: extracted.provenance,
        };
        let mut entry = LibraryEntry::from_input(input);
        entry.extensions.insert(
            "okf".to_string(),
            json!({
                "bundle_id": concept.bundle_id,
                "concept_id": concept.concept_id,
                "type": concept.doc_type,
                "path": concept.relative_path,
                "body_sha256": concept.computed_body_sha256,
                "file_sha256": concept.computed_file_sha256,
                "hash_status": concept.hash_status,
                "outbound_links": concept.outbound_links,
            }),
        );
        store.upsert_entry(entry)?;
        concepts_indexed += 1;
        if concept.hash_status == OkfHashStatus::Verified {
            verified_hashes += 1;
        }
    }

    let mut assets_indexed = 0usize;
    for asset_path in &scan.assets {
        if let Ok(mut entry) = store.register_file(asset_path, None, None) {
            entry.source_origin = Some("okf-bundle".to_string());
            let col = format!("okf:{}", scan.bundle_id);
            if !entry.collections.iter().any(|c| c == &col) {
                entry.collections.push(col);
            }
            let rel_path = make_root_relative_path(&scan.root_dir, asset_path);
            entry.extensions.insert(
                "okf".to_string(),
                json!({
                    "kind": "asset",
                    "bundle_id": scan.bundle_id,
                    "path": rel_path,
                }),
            );
            store.upsert_entry(entry)?;
            assets_indexed += 1;
        }
    }

    let manifest_opt = {
        let p = scan.root_dir.join("okf-base.yaml");
        if p.is_file() { Some(p) } else { None }
    };
    let source_registered = if register_source {
        store.register_okf_bundle(&scan.root_dir, manifest_opt)?
    } else {
        false
    };
    let error_count = scan
        .diagnostics
        .iter()
        .filter(|d| d.severity == "error")
        .count();

    Ok(OkfSyncReport {
        bundle_id: scan.bundle_id,
        concepts_indexed,
        assets_indexed,
        verified_hashes,
        error_count,
        source_registered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_single_okf_bundle_rejects_missing_dir() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let store = LibraryStore::open(tmp.path().join("lib"))?;
        assert!(sync_single_okf_bundle(&store, &tmp.path().join("missing"), false).is_err());
        Ok(())
    }
}
