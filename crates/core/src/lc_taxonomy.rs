//! Zero-coupling read-only Library of Congress (`A`/`H`/`Q`/`T`/`Z`) taxonomy
//! and external document-archive bridge.
//!
//! Strictly obeys downward layering and configuration-driven interoperability:
//! `ga-library-core` reads only user-configured local paths (via environment
//! variables `GA_LIBRARY_LC_TAXONOMY_PATH` / `GA_LIBRARY_LC_LIBRARY_ROOTS`,
//! with `GA_READER_LC_*` compatibility fallback, or user sync settings) and
//! bounded local files, with zero hardcoded host paths or proprietary crate coupling.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::SUPPORTED_ITEM_EXTENSIONS;

/// Expected schema version for an external `library-taxonomy.json` store.
pub const LC_TAXONOMY_VERSION: u8 = 1;

/// Maximum taxonomy file size accepted (`4 MiB`).
const MAX_TAXONOMY_BYTES: u64 = 4 * 1024 * 1024;

/// Maximum number of discovered archive documents per scan.
const MAX_DISCOVERED_LC_DOCS: usize = 128;

/// Maximum directory recursion depth when scanning configured archive roots.
const MAX_LC_SCAN_DEPTH: usize = 7;

/// One canonical Library of Congress department used across the Curated Salon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LocSectionInfo {
    /// Library of Congress main class letter (`A`, `H`, `Q`, `T`, `Z`).
    pub code: &'static str,
    /// Shelf call-number prefix (`A10`, `H20`, `Q40`, `T10`, `Z30`).
    pub call_prefix: &'static str,
    /// Concise tab label for the Curated Salon Bookshelf.
    pub short_label: &'static str,
    /// Full Library of Congress department heading.
    pub name: &'static str,
}

/// Canonical five-department Library of Congress hierarchy.
pub const CANONICAL_LOC_SECTIONS: [LocSectionInfo; 5] = [
    LocSectionInfo {
        code: "A",
        call_prefix: "A10",
        short_label: "A · Desk",
        name: "General Works & Daily Desk",
    },
    LocSectionInfo {
        code: "H",
        call_prefix: "H20",
        short_label: "H · People",
        name: "People, Markets & Correspondence",
    },
    LocSectionInfo {
        code: "Q",
        call_prefix: "Q40",
        short_label: "Q · Science",
        name: "Systems, Science & Operations",
    },
    LocSectionInfo {
        code: "T",
        call_prefix: "T10",
        short_label: "T · Tech",
        name: "Engineering, Architecture & Projects",
    },
    LocSectionInfo {
        code: "Z",
        call_prefix: "Z30",
        short_label: "Z · Ref",
        name: "Knowledge, Skills & Reference",
    },
];

/// Return `true` when `code` matches one of the five canonical LC section letters.
#[must_use]
pub fn is_valid_lc_section(code: &str) -> bool {
    let trimmed = code.trim();
    CANONICAL_LOC_SECTIONS
        .iter()
        .any(|sec| sec.code.eq_ignore_ascii_case(trimmed))
}

/// Normalize a valid LC section letter to uppercase (`"A"`, `"H"`, `"Q"`, `"T"`, `"Z"`).
#[must_use]
pub fn normalize_lc_section(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    CANONICAL_LOC_SECTIONS
        .iter()
        .find(|sec| sec.code.eq_ignore_ascii_case(trimmed))
        .map(|sec| sec.code)
}

/// Return the default shelf call-number prefix for an LC section letter.
#[must_use]
pub fn lc_call_prefix(code: &str) -> &'static str {
    CANONICAL_LOC_SECTIONS
        .iter()
        .find(|sec| sec.code.eq_ignore_ascii_case(code.trim()))
        .map_or("A10", |sec| sec.call_prefix)
}

/// User-created custom collection record inside `library-taxonomy.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LcCustomCollection {
    /// Stable collection identifier.
    pub id: String,
    /// Human-readable shelf title.
    pub title: String,
    /// Optional description.
    #[serde(default)]
    pub description: String,
    /// Library of Congress section code (`A`, `H`, `Q`, `T`, `Z`).
    #[serde(default)]
    pub section_code: String,
}

/// User-created nested folder inside an external LC collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LcLibraryFolder {
    /// Stable folder identifier.
    pub id: String,
    /// Parent collection identifier.
    pub collection_id: String,
    /// Library of Congress section code (`A`, `H`, `Q`, `T`, `Z`).
    pub section_code: String,
    /// Folder display title.
    pub title: String,
    /// Shelf call number (for example `"T10.1"`).
    pub call_number: String,
}

