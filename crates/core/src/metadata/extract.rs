//! Format-native digital-publishing metadata extractors (EPUB 2/3 OPF, Calibre OPF,
//! Markdown/OKF/Obsidian YAML frontmatter, PDF Info/XMP, HTML meta).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;

use serde_json::Value;

use crate::item::MediaFormat;

pub use super::extract_formats::extract_markdown_frontmatter_metadata;
use super::extract_formats::{extract_html_metadata, extract_pdf_metadata, normalize_relator_role};
use super::{
    Contributor, ProvenanceRecord, PublishingMetadata, SeriesInfo, SubjectHeading, SubjectScheme,
};

/// Maximum OPF or XMP XML bytes inspected inside an EPUB or PDF (`2 MiB`).
pub(super) const MAX_METADATA_XML_BYTES: usize = 2 * 1024 * 1024;

/// Extracted document metadata returned by [`extract_document_metadata`].
#[derive(Debug, Clone, Default)]
pub struct ExtractedDocumentMetadata {
    /// Discovered title (if present inside the document's metadata).
    pub title: Option<String>,
    /// Discovered primary author names.
    pub authors: Vec<String>,
    /// Discovered subject/tag tokens.
    pub tags: Vec<String>,
    /// Optional Library of Congress call number found inside metadata.
    pub call_number: Option<String>,
    /// Optional Library of Congress class letter found inside metadata.
    pub lc_section: Option<String>,
    /// Full normalized digital-publishing metadata.
    pub publishing: PublishingMetadata,
    /// Full cryptographic and raw-key provenance record.
    pub provenance: ProvenanceRecord,
}

/// Extract ubiquitous digital-publishing metadata and cryptographic provenance from raw document bytes.
///
/// Supports:
/// - **EPUB 2 / EPUB 3** (`.epub`): parses `META-INF/container.xml` + package `.opf` (`dc:*`, `dcterms:*`, `opf:scheme`, `opf:role`, `belongs-to-collection`, `calibre:series`, `schema:accessibilitySummary`, custom `<meta>` preserved verbatim).
/// - **OPF metadata** (`.opf` / Calibre `metadata.opf`): parses package OPF XML directly.
/// - **Markdown / OKF / Obsidian** (`.md`, `.markdown`): extracts YAML frontmatter publishing fields (`isbn`, `asin`, `doi`, `issn`, `lccn`, `oclc`, `ddc`, `call_number`, `publisher`, `date`, `series`, `rights`, `subjects`, `tags`, `bisac`, `thema`) and retains all remaining keys in `provenance.raw_metadata`.
/// - **PDF** (`.pdf`): extracts embedded XMP `<rdf:RDF>` packet and/or uncompressed `/Info` dictionary entries (`/Title`, `/Author`, `/Subject`, `/Keywords`, `/Creator`, `/Producer`, `/CreationDate`).
/// - **HTML** (`.html`, `.htm`): extracts `<title>` and `<meta name="..." content="...">` (`DC.*`, `citation_doi`, `citation_isbn`, `author`, `description`, `keywords`).
#[must_use]
pub fn extract_document_metadata(
    bytes: &[u8],
    path: &Path,
    format: MediaFormat,
    channel: &str,
) -> ExtractedDocumentMetadata {
    let mut out = ExtractedDocumentMetadata {
        provenance: ProvenanceRecord::from_bytes(bytes, path, format, channel),
        ..Default::default()
    };

    match format {
        MediaFormat::Epub => extract_epub_metadata(bytes, &mut out),
        MediaFormat::Daisy => {
            if let Ok(xml) = std::str::from_utf8(bytes)
                && xml.contains("<package")
            {
                parse_opf_xml(xml, &mut out);
            }
        }
        MediaFormat::Markdown | MediaFormat::Okf | MediaFormat::ObsidianNote => {
            if let Ok(text) = std::str::from_utf8(bytes) {
                extract_markdown_frontmatter_metadata(text, &mut out);
            }
        }
        MediaFormat::Pdf => extract_pdf_metadata(bytes, &mut out),
        MediaFormat::Html => {
            if let Ok(text) = std::str::from_utf8(bytes) {
                extract_html_metadata(text, &mut out);
            }
        }
        _ => {}
    }

    if out.publishing.language.is_empty() {
        out.publishing.language = "en".to_string();
    }
    out
}

