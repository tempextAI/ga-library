//! Genesis OSM v4.4.0+ single-binary CLI bridge for Knowledge Pages
//! (`index-pages`, `list-pages`, `get-page`) and direct OKF directory bundle
//! ingestion (`okf-import`).
//!
//! Strictly preserves `storage.not-a-crate`: invokes only the installed
//! `genesis-osm` executable over CLI arguments and stdin/stdout with zero
//! Cargo/git/path/registry dependencies on `genesis-osm*` or `gendb*`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::LibraryError;
use crate::okf::export_store_to_okf_bundle;
use crate::retrieval::{extract_indexable_text, short_doc_slug};
use crate::store::{LibraryEntry, LibraryStore};

use super::OsmEdgeBridge;

/// Minimum allowed Unicode character page size passed to `genesis-osm index-pages`.
pub const OSM_MIN_PAGE_SIZE_CHARS: usize = 64;
/// Default Unicode character page size matching `genesis-osm index-pages` (`4000`).
pub const OSM_DEFAULT_PAGE_SIZE_CHARS: usize = 4_000;
/// Default Unicode character overlap matching `genesis-osm index-pages` (`200`).
pub const OSM_DEFAULT_PAGE_OVERLAP_CHARS: usize = 200;

/// One indexed page object reported by `genesis-osm index-pages --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsmIndexedPage {
    /// Auto-generated T10 OSD object ID assigned by `genesis-osm`.
    pub object_id: u64,
    /// 1-based page number within the document.
    pub page_number: usize,
    /// Canonical `page://<document_id>/p<N>` URI stamped on the object.
    pub page_uri: String,
    /// Start Unicode offset within the indexed document.
    pub start_offset: usize,
    /// End Unicode offset within the indexed document.
    pub end_offset: usize,
}

/// Structured result returned by `genesis-osm index-pages --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmIndexPagesReport {
    /// Logical document identifier (`page://<document_id>/p<N>`).
    pub document_id: String,
    /// Target partition ID (`>= 0x10000`).
    pub partition_id: u64,
    /// Individual indexed pages created in OSM Edge.
    pub pages: Vec<OsmIndexedPage>,
    /// Raw JSON object emitted by `genesis-osm`.
    pub raw: Value,
}

/// Aggregate result of indexing cataloged documents into `genesis-osm` Knowledge pages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmPageSyncReport {
    /// Local OSM Edge store directory.
    pub store_path: PathBuf,
    /// Target application partition (`>= 0x10000`).
    pub partition_id: u64,
    /// Number of catalog documents pushed into `genesis-osm index-pages`.
    pub documents_indexed: usize,
    /// Total Knowledge page objects created across all indexed documents.
    pub pages_indexed: usize,
    /// Number of documents skipped because no readable UTF-8 text could be extracted.
    pub skipped_empty: usize,
    /// Per-document reports emitted by `genesis-osm`.
    pub reports: Vec<OsmIndexPagesReport>,
}

/// Structured result returned by `genesis-osm okf-import --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmOkfImportReport {
    /// Target partition ID (`>= 0x10000`).
    pub partition_id: u64,
    /// Imported OKF bundle identifier (`class.okf.bundle_id`).
    pub bundle_id: String,
    /// Imported OKF profile version (for example `"0.2"`).
    pub profile: String,
    /// Assigned OSD object ID for the OKF bundle root object.
    pub bundle_object_id: u64,
    /// Assigned OSD object ID for the OKF import receipt object.
    pub receipt_object_id: u64,
    /// Count of imported Markdown concept objects.
    pub concepts_imported: usize,
    /// Count of imported asset objects.
    pub assets_imported: usize,
    /// Count of concept objects indexed into Tantivy BM25 search.
    pub text_indexed: usize,
    /// Count of SPARQL provenance graph edges persisted.
    pub graph_edges_added: usize,
    /// Any warnings reported by `genesis-osm okf-import`.
    pub warnings: Vec<String>,
    /// Raw JSON object emitted by `genesis-osm`.
    pub raw: Value,
}