/// Filing record placing one item into an external LC collection/folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LcLibraryFiling {
    /// Stable item key (for example `"architect::report.md"`).
    pub item_key: String,
    /// Destination collection ID.
    pub collection_id: String,
    /// Optional destination folder ID.
    #[serde(default)]
    pub folder_id: Option<String>,
}

/// Read-only view of a user-configured `library-taxonomy.json` store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LcTaxonomyStore {
    /// On-disk schema version (must be `1`).
    pub version: u8,
    /// Custom collections.
    #[serde(default)]
    pub custom_collections: Vec<LcCustomCollection>,
    /// Nested folders with LC call numbers.
    #[serde(default)]
    pub folders: Vec<LcLibraryFolder>,
    /// Explicit LC section overrides keyed by `collection:<id>` or `item:<key>`.
    #[serde(default)]
    pub section_overrides: BTreeMap<String, String>,
    /// Explicit item-to-collection/folder filings.
    #[serde(default)]
    pub filings: Vec<LcLibraryFiling>,
}

impl Default for LcTaxonomyStore {
    fn default() -> Self {
        Self {
            version: LC_TAXONOMY_VERSION,
            custom_collections: Vec::new(),
            folders: Vec::new(),
            section_overrides: BTreeMap::new(),
            filings: Vec::new(),
        }
    }
}

/// One discovered archive document enriched with Library of Congress taxonomy metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LcDiscoveredDoc {
    /// Local path to the readable Markdown, HTML, PDF, or EPUB document.
    pub path: PathBuf,
    /// Originating folder, workspace, or source label (for example `"architecture"`).
    pub source_group: String,
    /// Resolved Library of Congress section code (`"A"`, `"H"`, `"Q"`, `"T"`, or `"Z"`).
    pub lc_section: String,
    /// Resolved shelf call number (for example `"T10.1"` or `"Q40"`).
    pub call_number: String,
    /// Optional resolved collection display title.
    pub collection: Option<String>,
    /// Derived filter tags (for example `["lc-archive", "lc-t", "architecture"]`).
    pub tags: Vec<String>,
}

/// Resolve the user-configured LC taxonomy file path from `GA_LIBRARY_LC_TAXONOMY_PATH`
/// (with `GA_READER_LC_TAXONOMY_PATH` fallback; either a direct `.json` file path or a
/// directory containing `library-taxonomy.json`).
#[must_use]
pub fn configured_lc_taxonomy_path() -> Option<PathBuf> {
    let raw = std::env::var("GA_LIBRARY_LC_TAXONOMY_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("GA_READER_LC_TAXONOMY_PATH").ok())?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    if path.is_dir() {
        Some(path.join("library-taxonomy.json"))
    } else {
        Some(path)
    }
}

/// Resolve user-configured external LC library directories from `GA_LIBRARY_LC_LIBRARY_ROOTS`
/// (with `GA_READER_LC_LIBRARY_ROOTS` fallback; `:`-separated on Unix, `;`-separated on Windows).
#[must_use]
pub fn configured_lc_document_roots() -> Vec<PathBuf> {
    let raw = match std::env::var("GA_LIBRARY_LC_LIBRARY_ROOTS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("GA_READER_LC_LIBRARY_ROOTS").ok())
    {
        Some(v) => v,
        None => return Vec::new(),
    };
    let sep = if cfg!(windows) { ';' } else { ':' };
    raw.split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

/// Read and validate an external `library-taxonomy.json` file.
///
/// Returns `Ok(None)` when the file does not exist; fails closed on oversized,
/// symlinked, unsupported-version, or corrupt JSON files.
pub fn load_lc_taxonomy(path: &Path) -> Result<Option<LcTaxonomyStore>, LibraryError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(LibraryError::Format {
                context: "load_lc_taxonomy".to_string(),
                reason: format!("cannot stat LC taxonomy {}: {err}", path.display()),
            });
        }
    };
    if meta.file_type().is_symlink() {
        return Err(LibraryError::Format {
            context: "load_lc_taxonomy".to_string(),
            reason: format!("refusing symlinked LC taxonomy {}", path.display()),
        });
    }
    if meta.len() > MAX_TAXONOMY_BYTES {
        return Err(LibraryError::Format {
            context: "load_lc_taxonomy".to_string(),
            reason: format!("LC taxonomy exceeds {MAX_TAXONOMY_BYTES} bytes"),
        });
    }
    let raw = fs::read_to_string(path).map_err(|err| LibraryError::Format {
        context: "load_lc_taxonomy".to_string(),
        reason: format!("cannot read LC taxonomy {}: {err}", path.display()),
    })?;
    let store: LcTaxonomyStore =
        serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
            context: "load_lc_taxonomy".to_string(),
            reason: format!("corrupt LC taxonomy {}: {err}", path.display()),
        })?;
    if store.version != LC_TAXONOMY_VERSION {
        return Err(LibraryError::Format {
            context: "load_lc_taxonomy".to_string(),
            reason: format!(
                "unsupported LC taxonomy version {} (expected {LC_TAXONOMY_VERSION})",
                store.version
            ),
        });
    }
    Ok(Some(store))
}

