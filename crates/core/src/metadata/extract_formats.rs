//! Markdown/YAML frontmatter, PDF Info/XMP, and HTML metadata extractors.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::frontmatter::{
    extract_first_h1, parse_yaml_mapping, split_frontmatter, yaml_get_str,
    yaml_value_as_string_list,
};

use super::extract::{ExtractedDocumentMetadata, MAX_METADATA_XML_BYTES};
use super::{Contributor, SeriesInfo, SubjectHeading, SubjectScheme};

/// Extract publishing fields from Markdown/OKF/Obsidian YAML frontmatter while keeping unknown keys lossless.
pub fn extract_markdown_frontmatter_metadata(
    raw_markdown: &str,
    out: &mut ExtractedDocumentMetadata,
) {
    let (fm_opt, body) = split_frontmatter(raw_markdown);
    let Some(fm_str) = fm_opt else {
        if out.title.is_none() {
            out.title = extract_first_h1(body);
        }
        return;
    };
    let map = parse_yaml_mapping(fm_str);
    if map.is_empty() {
        return;
    }

    apply_fm_titles_and_authors(&map, body, out);
    apply_fm_identifiers(&map, out);
    apply_fm_publishing_fields(&map, out);
    apply_fm_subjects_and_tags(&map, out);

    // Preserve EVERY parsed frontmatter key verbatim in `provenance.raw_metadata` (zero loss).
    for (k, v) in map {
        out.provenance.raw_metadata.insert(k, v);
    }
}

fn apply_fm_titles_and_authors(
    map: &BTreeMap<String, Value>,
    body: &str,
    out: &mut ExtractedDocumentMetadata,
) {
    if let Some(t) = yaml_get_str(map, "title") {
        out.title = Some(t.to_string());
    } else if out.title.is_none() {
        out.title = extract_first_h1(body);
    }
    if let Some(sub) = yaml_get_str(map, "subtitle") {
        out.publishing.subtitle = Some(sub.to_string());
    }
    if let Some(sort_t) = yaml_get_str(map, "sort_title") {
        out.publishing.sort_title = Some(sort_t.to_string());
    }
    for key in ["author", "authors", "creator", "creators"] {
        if let Some(val) = map.get(key) {
            for author in yaml_value_as_string_list(val, false) {
                if !out.authors.iter().any(|a| a.eq_ignore_ascii_case(&author)) {
                    out.authors.push(author.clone());
                    out.publishing.contributors.push(Contributor {
                        name: author,
                        role: "author".to_string(),
                        file_as: None,
                        authority_id: None,
                    });
                }
            }
        }
    }
}

fn apply_fm_identifiers(map: &BTreeMap<String, Value>, out: &mut ExtractedDocumentMetadata) {
    const ID_KEYS: [(&str, &str); 14] = [
        ("isbn", "isbn"),
        ("isbn13", "isbn"),
        ("isbn_13", "isbn"),
        ("isbn10", "isbn"),
        ("isbn_10", "isbn"),
        ("asin", "asin"),
        ("doi", "doi"),
        ("issn", "issn"),
        ("lccn", "lccn"),
        ("oclc", "oclc"),
        ("epub_unique_id", "epub"),
        ("uri", "uri"),
        ("url", "uri"),
        ("source_uri", "uri"),
    ];
    for (key, scheme) in ID_KEYS {
        if let Some(v) = yaml_get_str(map, key) {
            out.publishing.ids.assign_scheme_value(Some(scheme), v);
        }
    }
}