impl OsmEdgeBridge {
    /// Chunk and index a UTF-8 file directly via `genesis-osm index-pages --file ... --json`.
    pub fn index_pages_file(
        &self,
        document_id: &str,
        title: Option<&str>,
        file: &Path,
        attrs: &[(String, String)],
        page_size: usize,
        overlap: usize,
    ) -> Result<OsmIndexPagesReport, LibraryError> {
        let doc_id = validate_page_index_inputs(
            "OsmEdgeBridge::index_pages_file",
            document_id,
            page_size,
            overlap,
        )?;
        if !file.is_file() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::index_pages_file".to_string(),
                reason: format!("UTF-8 source file not found: {}", file.display()),
            });
        }
        let args = build_index_pages_args(
            self.config().partition_id,
            doc_id,
            title,
            Some(file),
            attrs,
            page_size,
            overlap,
        );
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = self.run_cmd(&refs)?;
        parse_index_pages_report(&stdout)
    }

    /// Chunk and index extracted UTF-8 document text via stdin into `genesis-osm index-pages --json`.
    ///
    /// Supports binary formats (PDF 1.5 `/ObjStm`, EPUB OPF `<spine>`) whose text has been
    /// extracted by `ga-library-core` without creating intermediate temp files.
    pub fn index_pages_text(
        &self,
        document_id: &str,
        title: Option<&str>,
        text: &str,
        attrs: &[(String, String)],
        page_size: usize,
        overlap: usize,
    ) -> Result<OsmIndexPagesReport, LibraryError> {
        let doc_id = validate_page_index_inputs(
            "OsmEdgeBridge::index_pages_text",
            document_id,
            page_size,
            overlap,
        )?;
        if text.trim().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::index_pages_text".to_string(),
                reason: "text payload must not be empty".to_string(),
            });
        }
        let args = build_index_pages_args(
            self.config().partition_id,
            doc_id,
            title,
            None,
            attrs,
            page_size,
            overlap,
        );
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = self.run_cmd_with_stdin(&refs, text.as_bytes())?;
        parse_index_pages_report(&stdout)
    }

    /// Extract indexable UTF-8 text from cataloged items (Markdown, HTML, EPUB, PDF) and index
    /// them as `page://<short_doc_slug>/p<N>` objects via `genesis-osm index-pages --json`.
    pub fn index_catalog_pages(
        &self,
        store: &LibraryStore,
        item_filter: Option<&str>,
        page_size: usize,
        overlap: usize,
    ) -> Result<OsmPageSyncReport, LibraryError> {
        validate_page_bounds("OsmEdgeBridge::index_catalog_pages", page_size, overlap)?;
        let entries = store.list_entries()?;
        let selected: Vec<&LibraryEntry> =
            match item_filter.map(str::trim).filter(|s| !s.is_empty()) {
                Some(needle) => {
                    let matched: Vec<&LibraryEntry> = entries
                        .iter()
                        .filter(|e| {
                            e.book_id.as_str() == needle
                                || e.book_id.as_str().starts_with(needle)
                                || e.title.eq_ignore_ascii_case(needle)
                        })
                        .collect();
                    if matched.is_empty() {
                        return Err(LibraryError::InvalidInput {
                            context: "OsmEdgeBridge::index_catalog_pages".to_string(),
                            reason: format!("catalog item not found: {needle}"),
                        });
                    }
                    matched
                }
                None => entries.iter().collect(),
            };

        let mut reports = Vec::new();
        let mut pages_indexed = 0usize;
        let mut skipped_empty = 0usize;
        for entry in selected {
            let Ok(bytes) = fs::read(&entry.source_path) else {
                skipped_empty += 1;
                continue;
            };
            let text = extract_indexable_text(entry, &bytes);
            if text.trim().is_empty() {
                skipped_empty += 1;
                continue;
            }
            let slug = short_doc_slug(&entry.book_id);
            let attrs = build_entry_page_attrs(entry);
            let rep = self.index_pages_text(
                &slug,
                Some(&entry.title),
                &text,
                &attrs,
                page_size,
                overlap,
            )?;
            pages_indexed += rep.pages.len();
            reports.push(rep);
        }

        Ok(OsmPageSyncReport {
            store_path: self.config().store_path.clone(),
            partition_id: self.config().partition_id,
            documents_indexed: reports.len(),
            pages_indexed,
            skipped_empty,
            reports,
        })
    }

    /// List objects carrying a `page_uri` attribute in the application partition (`genesis-osm list-pages`).
    pub fn list_pages(&self, limit: usize) -> Result<String, LibraryError> {
        let part_str = self.config().partition_id.to_string();
        let lim_str = limit.max(1).to_string();
        self.run_cmd(&["list-pages", "--partition", &part_str, "--limit", &lim_str])
    }

    /// Open one Knowledge page by exact `page://<doc>/p<N>` URI (`genesis-osm get-page`).
    pub fn get_page(&self, page_uri: &str) -> Result<String, LibraryError> {
        let clean = page_uri.trim();
        if !clean.starts_with("page://") || clean.len() <= "page://".len() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::get_page".to_string(),
                reason: format!("page_uri '{clean}' must start with 'page://'"),
            });
        }
        let part_str = self.config().partition_id.to_string();
        self.run_cmd(&["get-page", "--partition", &part_str, "--page-uri", clean])
    }

    /// Import an Open Knowledge Format (OKF) directory bundle into `okf`-class objects
    /// via `genesis-osm okf-import --json`.
    pub fn okf_import(
        &self,
        bundle_dir: &Path,
        profile: Option<&str>,
        bundle_id: Option<&str>,
        index_text: bool,
    ) -> Result<OsmOkfImportReport, LibraryError> {
        if !bundle_dir.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::okf_import".to_string(),
                reason: format!("OKF bundle directory not found: {}", bundle_dir.display()),
            });
        }
        let part_str = self.config().partition_id.to_string();
        let mut args = vec![
            "okf-import".to_string(),
            bundle_dir.display().to_string(),
            "--partition".to_string(),
            part_str,
            "--json".to_string(),
        ];
        if let Some(p) = profile.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--profile".to_string());
            args.push(p.to_string());
        }
        if let Some(id) = bundle_id.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--bundle-id".to_string());
            args.push(id.to_string());
        }
        if !index_text {
            args.push("--no-index-text".to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = self.run_cmd(&refs)?;
        parse_okf_import_report(&stdout)
    }

    /// Export `store` as a dual-conformant OKF v0.2 bundle into `staging_dir` and import it
    /// directly into `genesis-osm` (`okf-import --profile 0.2 --json`).
    pub fn sync_catalog_as_okf(
        &self,
        store: &LibraryStore,
        staging_dir: &Path,
        bundle_name: &str,
    ) -> Result<OsmOkfImportReport, LibraryError> {
        let clean_name = bundle_name.trim();
        let name = if clean_name.is_empty() {
            "ga-library OKF Base"
        } else {
            clean_name
        };
        let exported = export_store_to_okf_bundle(store, staging_dir, name)?;
        self.okf_import(&exported.output_dir, Some("0.2"), None, true)
    }
}