/// Discover readable documents under `roots` and classify each document into its
/// Library of Congress department and call number using `taxonomy`.
#[must_use]
pub fn discover_lc_docs_in_roots(
    roots: &[PathBuf],
    taxonomy: Option<&LcTaxonomyStore>,
) -> Vec<LcDiscoveredDoc> {
    let mut files = Vec::new();
    let mut seen_paths = BTreeSet::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        collect_lc_docs_recursive(root, 0, &mut seen_paths, &mut files);
        if files.len() >= MAX_DISCOVERED_LC_DOCS {
            break;
        }
    }

    files.sort();
    files
        .into_iter()
        .take(MAX_DISCOVERED_LC_DOCS)
        .map(|path| enrich_lc_doc(path, taxonomy))
        .collect()
}

/// Resolve `(lc_section, call_number, collection_title)` for one document using
/// taxonomy overrides, filings, and domain heuristics.
#[must_use]
pub fn classify_lc_section(
    source_group: &str,
    file_name: &str,
    taxonomy: Option<&LcTaxonomyStore>,
) -> (&'static str, String, Option<String>) {
    let item_key = format!("{source_group}::{file_name}");
    if let Some(tax) = taxonomy {
        if let Some(sec) = tax
            .section_overrides
            .get(&format!("item:{item_key}"))
            .or_else(|| {
                tax.section_overrides
                    .get(&format!("collection:agent:{source_group}"))
            })
            .or_else(|| {
                tax.section_overrides
                    .get(&format!("collection:{source_group}"))
            })
            .and_then(|raw| normalize_lc_section(raw))
        {
            return (sec, lc_call_prefix(sec).to_string(), None);
        }

        if let Some(filing) = tax
            .filings
            .iter()
            .find(|f| f.item_key == item_key || f.item_key == file_name)
        {
            let folder_match = filing
                .folder_id
                .as_deref()
                .and_then(|fid| tax.folders.iter().find(|fl| fl.id == fid));
            let col_match = tax
                .custom_collections
                .iter()
                .find(|c| c.id == filing.collection_id);
            let sec = folder_match
                .and_then(|fl| normalize_lc_section(&fl.section_code))
                .or_else(|| col_match.and_then(|c| normalize_lc_section(&c.section_code)))
                .unwrap_or_else(|| heuristic_lc_section(source_group, file_name));
            let call = folder_match.map_or_else(
                || lc_call_prefix(sec).to_string(),
                |fl| fl.call_number.clone(),
            );
            let col_title = col_match.map(|c| c.title.clone());
            return (sec, call, col_title);
        }
    }
    let sec = heuristic_lc_section(source_group, file_name);
    (sec, lc_call_prefix(sec).to_string(), None)
}

fn heuristic_lc_section(source_group: &str, file_name: &str) -> &'static str {
    let joined = format!("{source_group} {file_name}").to_ascii_lowercase();
    if joined.contains("skill")
        || joined.contains("wiki")
        || joined.contains("reference")
        || joined.contains("catalog")
        || joined.contains("library")
    {
        "Z"
    } else if joined.contains("arch")
        || joined.contains("spec")
        || joined.contains("prd")
        || joined.contains("coder")
        || joined.contains("repo")
        || joined.contains("rust")
        || joined.contains("design")
    {
        "T"
    } else if joined.contains("doctor")
        || joined.contains("disk")
        || joined.contains("audit")
        || joined.contains("health")
        || joined.contains("monitor")
        || joined.contains("ops")
        || joined.contains("science")
    {
        "Q"
    } else if joined.contains("people")
        || joined.contains("market")
        || joined.contains("mail")
        || joined.contains("journal")
        || joined.contains("reply")
    {
        "H"
    } else {
        "A"
    }
}