fn apply_fm_publishing_fields(map: &BTreeMap<String, Value>, out: &mut ExtractedDocumentMetadata) {
    if let Some(v) = yaml_get_str(map, "publisher") {
        out.publishing.publisher = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "imprint") {
        out.publishing.imprint = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "publication_place") {
        out.publishing.publication_place = Some(v.to_string());
    }
    for date_key in ["published_date", "published", "date", "created"] {
        if let Some(d) = yaml_get_str(map, date_key) {
            out.publishing.published_date = Some(d.to_string());
            break;
        }
    }
    if let Some(v) = yaml_get_str(map, "edition") {
        out.publishing.edition = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "language").or_else(|| yaml_get_str(map, "lang")) {
        out.publishing.language = v.to_string();
    }
    if let Some(v) = yaml_get_str(map, "rights").or_else(|| yaml_get_str(map, "license")) {
        out.publishing.rights = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "description").or_else(|| yaml_get_str(map, "abstract")) {
        out.publishing.description = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "dewey").or_else(|| yaml_get_str(map, "dewey_decimal")) {
        out.publishing.dewey_decimal = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "call_number").or_else(|| yaml_get_str(map, "lcc")) {
        out.call_number = Some(v.to_string());
    }
    if let Some(v) = yaml_get_str(map, "lc_section") {
        out.lc_section = Some(v.to_string());
    }
    if let Some(series_name) = yaml_get_str(map, "series") {
        let pos = map
            .get("series_index")
            .or_else(|| map.get("series_position"))
            .and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
        out.publishing.series = Some(SeriesInfo {
            name: series_name.to_string(),
            position: pos,
            collection_type: Some("series".to_string()),
        });
    }
}

fn apply_fm_subjects_and_tags(map: &BTreeMap<String, Value>, out: &mut ExtractedDocumentMetadata) {
    if let Some(val) = map.get("bisac") {
        out.publishing.bisac_codes = yaml_value_as_string_list(val, true);
    }
    if let Some(val) = map.get("thema") {
        out.publishing.thema_codes = yaml_value_as_string_list(val, true);
    }
    for subj_key in ["subjects", "lcsh", "subject"] {
        if let Some(val) = map.get(subj_key) {
            let scheme = if subj_key == "lcsh" {
                SubjectScheme::Lcsh
            } else {
                SubjectScheme::Keyword
            };
            for heading in yaml_value_as_string_list(val, true) {
                out.publishing.subjects.push(SubjectHeading {
                    heading,
                    scheme,
                    uri: None,
                });
            }
        }
    }
    for tag_key in ["tags", "tag", "keywords"] {
        if let Some(val) = map.get(tag_key) {
            for tag in yaml_value_as_string_list(val, true) {
                let clean = tag.trim_start_matches('#').to_string();
                if !clean.is_empty() && !out.tags.iter().any(|t| t.eq_ignore_ascii_case(&clean)) {
                    out.tags.push(clean);
                }
            }
        }
    }
}