fn validate_page_bounds(
    context: &str,
    page_size: usize,
    overlap: usize,
) -> Result<(), LibraryError> {
    if page_size < OSM_MIN_PAGE_SIZE_CHARS {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: format!(
                "page_size ({page_size}) must be at least {OSM_MIN_PAGE_SIZE_CHARS} characters"
            ),
        });
    }
    if overlap >= page_size {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: format!(
                "overlap ({overlap}) must be strictly smaller than page_size ({page_size})"
            ),
        });
    }
    Ok(())
}

fn validate_page_index_inputs<'a>(
    context: &str,
    document_id: &'a str,
    page_size: usize,
    overlap: usize,
) -> Result<&'a str, LibraryError> {
    let trimmed = document_id.trim();
    if trimmed.is_empty() {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: "document_id must not be empty".to_string(),
        });
    }
    validate_page_bounds(context, page_size, overlap)?;
    Ok(trimmed)
}

fn build_index_pages_args(
    partition_id: u64,
    document_id: &str,
    title: Option<&str>,
    file: Option<&Path>,
    attrs: &[(String, String)],
    page_size: usize,
    overlap: usize,
) -> Vec<String> {
    let mut args = vec![
        "index-pages".to_string(),
        "--document-id".to_string(),
        document_id.to_string(),
        "--partition".to_string(),
        partition_id.to_string(),
        "--page-size".to_string(),
        page_size.to_string(),
        "--overlap".to_string(),
        overlap.to_string(),
        "--json".to_string(),
    ];
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--title".to_string());
        args.push(t.to_string());
    }
    if let Some(path) = file {
        args.push("--file".to_string());
        args.push(path.display().to_string());
    }
    for (k, v) in attrs {
        let key = k.trim();
        let val = v.trim();
        if !key.is_empty() && !val.is_empty() {
            args.push("--attr".to_string());
            args.push(format!("{key}={val}"));
        }
    }
    args
}