fn enrich_lc_doc(path: PathBuf, taxonomy: Option<&LcTaxonomyStore>) -> LcDiscoveredDoc {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.md")
        .to_string();
    let source_group = infer_source_group(&path);
    let (sec, call_number, collection) = classify_lc_section(&source_group, &file_name, taxonomy);
    let mut tags = vec![
        "lc-archive".to_string(),
        format!("lc-{}", sec.to_ascii_lowercase()),
    ];
    if !source_group.is_empty() && source_group != "lc-archive" {
        tags.push(source_group.clone());
    }
    LcDiscoveredDoc {
        path,
        source_group,
        lc_section: sec.to_string(),
        call_number,
        collection,
        tags,
    }
}

fn infer_source_group(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
        .collect();
    for (idx, seg) in parts.iter().enumerate() {
        if (seg == "engines" || seg == "Agents" || seg == "shared" || seg == "collections")
            && let Some(next) = parts.get(idx + 1)
            && !next.is_empty()
        {
            return next.clone();
        }
    }
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map_or_else(|| "lc-archive".to_string(), str::to_owned)
}

fn collect_lc_docs_recursive(
    dir: &Path,
    depth: usize,
    seen: &mut BTreeSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_LC_SCAN_DEPTH || out.len() >= MAX_DISCOVERED_LC_DOCS {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_DISCOVERED_LC_DOCS {
            break;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_ignored_archive_dir(name) {
                continue;
            }
            collect_lc_docs_recursive(&path, depth + 1, seen, out);
        } else if meta.is_file() && is_readable_archive_doc(&path) && seen.insert(path.clone()) {
            out.push(path);
        }
    }
}

fn is_ignored_archive_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "sessions"
                | "trace"
                | "runtime-auth"
                | "runtimes"
                | "home"
                | "policy-cache"
                | "lifecycle-locks"
        )
}

fn is_ignored_archive_file(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "index.md"
                | "SUMMARY.md"
                | "log.md"
                | "SOUL.md"
                | "AGENTS.md"
                | "MEMORY.md"
                | "HEARTBEAT.md"
                | "BOOTSTRAP.md"
                | "IDENTITY.md"
                | "USER.md"
                | "TOOLS.md"
                | "CLAUDE.md"
                | "README.md"
        )
}