/// Extract PDF `/Info` dictionary fields and optional XMP RDF metadata packet.
pub(super) fn extract_pdf_metadata(bytes: &[u8], out: &mut ExtractedDocumentMetadata) {
    let text = String::from_utf8_lossy(bytes);

    // 1. Embedded XMP `<rdf:RDF ...>...</rdf:RDF>` packet if present.
    if let Some(start) = text.find("<rdf:RDF")
        && let Some(rel_end) = text[start..].find("</rdf:RDF>")
    {
        let end = start + rel_end + "</rdf:RDF>".len();
        if end - start <= MAX_METADATA_XML_BYTES
            && let Ok(doc) = roxmltree::Document::parse(&text[start..end])
        {
            for node in doc.descendants().filter(|n| n.is_element()) {
                let local = node.tag_name().name();
                let val = extract_rdf_text(node);
                if val.is_empty() {
                    continue;
                }
                const XMP_FIELDS: [(&str, XmpField); 9] = [
                    ("title", XmpField::Title),
                    ("creator", XmpField::Creator),
                    ("publisher", XmpField::Publisher),
                    ("description", XmpField::Description),
                    ("rights", XmpField::Rights),
                    ("doi", XmpField::Doi),
                    ("isbn", XmpField::Isbn),
                    ("issn", XmpField::Issn),
                    ("identifier", XmpField::Identifier),
                ];
                let Some(field) = XMP_FIELDS
                    .iter()
                    .find_map(|&(k, f)| (local == k).then_some(f))
                else {
                    continue;
                };
                match field {
                    XmpField::Title if out.title.is_none() => out.title = Some(val),
                    XmpField::Creator => {
                        if !out.authors.iter().any(|a| a.eq_ignore_ascii_case(&val)) {
                            out.authors.push(val.clone());
                            out.publishing.contributors.push(Contributor {
                                name: val,
                                role: "author".to_string(),
                                file_as: None,
                                authority_id: None,
                            });
                        }
                    }
                    XmpField::Publisher if out.publishing.publisher.is_none() => {
                        out.publishing.publisher = Some(val);
                    }
                    XmpField::Description if out.publishing.description.is_none() => {
                        out.publishing.description = Some(val);
                    }
                    XmpField::Rights if out.publishing.rights.is_none() => {
                        out.publishing.rights = Some(val);
                    }
                    XmpField::Doi => out.publishing.ids.assign_scheme_value(Some("doi"), &val),
                    XmpField::Isbn => out.publishing.ids.assign_scheme_value(Some("isbn"), &val),
                    XmpField::Issn => out.publishing.ids.assign_scheme_value(Some("issn"), &val),
                    XmpField::Identifier => out.publishing.ids.assign_scheme_value(None, &val),
                    _ => {}
                }
            }
        }
    }

    // 2. Classic uncompressed PDF `/Info` dictionary string literals.
    for (pdf_key, dest_kind, wire_name) in [
        ("/Title", PdfInfoField::Title, "title"),
        ("/Author", PdfInfoField::Author, "author"),
        ("/Subject", PdfInfoField::Subject, "subject"),
        ("/Keywords", PdfInfoField::Keywords, "keywords"),
        ("/Creator", PdfInfoField::Other, "creator"),
        ("/Producer", PdfInfoField::Other, "producer"),
        ("/CreationDate", PdfInfoField::Date, "date"),
    ] {
        if let Some(val) = extract_pdf_literal_string(&text, pdf_key) {
            out.provenance
                .raw_metadata
                .insert(format!("pdf:{wire_name}"), Value::String(val.clone()));
            match dest_kind {
                PdfInfoField::Title if out.title.is_none() => out.title = Some(val),
                PdfInfoField::Author if out.authors.is_empty() => {
                    out.authors.push(val.clone());
                    out.publishing.contributors.push(Contributor {
                        name: val,
                        role: "author".to_string(),
                        file_as: None,
                        authority_id: None,
                    });
                }
                PdfInfoField::Subject if out.publishing.description.is_none() => {
                    out.publishing.description = Some(val);
                }
                PdfInfoField::Keywords => {
                    for kw in val.split([',', ';']) {
                        let clean = kw.trim();
                        if !clean.is_empty()
                            && !out.tags.iter().any(|t| t.eq_ignore_ascii_case(clean))
                        {
                            out.tags.push(clean.to_string());
                        }
                    }
                }
                PdfInfoField::Date if out.publishing.published_date.is_none() => {
                    let clean = val.strip_prefix("D:").unwrap_or(&val);
                    if clean.len() >= 8 && clean.bytes().take(8).all(|b| b.is_ascii_digit()) {
                        out.publishing.published_date = Some(format!(
                            "{}-{}-{}",
                            &clean[0..4],
                            &clean[4..6],
                            &clean[6..8]
                        ));
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmpField {
    Title,
    Creator,
    Publisher,
    Description,
    Rights,
    Doi,
    Isbn,
    Issn,
    Identifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfInfoField {
    Title,
    Author,
    Subject,
    Keywords,
    Date,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HtmlMetaKind {
    Author,
    Description,
    Publisher,
    Date,
    Doi,
    Isbn,
    Issn,
    Rights,
    Keywords,
}

impl HtmlMetaKind {
    fn parse(lname: &str) -> Option<Self> {
        const TABLE: [(&str, HtmlMetaKind); 16] = [
            ("author", HtmlMetaKind::Author),
            ("dc.creator", HtmlMetaKind::Author),
            ("citation_author", HtmlMetaKind::Author),
            ("description", HtmlMetaKind::Description),
            ("dc.description", HtmlMetaKind::Description),
            ("dc.publisher", HtmlMetaKind::Publisher),
            ("citation_publisher", HtmlMetaKind::Publisher),
            ("dc.date", HtmlMetaKind::Date),
            ("citation_publication_date", HtmlMetaKind::Date),
            ("citation_doi", HtmlMetaKind::Doi),
            ("dc.identifier.doi", HtmlMetaKind::Doi),
            ("citation_isbn", HtmlMetaKind::Isbn),
            ("dc.identifier.isbn", HtmlMetaKind::Isbn),
            ("citation_issn", HtmlMetaKind::Issn),
            ("dc.rights", HtmlMetaKind::Rights),
            ("keywords", HtmlMetaKind::Keywords),
        ];
        TABLE.iter().find_map(|&(k, v)| (lname == k).then_some(v))
    }
}

fn extract_rdf_text(node: roxmltree::Node<'_, '_>) -> String {
    for child in node.descendants() {
        if child.is_element()
            && child.tag_name().name() == "li"
            && let Some(t) = child.text()
        {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    node.text().unwrap_or("").trim().to_string()
}

fn extract_pdf_literal_string(text: &str, key: &str) -> Option<String> {
    let pos = text.find(key)?;
    let rest = text[pos + key.len()..].trim_start();
    let after_open = rest.strip_prefix('(')?;
    let mut out = String::new();
    let mut depth = 1usize;
    let mut escaped = false;
    for ch in after_open.chars().take(512) {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => {
                depth += 1;
                out.push(ch);
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    let clean = out.trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

/// Extract `<title>` and `<meta name="..." content="...">` publishing tags from HTML.
pub(super) fn extract_html_metadata(html: &str, out: &mut ExtractedDocumentMetadata) {
    let lower = html.to_ascii_lowercase();
    if let Some(s) = lower.find("<title>")
        && let Some(rel_e) = lower[s + 7..].find("</title>")
    {
        let title = html[s + 7..s + 7 + rel_e].trim();
        if !title.is_empty() {
            out.title = Some(title.to_string());
        }
    }
    let mut cursor = 0usize;
    while let Some(rel_start) = lower[cursor..].find("<meta") {
        let start = cursor + rel_start;
        let Some(rel_end) = html[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + rel_end + 1];
        cursor = start + rel_end + 1;
        let Some(name) = extract_html_attr(tag, "name") else {
            continue;
        };
        let Some(content) = extract_html_attr(tag, "content") else {
            continue;
        };
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        let lname = name.trim().to_ascii_lowercase();
        out.provenance
            .raw_metadata
            .insert(format!("html:{lname}"), Value::String(content.to_string()));
        let Some(kind) = HtmlMetaKind::parse(&lname) else {
            continue;
        };
        match kind {
            HtmlMetaKind::Author => {
                if !out.authors.iter().any(|a| a.eq_ignore_ascii_case(content)) {
                    out.authors.push(content.to_string());
                }
            }
            HtmlMetaKind::Description => {
                if out.publishing.description.is_none() {
                    out.publishing.description = Some(content.to_string());
                }
            }
            HtmlMetaKind::Publisher => {
                out.publishing.publisher = Some(content.to_string());
            }
            HtmlMetaKind::Date => {
                out.publishing.published_date = Some(content.to_string());
            }
            HtmlMetaKind::Doi => {
                out.publishing.ids.assign_scheme_value(Some("doi"), content);
            }
            HtmlMetaKind::Isbn => {
                out.publishing
                    .ids
                    .assign_scheme_value(Some("isbn"), content);
            }
            HtmlMetaKind::Issn => {
                out.publishing
                    .ids
                    .assign_scheme_value(Some("issn"), content);
            }
            HtmlMetaKind::Rights => out.publishing.rights = Some(content.to_string()),
            HtmlMetaKind::Keywords => {
                for kw in content.split(',') {
                    let clean = kw.trim();
                    if !clean.is_empty() && !out.tags.iter().any(|t| t.eq_ignore_ascii_case(clean))
                    {
                        out.tags.push(clean.to_string());
                    }
                }
            }
        }
    }
}

fn extract_html_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let pos = lower.find(&needle)?;
    let rest = tag[pos + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let after = &rest[1..];
        let end = after.find(quote)?;
        Some(after[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

pub(super) fn normalize_relator_role(raw: &str) -> String {
    const RELATOR_MAP: [(&str, &str); 16] = [
        ("aut", "author"),
        ("author", "author"),
        ("edt", "editor"),
        ("editor", "editor"),
        ("trl", "translator"),
        ("translator", "translator"),
        ("ill", "illustrator"),
        ("illustrator", "illustrator"),
        ("nrt", "narrator"),
        ("narrator", "narrator"),
        ("com", "compiler"),
        ("compiler", "compiler"),
        ("cmm", "commentator"),
        ("commentator", "commentator"),
        ("adp", "adapter"),
        ("adapter", "adapter"),
    ];
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "contributor".to_string();
    }
    RELATOR_MAP
        .iter()
        .find_map(|&(k, v)| (lower == k).then(|| v.to_string()))
        .unwrap_or(lower)
}