fn build_entry_page_attrs(entry: &LibraryEntry) -> Vec<(String, String)> {
    let mut attrs = vec![
        ("item_id".to_string(), entry.book_id.as_str().to_string()),
        (
            "source_format".to_string(),
            entry.source_format.label().to_ascii_lowercase(),
        ),
    ];
    if !entry.provenance.source_blake3.is_empty() {
        attrs.push((
            "source_blake3".to_string(),
            entry.provenance.source_blake3.clone(),
        ));
    }
    if let Some(lc) = entry.lc_section.as_deref()
        && !lc.is_empty()
    {
        attrs.push(("lc_section".to_string(), lc.to_string()));
    }
    if let Some(call) = entry.call_number.as_deref()
        && !call.is_empty()
    {
        attrs.push(("call_number".to_string(), call.to_string()));
    }
    if let Some(first_author) = entry.authors.first()
        && !first_author.trim().is_empty()
    {
        attrs.push(("author".to_string(), first_author.trim().to_string()));
    }
    attrs
}

fn parse_index_pages_report(stdout: &str) -> Result<OsmIndexPagesReport, LibraryError> {
    let raw: Value = serde_json::from_str(stdout).map_err(|err| LibraryError::Format {
        context: "OsmEdgeBridge::index_pages".to_string(),
        reason: format!("invalid JSON from genesis-osm index-pages: {err}"),
    })?;
    let document_id = raw
        .get("document_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let partition_id = raw.get("partition_id").and_then(Value::as_u64).unwrap_or(0);
    let pages = raw
        .get("pages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| OsmIndexedPage {
                    object_id: p.get("object_id").and_then(Value::as_u64).unwrap_or(0),
                    page_number: p.get("page_number").and_then(Value::as_u64).unwrap_or(0) as usize,
                    page_uri: p
                        .get("page_uri")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    start_offset: p.get("start_offset").and_then(Value::as_u64).unwrap_or(0)
                        as usize,
                    end_offset: p.get("end_offset").and_then(Value::as_u64).unwrap_or(0) as usize,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(OsmIndexPagesReport {
        document_id,
        partition_id,
        pages,
        raw,
    })
}

fn parse_okf_import_report(stdout: &str) -> Result<OsmOkfImportReport, LibraryError> {
    let raw: Value = serde_json::from_str(stdout).map_err(|err| LibraryError::Format {
        context: "OsmEdgeBridge::okf_import".to_string(),
        reason: format!("invalid JSON from genesis-osm okf-import: {err}"),
    })?;
    let warnings = raw
        .get("warnings")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(OsmOkfImportReport {
        partition_id: raw.get("partition_id").and_then(Value::as_u64).unwrap_or(0),
        bundle_id: raw
            .get("bundle_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        profile: raw
            .get("profile")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        bundle_object_id: raw
            .get("bundle_object_id")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        receipt_object_id: raw
            .get("receipt_object_id")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        concepts_imported: raw
            .get("concepts_imported")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        assets_imported: raw
            .get("assets_imported")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        text_indexed: raw.get("text_indexed").and_then(Value::as_u64).unwrap_or(0) as usize,
        graph_edges_added: raw
            .get("graph_edges_added")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        warnings,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osm_edge::{OSM_EDGE_DEFAULT_PARTITION, OsmEdgeConfig};

    #[cfg(unix)]
    fn write_mock_osm(
        dir: &Path,
        name: &str,
        script: &str,
    ) -> Result<PathBuf, Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, script)?;
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms)?;
        Ok(path)
    }

    #[cfg(unix)]
    #[test]
    fn osm_v44_page_index_and_okf_import_positive_negative_and_boundary_witnesses()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let mock_bin = write_mock_osm(
            tmp.path(),
            "mock-genesis-osm",
            r#"#!/bin/sh
shift 2
cmd="$1"
shift
case "$cmd" in
  index-pages)
    doc="doc-default"
    while [ $# -gt 0 ]; do
      if [ "$1" = "--document-id" ]; then doc="$2"; shift 2; else shift; fi
    done
    cat >/dev/null
    printf '{"document_id":"%s","partition_id":65536,"pages":[{"object_id":101,"page_number":1,"page_uri":"page://%s/p1","start_offset":0,"end_offset":42}]}\n' "$doc" "$doc"
    ;;
  list-pages)
    printf 'Pages in partition 0x10000 (1):\n  ID: 101\n'
    ;;
  get-page)
    printf 'page_uri=page://doc-1/p1\n---\nHello OSM page\n'
    ;;
  okf-import)
    printf '{"partition_id":65536,"bundle_id":"urn:genesis:okf:bundle:test","profile":"0.2","bundle_object_id":201,"receipt_object_id":205,"concepts_imported":2,"assets_imported":1,"text_indexed":2,"graph_edges_added":4,"warnings":[]}\n'
    ;;
  *)
    echo "unexpected cmd $cmd" >&2
    exit 1
    ;;
