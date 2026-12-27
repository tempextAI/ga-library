//! Open-protocol library sync primitives:
//! - OPDS 1.2 Atom XML acquisition catalog builder & parser
//! - KOReader `kosync` progress sync persistence (`kosync.json`)

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::store::{LibraryEntry, now_epoch_secs};

/// KOReader `kosync` progress record persisted in `<library_root>/kosync.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KosyncProgress {
    /// Document hash or identifier.
    pub document: String,
    /// Opaque position string (XPointer, CFI, or page index).
    pub progress: String,
    /// Fractional completion percentage (`0.0..=1.0`).
    pub percentage: f64,
    /// Originating device label.
    #[serde(default)]
    pub device: String,
    /// Originating device identifier.
    #[serde(default)]
    pub device_id: String,
    /// Unix epoch timestamp of last update.
    #[serde(default)]
    pub timestamp: u64,
}

/// Acknowledgement emitted after updating a `kosync` progress record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KosyncAck {
    /// Updated document identifier.
    pub document: String,
    /// Recorded server timestamp.
    pub timestamp: u64,
}

/// One publication entry parsed from an OPDS 1.2 Atom XML feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpdsFeedItem {
    /// Entry identifier (`<id>`).
    pub id: String,
    /// Publication title (`<title>`).
    pub title: String,
    /// Optional author name (`<author><name>`).
    pub author: Option<String>,
    /// Acquisition link href (`rel="http://opds-spec.org/acquisition"`).
    pub acquisition_href: Option<String>,
    /// MIME type of the acquisition link.
    pub media_type: Option<String>,
    /// Human summary text (`<summary>`).
    pub summary: Option<String>,
}

/// Build an OPDS 1.2 Atom XML acquisition catalog from `entries`.
#[must_use]
pub fn build_opds_feed(
    feed_title: &str,
    entries: &[LibraryEntry],
    base_url: &str,
    query_suffix: &str,
) -> String {
    build_opds_feed_with_covers(
        feed_title,
        entries,
        base_url,
        query_suffix,
        &BTreeMap::new(),
    )
}

/// Build an OPDS 1.2 Atom XML acquisition catalog with cover image links.
///
/// `covers` maps canonical item IDs to cover media types. Each mapped entry gains
/// `http://opds-spec.org/image` and `http://opds-spec.org/image/thumbnail` links to
/// `<base_url>/api/covers/<item_id>`.
#[must_use]
pub fn build_opds_feed_with_covers(
    feed_title: &str,
    entries: &[LibraryEntry],
    base_url: &str,
    query_suffix: &str,
    covers: &BTreeMap<String, String>,
) -> String {
    let trimmed_base = base_url.trim_end_matches('/');
    let mut xml = String::with_capacity(256 + entries.len() * 512);
    xml.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:opds=\"http://opds-spec.org/2010/catalog\" xmlns:dc=\"http://purl.org/dc/terms/\">\n",
    );
    append_fmt(
        &mut xml,
        format_args!(
            "  <id>urn:ga-library:catalog</id>\n  <title>{}</title>\n",
            escape_xml(feed_title)
        ),
    );
    for entry in entries {
        let author = entry
            .authors
            .first()
            .map(String::as_str)
            .unwrap_or("Unknown");
        let href = format!(
            "{trimmed_base}/api/items/{}{query_suffix}",
            escape_xml(entry.book_id.as_str())
        );
        xml.push_str("  <entry>\n");
        append_fmt(
            &mut xml,
            format_args!("    <id>{}</id>\n", escape_xml(entry.book_id.as_str())),
        );
        append_fmt(
            &mut xml,
            format_args!("    <title>{}</title>\n", escape_xml(&entry.title)),
        );
        append_fmt(
            &mut xml,
            format_args!("    <author><name>{}</name></author>\n", escape_xml(author)),
        );
        if let Some(id_val) = entry.publishing.ids.preferred_display() {
            append_fmt(
                &mut xml,
                format_args!(
                    "    <dc:identifier>{}</dc:identifier>\n",
                    escape_xml(&id_val)
                ),
            );
        }
        if let Some(pub_name) = entry.publishing.publisher.as_deref() {
            append_fmt(
                &mut xml,
                format_args!(
                    "    <dc:publisher>{}</dc:publisher>\n",
                    escape_xml(pub_name)
                ),
            );
        }
        if let Some(date) = entry.publishing.published_date.as_deref() {
            append_fmt(
                &mut xml,
                format_args!("    <dc:issued>{}</dc:issued>\n", escape_xml(date)),
            );
        }
        if !entry.publishing.language.is_empty() {
            append_fmt(
                &mut xml,
                format_args!(
                    "    <dc:language>{}</dc:language>\n",
                    escape_xml(&entry.publishing.language)
                ),
            );
        }
        if let Some(rights) = entry.publishing.rights.as_deref() {
            append_fmt(
                &mut xml,
                format_args!("    <dc:rights>{}</dc:rights>\n", escape_xml(rights)),
            );
        }
        for subj in &entry.publishing.subjects {
            append_fmt(
                &mut xml,
                format_args!("    <category term=\"{}\"/>\n", escape_xml(&subj.heading)),
            );
        }
        append_fmt(
            &mut xml,
            format_args!(
                "    <summary>{} · {:.0}%</summary>\n",
                entry.source_format.badge(),
                entry.progress_pct
            ),
        );
        append_fmt(
            &mut xml,
            format_args!(
                "    <link rel=\"http://opds-spec.org/acquisition\" href=\"{href}\" type=\"{}\"/>\n",
                escape_xml(entry.source_format.mime_type())
            ),
        );
        if let Some(media) = covers.get(entry.book_id.as_str()) {
            let cover_href = format!(
                "{trimmed_base}/api/covers/{}",
                escape_xml(entry.book_id.as_str())
            );
            for rel in [
                "http://opds-spec.org/image",
                "http://opds-spec.org/image/thumbnail",
            ] {
                append_fmt(
                    &mut xml,
                    format_args!(
                        "    <link rel=\"{rel}\" href=\"{cover_href}\" type=\"{}\"/>\n",
                        escape_xml(media)
                    ),
                );
            }
        }
        xml.push_str("  </entry>\n");
    }
    xml.push_str("</feed>\n");
    xml
}