/// Extract OPF metadata from an EPUB ZIP archive (`META-INF/container.xml` -> `.opf`).
fn extract_epub_metadata(bytes: &[u8], out: &mut ExtractedDocumentMetadata) {
    let cursor = Cursor::new(bytes);
    let Ok(mut archive) = zip::ZipArchive::new(cursor) else {
        return;
    };

    let opf_path = read_zip_utf8_capped(&mut archive, "META-INF/container.xml")
        .and_then(|xml| find_container_opf_path(&xml))
        .or_else(|| find_first_opf_in_zip(&mut archive));

    if let Some(opf_name) = opf_path
        && let Some(opf_xml) = read_zip_utf8_capped(&mut archive, &opf_name)
    {
        parse_opf_xml(&opf_xml, out);
    }
}

fn read_zip_utf8_capped(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    let mut limited = (&mut file).take((MAX_METADATA_XML_BYTES + 1) as u64);
    limited.read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_METADATA_XML_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn find_container_opf_path(container_xml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(container_xml).ok()?;
    for node in doc.descendants() {
        if node.is_element()
            && node.tag_name().name() == "rootfile"
            && let Some(full_path) = node.attribute("full-path")
        {
            let trimmed = full_path.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn find_first_opf_in_zip(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    for idx in 0..archive.len() {
        if let Ok(entry) = archive.by_index(idx)
            && let Ok(name_cow) = entry.name()
        {
            let name = name_cow.into_owned();
            if name.to_ascii_lowercase().ends_with(".opf") {
                return Some(name);
            }
        }
    }
    None
}

#[derive(Default)]
struct OpfMetaPass {
    refines: BTreeMap<String, Vec<(String, String)>>,
    series_name: Option<String>,
    series_pos: Option<String>,
    collection_type: Option<String>,
}

/// Parse an EPUB 2/3 or Calibre `metadata.opf` XML document into `ExtractedDocumentMetadata`.
pub fn parse_opf_xml(xml: &str, out: &mut ExtractedDocumentMetadata) {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return;
    };
    let unique_id_attr = doc
        .root_element()
        .attribute("unique-identifier")
        .map(str::to_owned);

    let pass = collect_opf_meta_pass(&doc, out);
    for node in doc.descendants().filter(|n| n.is_element()) {
        apply_opf_dc_node(node, unique_id_attr.as_deref(), &pass.refines, out);
    }
    if let Some(name) = pass.series_name {
        out.publishing.series = Some(SeriesInfo {
            name,
            position: pass.series_pos,
            collection_type: pass.collection_type,
        });
    }
}

fn collect_opf_meta_pass(
    doc: &roxmltree::Document<'_>,
    out: &mut ExtractedDocumentMetadata,
) -> OpfMetaPass {
    let mut pass = OpfMetaPass::default();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "meta")
    {
        if let Some(refines) = node.attribute("refines")
            && let Some(prop) = node.attribute("property")
        {
            let target = refines.trim().trim_start_matches('#').to_string();
            let value = node.text().unwrap_or("").trim().to_string();
            if !target.is_empty() && !value.is_empty() {
                pass.refines
                    .entry(target)
                    .or_default()
                    .push((prop.trim().to_string(), value));
            }
            continue;
        }
        apply_opf_property_or_calibre_meta(node, &mut pass, out);
    }
    pass
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpfPropertyKind {
    BelongsToCollection,
    GroupPosition,
    CollectionType,
    AccessibilitySummary,
    DctermsModified,
}

impl OpfPropertyKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "belongs-to-collection" => Some(Self::BelongsToCollection),
            "group-position" => Some(Self::GroupPosition),
            "collection-type" => Some(Self::CollectionType),
            "schema:accessibilitySummary" => Some(Self::AccessibilitySummary),
            "dcterms:modified" => Some(Self::DctermsModified),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpfDcElement {
    Title,
    Creator,
    Contributor,
    Identifier,
    Publisher,
    Date,
    Language,
    Description,
    Rights,
    Subject,
}

impl OpfDcElement {
    fn parse(local: &str) -> Option<Self> {
        const TABLE: [(&str, OpfDcElement); 10] = [
            ("title", OpfDcElement::Title),
            ("creator", OpfDcElement::Creator),
            ("contributor", OpfDcElement::Contributor),
            ("identifier", OpfDcElement::Identifier),
            ("publisher", OpfDcElement::Publisher),
            ("date", OpfDcElement::Date),
            ("language", OpfDcElement::Language),
            ("description", OpfDcElement::Description),
            ("rights", OpfDcElement::Rights),
            ("subject", OpfDcElement::Subject),
        ];
        TABLE.iter().find_map(|&(k, v)| (local == k).then_some(v))
    }
}

fn apply_opf_property_or_calibre_meta(
    node: roxmltree::Node<'_, '_>,
    pass: &mut OpfMetaPass,
    out: &mut ExtractedDocumentMetadata,
) {
    if let Some(prop) = node.attribute("property") {
        let value = node.text().unwrap_or("").trim();
        if value.is_empty() {
            return;
        }
        match OpfPropertyKind::parse(prop) {
            Some(OpfPropertyKind::BelongsToCollection) => {
                pass.series_name = Some(value.to_string())
            }
            Some(OpfPropertyKind::GroupPosition) => pass.series_pos = Some(value.to_string()),
            Some(OpfPropertyKind::CollectionType) => {
                pass.collection_type = Some(value.to_string());
            }
            Some(OpfPropertyKind::AccessibilitySummary) => {
                out.publishing.accessibility_summary = Some(value.to_string());
            }
            Some(OpfPropertyKind::DctermsModified) => {
                out.provenance.raw_metadata.insert(
                    "dcterms:modified".to_string(),
                    Value::String(value.to_string()),
                );
            }
            None => {
                out.provenance.raw_metadata.insert(
                    format!("opf:{}", prop.trim()),
                    Value::String(value.to_string()),
                );
            }
        }
        return;
    }
    if let Some(name) = node.attribute("name")
        && let Some(content) = node.attribute("content")
    {
        let value = content.trim();
        if value.is_empty() {
            return;
        }
        match name.trim() {
            "calibre:series" => pass.series_name = Some(value.to_string()),
            "calibre:series_index" => pass.series_pos = Some(value.to_string()),
            "calibre:title_sort" => out.publishing.sort_title = Some(value.to_string()),
            other => {
                out.provenance
                    .raw_metadata
                    .insert(other.to_string(), Value::String(value.to_string()));
            }
        }
    }
}

fn find_refined<'a>(pairs: Option<&'a Vec<(String, String)>>, key: &str) -> Option<&'a str> {
    pairs?
        .iter()
        .find(|(p, _)| p == key)
        .map(|(_, v)| v.as_str())
}

fn apply_opf_dc_node(
    node: roxmltree::Node<'_, '_>,
    unique_id_attr: Option<&str>,
    refines_map: &BTreeMap<String, Vec<(String, String)>>,
    out: &mut ExtractedDocumentMetadata,
) {
    let local = node.tag_name().name();
    let text = node.text().unwrap_or("").trim();
    if text.is_empty() {
        return;
    }
    let elem_id = node.attribute("id");
    let refined = elem_id.and_then(|id| refines_map.get(id));

    let Some(dc_elem) = OpfDcElement::parse(local) else {
        return;
    };
    match dc_elem {
        OpfDcElement::Title => apply_opf_title(text, refined, out),
        OpfDcElement::Creator | OpfDcElement::Contributor => {
            apply_opf_creator(local, node, text, refined, out)
        }
        OpfDcElement::Identifier => {
            apply_opf_identifier(node, elem_id, unique_id_attr, text, refined, out)
        }
        OpfDcElement::Publisher if out.publishing.publisher.is_none() => {
            out.publishing.publisher = Some(text.to_string());
        }
        OpfDcElement::Date if out.publishing.published_date.is_none() => {
            out.publishing.published_date = Some(text.to_string());
        }
        OpfDcElement::Language => out.publishing.language = text.to_string(),
        OpfDcElement::Description if out.publishing.description.is_none() => {
            out.publishing.description = Some(text.to_string());
        }
        OpfDcElement::Rights if out.publishing.rights.is_none() => {
            out.publishing.rights = Some(text.to_string());
        }
        OpfDcElement::Subject => apply_opf_subject(text, refined, out),
        _ => {}
    }
}

fn apply_opf_title(
    text: &str,
    refined: Option<&Vec<(String, String)>>,
    out: &mut ExtractedDocumentMetadata,
) {
    if find_refined(refined, "title-type") == Some("subtitle") {
        out.publishing.subtitle = Some(text.to_string());
    } else if out.title.is_none() {
        out.title = Some(text.to_string());
    }
    if let Some(file_as) = find_refined(refined, "file-as") {
        out.publishing.sort_title = Some(file_as.to_string());
    }
}

fn apply_opf_creator(
    local: &str,
    node: roxmltree::Node<'_, '_>,
    text: &str,
    refined: Option<&Vec<(String, String)>>,
    out: &mut ExtractedDocumentMetadata,
) {
    let default_role = if local == "creator" {
        "author"
    } else {
        "contributor"
    };
    let mut role = node
        .attributes()
        .find(|a| a.name() == "role")
        .map(|a| normalize_relator_role(a.value()))
        .unwrap_or_else(|| default_role.to_string());
    let mut file_as = node
        .attributes()
        .find(|a| a.name() == "file-as")
        .map(|a| a.value().trim().to_string());
    if let Some(r) = find_refined(refined, "role") {
        role = normalize_relator_role(r);
    }
    if let Some(fa) = find_refined(refined, "file-as") {
        file_as = Some(fa.to_string());
    }
    if role == "author" && !out.authors.iter().any(|a| a.eq_ignore_ascii_case(text)) {
        out.authors.push(text.to_string());
    }
    out.publishing.contributors.push(Contributor {
        name: text.to_string(),
        role,
        file_as,
        authority_id: None,
    });
}

fn apply_opf_identifier(
    node: roxmltree::Node<'_, '_>,
    elem_id: Option<&str>,
    unique_id_attr: Option<&str>,
    text: &str,
    refined: Option<&Vec<(String, String)>>,
    out: &mut ExtractedDocumentMetadata,
) {
    let scheme = node
        .attributes()
        .find(|a| a.name() == "scheme")
        .map(|a| a.value().to_string())
        .or_else(|| find_refined(refined, "identifier-type").map(str::to_owned));
    if unique_id_attr == elem_id && out.publishing.ids.epub_unique_id.is_none() {
        out.publishing.ids.epub_unique_id = Some(text.to_string());
    }
    out.publishing
        .ids
        .assign_scheme_value(scheme.as_deref(), text);
}

fn apply_opf_subject(
    text: &str,
    refined: Option<&Vec<(String, String)>>,
    out: &mut ExtractedDocumentMetadata,
) {
    let authority = find_refined(refined, "authority").map(str::to_ascii_lowercase);
    let term = find_refined(refined, "term").map(str::to_owned);
    let scheme = match authority.as_deref() {
        Some("lcsh") => SubjectScheme::Lcsh,
        Some("bisac") => {
            if let Some(code) = term {
                out.publishing.bisac_codes.push(code);
            }
            SubjectScheme::Bisac
        }
        Some("thema") => {
            if let Some(code) = term {
                out.publishing.thema_codes.push(code);
            }
            SubjectScheme::Thema
        }
        Some("ddc" | "dewey") => {
            if let Some(code) = term {
                out.publishing.dewey_decimal = Some(code);
            }
            SubjectScheme::Dewey
        }
        Some("mesh") => SubjectScheme::Mesh,
        _ => SubjectScheme::Keyword,
    };
    out.publishing.subjects.push(SubjectHeading {
        heading: text.to_string(),
        scheme,
        uri: None,
    });
    if !out.tags.iter().any(|t| t.eq_ignore_ascii_case(text)) {
        out.tags.push(text.to_string());
    }
}