esac
"#,
        )?;
        let bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: mock_bin,
            store_path: tmp.path().join("osm"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION,
        })?;

        // Boundary witnesses for OSM_MIN_PAGE_SIZE_CHARS (-1, exact, +1) and overlap >= page_size.
        let note_file = tmp.path().join("note.md");
        fs::write(&note_file, "# Heading\n\nBody text for page indexing.\n")?;
        assert!(
            bridge
                .index_pages_file("d1", None, &note_file, &[], OSM_MIN_PAGE_SIZE_CHARS - 1, 0)
                .is_err()
        );
        let exact_rep = bridge.index_pages_file(
            "d1",
            Some("Title"),
            &note_file,
            &[("source_blake3".to_string(), "deadbeef".to_string())],
            OSM_MIN_PAGE_SIZE_CHARS,
            0,
        )?;
        assert_eq!(exact_rep.document_id, "d1");
        assert_eq!(exact_rep.pages.len(), 1);
        assert_eq!(exact_rep.pages[0].page_uri, "page://d1/p1");
        assert!(
            bridge
                .index_pages_file("d1", None, &note_file, &[], OSM_MIN_PAGE_SIZE_CHARS + 1, 16)
                .is_ok()
        );
        assert!(
            bridge
                .index_pages_file("d1", None, &note_file, &[], 128, 128)
                .is_err()
        );

        // Positive text, list-pages, get-page, catalog sync, and okf-import witnesses.
        let text_rep = bridge.index_pages_text(
            "doc-1",
            Some("Rust"),
            "Deterministic lifetimes prevent memory leaks.",
            &[],
            OSM_DEFAULT_PAGE_SIZE_CHARS,
            OSM_DEFAULT_PAGE_OVERLAP_CHARS,
        )?;
        assert_eq!(text_rep.pages[0].object_id, 101);
        assert!(bridge.list_pages(10)?.contains("ID: 101"));
        assert!(
            bridge
                .get_page("page://doc-1/p1")?
                .contains("Hello OSM page")
        );

        let lib = LibraryStore::open(tmp.path().join("lib"))?;
        let entry = lib.register_file(&note_file, Some("Note One"), Some("Author A"))?;
        let sync_rep = bridge.index_catalog_pages(
            &lib,
            Some(entry.book_id.as_str()),
            OSM_DEFAULT_PAGE_SIZE_CHARS,
            OSM_DEFAULT_PAGE_OVERLAP_CHARS,
        )?;
        assert_eq!(sync_rep.documents_indexed, 1);
        assert_eq!(sync_rep.pages_indexed, 1);
        assert_eq!(sync_rep.skipped_empty, 0);

        let okf_rep =
            bridge.sync_catalog_as_okf(&lib, &tmp.path().join("okf-stage"), "Demo OKF")?;
        assert_eq!(okf_rep.profile, "0.2");
        assert_eq!(okf_rep.concepts_imported, 2);
        assert_eq!(okf_rep.graph_edges_added, 4);
        assert!(okf_rep.warnings.is_empty());

        // Direct negative witnesses for every validation error path + corrupt JSON output.
        assert!(
            bridge
                .index_pages_file("", None, &note_file, &[], 200, 10)
                .is_err()
        );
        assert!(
            bridge
                .index_pages_file("d1", None, &tmp.path().join("missing.md"), &[], 200, 10)
                .is_err()
        );
        assert!(
            bridge
                .index_pages_text("d1", None, "   ", &[], 200, 10)
                .is_err()
        );
        assert!(bridge.get_page("http://bad").is_err());
        assert!(bridge.get_page("page://").is_err());
        assert!(
            bridge
                .okf_import(&tmp.path().join("missing-okf-dir"), Some("0.2"), None, true)
                .is_err()
        );
        assert!(
            bridge
                .index_catalog_pages(&lib, Some("no-such-item"), 200, 10)
                .is_err()
        );

        let bad_json_bin = write_mock_osm(
            tmp.path(),
            "bad-json-osm",
            "#!/bin/sh\ncat >/dev/null 2>&1 || true\necho 'not-json'\n",
        )?;
        let bad_bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: bad_json_bin,
            store_path: tmp.path().join("osm-bad"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION,
        })?;
        assert!(matches!(
            bad_bridge.index_pages_text("d1", None, "hello", &[], 200, 10),
            Err(LibraryError::Format { .. })
        ));
        assert!(matches!(
            bad_bridge.okf_import(tmp.path(), Some("0.2"), None, false),
            Err(LibraryError::Format { .. })
        ));

        // Direct negative-path witnesses for helper validation and stdin execution failures.
        assert!(matches!(
            validate_page_bounds("test", OSM_MIN_PAGE_SIZE_CHARS - 1, 0),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            validate_page_bounds("test", 128, 128),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            validate_page_index_inputs("test", "   ", 200, 10),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            validate_page_index_inputs("test", "doc-1", OSM_MIN_PAGE_SIZE_CHARS - 1, 0),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            bridge.run_cmd_with_stdin(&["unknown-subcommand"], b"payload"),
            Err(LibraryError::Storage { .. })
        ));
        let missing_bin_bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: tmp.path().join("no-such-genesis-osm-binary"),
            store_path: tmp.path().join("osm-missing"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION,
        })?;
        assert!(matches!(
            missing_bin_bridge.run_cmd_with_stdin(&["index-pages"], b"payload"),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