fn append_fmt(dst: &mut String, args: std::fmt::Arguments<'_>) {
    if std::fmt::Write::write_fmt(dst, args).is_err() {
        // Writing into an in-memory String is infallible.
    }
}

/// Parse an OPDS 1.2 Atom XML feed into structured [`OpdsFeedItem`] records.
pub fn parse_opds_catalog_xml(xml: &str) -> Result<Vec<OpdsFeedItem>, LibraryError> {
    let doc = roxmltree::Document::parse(xml).map_err(|err| LibraryError::Format {
        context: "parse_opds_catalog_xml".to_string(),
        reason: err.to_string(),
    })?;
    let mut items = Vec::new();
    for entry in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "entry")
    {
        let id = child_text(entry, "id").unwrap_or_default();
        let title = child_text(entry, "title").unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let author = entry
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "author")
            .and_then(|a| child_text(a, "name"));
        let summary = child_text(entry, "summary");
        let acq = entry.children().find(|c| {
            c.is_element()
                && c.tag_name().name() == "link"
                && c.attribute("rel")
                    .is_some_and(|r| r.contains("opds-spec.org/acquisition"))
        });
        items.push(OpdsFeedItem {
            id,
            title,
            author,
            acquisition_href: acq.and_then(|l| l.attribute("href")).map(str::to_owned),
            media_type: acq.and_then(|l| l.attribute("type")).map(str::to_owned),
            summary,
        });
    }
    Ok(items)
}

/// Persist one KOReader `kosync` progress record inside `<library_root>/kosync.json`.
pub fn put_kosync_progress(
    library_root: &Path,
    mut record: KosyncProgress,
) -> Result<KosyncAck, LibraryError> {
    if record.document.trim().is_empty() {
        return Err(LibraryError::InvalidInput {
            context: "put_kosync_progress".to_string(),
            reason: "document identifier must not be empty".to_string(),
        });
    }
    if !record.percentage.is_finite() || !(0.0..=1.0).contains(&record.percentage) {
        return Err(LibraryError::InvalidInput {
            context: "put_kosync_progress".to_string(),
            reason: format!("percentage {} outside 0.0..=1.0", record.percentage),
        });
    }
    fs::create_dir_all(library_root).map_err(|err| LibraryError::Storage {
        context: "put_kosync_progress".to_string(),
        reason: err.to_string(),
    })?;
    let path = library_root.join("kosync.json");
    let mut table = load_kosync_table(&path)?;
    let ts = if record.timestamp == 0 {
        now_epoch_secs()
    } else {
        record.timestamp
    };
    record.timestamp = ts;
    let doc_id = record.document.clone();
    table.insert(doc_id.clone(), record);
    let encoded = serde_json::to_string_pretty(&table).map_err(|err| LibraryError::Format {
        context: "put_kosync_progress".to_string(),
        reason: err.to_string(),
    })?;
    fs::write(&path, encoded.as_bytes()).map_err(|err| LibraryError::Storage {
        context: "put_kosync_progress".to_string(),
        reason: err.to_string(),
    })?;
    Ok(KosyncAck {
        document: doc_id,
        timestamp: ts,
    })
}