fn is_readable_archive_doc(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_ignored_archive_file(file_name) {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    if !SUPPORTED_ITEM_EXTENSIONS.contains(&ext_lower.as_str()) {
        return false;
    }
    let in_report_tree = path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s == "reports" || s == "outbox" || s == "documents" || s == "library" || s == "shared"
    });
    if in_report_tree {
        return true;
    }
    matches!(ext_lower.as_str(), "md" | "epub" | "pdf" | "html" | "txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new(tag: &str) -> Result<Self, io::Error> {
            let dir = std::env::temp_dir().join(format!(
                "ga-reader-{tag}-{}-{}",
                std::process::id(),
                crate::store::now_epoch_secs()
            ));
            fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            if fs::remove_dir_all(&self.0).is_err() {
                // Best-effort cleanup of temp test directory.
            }
        }
    }

    #[test]
    fn lc_taxonomy_loads_classifies_filters_noise_and_rejects_corrupt()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempRoot::new("lc-tax")?;
        let tax_path = dir.path().join("library-taxonomy.json");
        assert!(load_lc_taxonomy(&tax_path)?.is_none());

        let valid_json = r#"{
            "version": 1,
            "customCollections": [
                { "id": "col-arch", "title": "Architecture Papers", "description": "Core specs", "sectionCode": "T" }
            ],
            "folders": [
                { "id": "fld-spec", "collectionId": "col-arch", "sectionCode": "T", "title": "Specs", "callNumber": "T10.4" }
            ],
            "sectionOverrides": {
                "collection:agent:disk-guardian": "Q"
            },
            "filings": [
                { "itemKey": "architect::master-spec.md", "collectionId": "col-arch", "folderId": "fld-spec" }
            ]
        }"#;
        fs::write(&tax_path, valid_json)?;
        let loaded = load_lc_taxonomy(&tax_path)?.ok_or("expected valid taxonomy store")?;
        assert_eq!(loaded.version, 1);
        assert!(is_valid_lc_section("T"));
        assert!(!is_valid_lc_section("X"));
        assert_eq!(normalize_lc_section(" t "), Some("T"));
        assert_eq!(normalize_lc_section("X"), None);
        assert_eq!(lc_call_prefix("T"), "T10");
        assert_eq!(lc_call_prefix("unknown"), "A10");
        assert_eq!(
            classify_lc_section("architect", "master-spec.md", Some(&loaded)).0,
            "T"
        );
        assert_eq!(
            classify_lc_section("disk-guardian", "daily-health.md", Some(&loaded)).0,
            "Q"
        );
        let _cfg_tax = configured_lc_taxonomy_path();
        let _cfg_roots = configured_lc_document_roots();

        let reports_dir = dir
            .path()
            .join("engines")
            .join("architect")
            .join("results")
            .join("workspace")
            .join("reports");
        fs::create_dir_all(&reports_dir)?;
        let spec_file = reports_dir.join("master-spec.md");
        fs::write(&spec_file, "# Master Spec\n\nArchitecture details.\n")?;

        let health_dir = dir
            .path()
            .join("Agents")
            .join("disk-guardian")
            .join("reports");
        fs::create_dir_all(&health_dir)?;
        let health_file = health_dir.join("daily-health.md");
        fs::write(&health_file, "# Disk Health\n\nAll volumes healthy.\n")?;
        // Reserved/plumbing files and session dirs must be excluded.
        fs::write(health_dir.join("SOUL.md"), "# Soul\n")?;
        fs::write(health_dir.join("index.md"), "# Index\n")?;
        fs::write(health_dir.join(".hidden.md"), "# Hidden\n")?;
        let sessions_dir = dir
            .path()
            .join("engines")
            .join("architect")
            .join("results")
            .join("workspace")
            .join("sessions");
        fs::create_dir_all(&sessions_dir)?;
        fs::write(sessions_dir.join("scratch.md"), "# Scratch\n")?;

        let shared_dir = dir.path().join("shared").join("architecture");
        fs::create_dir_all(&shared_dir)?;
        let shared_file = shared_dir.join("design-brief.md");
        fs::write(
            &shared_file,
            "# Design Brief\n\nShared architecture brief.\n",
        )?;

        let docs = discover_lc_docs_in_roots(
            &[
                dir.path().join("engines"),
                dir.path().join("shared"),
                dir.path().join("Agents"),
            ],
            Some(&loaded),
        );
        assert_eq!(docs.len(), 3);
        let spec = docs
            .iter()
            .find(|d| d.path == spec_file)
            .ok_or("missing spec doc")?;
        assert_eq!(spec.lc_section, "T");
        assert_eq!(spec.call_number, "T10.4");
        assert_eq!(spec.collection.as_deref(), Some("Architecture Papers"));

        let health = docs
            .iter()
            .find(|d| d.path == health_file)
            .ok_or("missing health doc")?;
        assert_eq!(health.lc_section, "Q");
        assert_eq!(health.call_number, "Q40");
        assert!(
            docs.iter()
                .any(|d| d.path == shared_file && d.lc_section == "T")
        );

        // Exercise MAX_DISCOVERED_LC_DOCS boundary: N-1 passes all, N+1 caps at N.
        let cap_dir = dir.path().join("cap-bound").join("reports");
        fs::create_dir_all(&cap_dir)?;
        for idx in 0..(MAX_DISCOVERED_LC_DOCS - 1) {
            fs::write(cap_dir.join(format!("doc-{idx:03}.md")), "# Doc\nBody.\n")?;
        }
        assert_eq!(
            discover_lc_docs_in_roots(std::slice::from_ref(&cap_dir), None).len(),
            MAX_DISCOVERED_LC_DOCS - 1
        );
        for idx in (MAX_DISCOVERED_LC_DOCS - 1)..(MAX_DISCOVERED_LC_DOCS + 1) {
            fs::write(cap_dir.join(format!("doc-{idx:03}.md")), "# Doc\nBody.\n")?;
        }
        assert_eq!(
            discover_lc_docs_in_roots(std::slice::from_ref(&cap_dir), None).len(),
            MAX_DISCOVERED_LC_DOCS
        );

        // Direct Err witnesses: corrupt JSON and unsupported version.
        fs::write(&tax_path, "{ not valid json")?;
        assert!(matches!(
            load_lc_taxonomy(&tax_path),
            Err(LibraryError::Format { .. })
        ));
        fs::write(&tax_path, r#"{"version": 99}"#)?;
        assert!(matches!(
            load_lc_taxonomy(&tax_path),
            Err(LibraryError::Format { .. })
        ));
        Ok(())
    }
}