/// Look up one persisted KOReader `kosync` progress record by `document` ID.
pub fn get_kosync_progress(
    library_root: &Path,
    document: &str,
) -> Result<Option<KosyncProgress>, LibraryError> {
    if document.trim().is_empty() {
        return Err(LibraryError::InvalidInput {
            context: "get_kosync_progress".to_string(),
            reason: "document identifier must not be empty".to_string(),
        });
    }
    let table = load_kosync_table(&library_root.join("kosync.json"))?;
    Ok(table.get(document).cloned())
}

fn load_kosync_table(path: &Path) -> Result<BTreeMap<String, KosyncProgress>, LibraryError> {
    let ctx = path.display().to_string();
    let Some(raw) = crate::io_util::read_optional_to_string_bounded(
        path,
        crate::io_util::MAX_JSON_STORE_BYTES,
        &ctx,
    )?
    else {
        return Ok(BTreeMap::new());
    };
    serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
        context: ctx,
        reason: err.to_string(),
    })
}

fn child_text(parent: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    parent
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn escape_xml(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, LibraryItemInput, MediaFormat};
    use std::path::PathBuf;

    #[test]
    fn opds_and_kosync_round_trip_with_negative_witnesses() -> Result<(), Box<dyn std::error::Error>>
    {
        let entry = LibraryEntry::from_input(LibraryItemInput {
            item_id: ItemId::from_bytes(b"opds-item"),
            title: "Digital Paper & Optics".to_string(),
            authors: vec!["Tempext Press".to_string()],
            language: "en".to_string(),
            source_format: MediaFormat::Epub,
            source_path: PathBuf::from("/tmp/optics.epub"),
            file_size_bytes: 2048,
            word_count: 500,
            section_count: 2,
            tags: Vec::new(),
            collections: Vec::new(),
            lc_section: Some("T".to_string()),
            call_number: Some("T10.1".to_string()),
            source_origin: None,
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: Default::default(),
            provenance: Default::default(),
        });
        let xml = build_opds_feed(
            "ga-library Catalog",
            std::slice::from_ref(&entry),
            "http://127.0.0.1:8080",
            "",
        );
        assert!(!xml.contains("opds-spec.org/image"));
        let mut covers = BTreeMap::new();
        covers.insert(entry.book_id.as_str().to_string(), "image/png".to_string());
        let with_covers = build_opds_feed_with_covers(
            "ga-library Catalog",
            &[entry],
            "http://127.0.0.1:8080/",
            "",
            &covers,
        );
        assert!(with_covers.contains("rel=\"http://opds-spec.org/image\""));
        assert!(with_covers.contains("rel=\"http://opds-spec.org/image/thumbnail\""));
        assert!(with_covers.contains("http://127.0.0.1:8080/api/covers/blake3:"));
        assert!(with_covers.contains("type=\"image/png\""));
        assert_eq!(parse_opds_catalog_xml(&with_covers)?.len(), 1);
        let parsed = parse_opds_catalog_xml(&xml)?;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "Digital Paper & Optics");
        assert!(parse_opds_catalog_xml("<broken").is_err());

        let dir = tempfile::tempdir()?;
        let ack = put_kosync_progress(
            dir.path(),
            KosyncProgress {
                document: "doc-1".to_string(),
                progress: "p3".to_string(),
                percentage: 0.5,
                device: "Desk".to_string(),
                device_id: "d1".to_string(),
                timestamp: 100,
            },
        )?;
        assert_eq!(ack.document, "doc-1");
        assert!(get_kosync_progress(dir.path(), "doc-1")?.is_some());
        assert!(get_kosync_progress(dir.path(), "").is_err());
        assert!(
            put_kosync_progress(
                dir.path(),
                KosyncProgress {
                    document: "doc-2".to_string(),
                    progress: "p1".to_string(),
                    percentage: 1.5,
                    device: String::new(),
                    device_id: String::new(),
                    timestamp: 0,
                }
            )
            .is_err()
        );
        let corrupt_kosync = dir.path().join("corrupt-ks.json");
        fs::write(&corrupt_kosync, "{bad")?;
        assert!(matches!(
            load_kosync_table(&corrupt_kosync),
            Err(LibraryError::Format { .. })
        ));
        Ok(())
    }
}
