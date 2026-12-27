//! Format-specific plain-text extraction for [`super::page_index::PageIndex`]
//! (Markdown, HTML, EPUB OPF spine, PDF, Obsidian Canvas, DOCX, ODT, and bibliographic fallback).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use serde_json::Value;

use crate::frontmatter::split_frontmatter;
use crate::item::MediaFormat;
use crate::lc_catalog::resolve_entry_call_number;
use crate::store::LibraryEntry;

use super::page_index::find_first_heading;

/// Extract clean indexable text from any supported document format, falling back
/// to bibliographic metadata text when binary formats have no embedded plain text.
#[must_use]
pub fn extract_indexable_text(entry: &LibraryEntry, payload_bytes: &[u8]) -> String {
    let raw = match entry.source_format {
        MediaFormat::Markdown | MediaFormat::Okf | MediaFormat::ObsidianNote => {
            std::str::from_utf8(payload_bytes)
                .map(|s| {
                    let (_, body) = split_frontmatter(s);
                    body.trim().to_string()
                })
                .unwrap_or_default()
        }
        MediaFormat::PlainText => std::str::from_utf8(payload_bytes)
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        MediaFormat::Html => std::str::from_utf8(payload_bytes)
            .map(strip_html_to_text)
            .unwrap_or_default(),
        MediaFormat::Epub => extract_epub_plain_text(payload_bytes).unwrap_or_default(),
        MediaFormat::Pdf => {
            super::pdf_text::extract_pdf_plain_text(payload_bytes).unwrap_or_default()
        }
        MediaFormat::ObsidianCanvas => extract_canvas_plain_text(payload_bytes).unwrap_or_default(),
        MediaFormat::Docx => {
            extract_zip_xml_plain_text(payload_bytes, "word/document.xml").unwrap_or_default()
        }
        MediaFormat::Odt => {
            extract_zip_xml_plain_text(payload_bytes, "content.xml").unwrap_or_default()
        }
        _ => String::new(),
    };
    if !raw.trim().is_empty() {
        return raw;
    }
    build_bibliographic_fallback_text(entry)
}

fn extract_zip_xml_plain_text(bytes: &[u8], member_name: &str) -> Option<String> {
    const MAX_OFFICE_XML_BYTES: u64 = 8 * 1024 * 1024;
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor).ok()?;
    let entry = archive.by_name(member_name).ok()?;
    let mut buf = String::new();
    std::io::Read::take(entry, MAX_OFFICE_XML_BYTES)
        .read_to_string(&mut buf)
        .ok()?;
    let text = strip_html_to_text(&buf);
    (!text.trim().is_empty()).then_some(text)
}

fn extract_epub_plain_text(bytes: &[u8]) -> Option<String> {
    let chapters = extract_epub_chapters(bytes)?;
    let texts: Vec<String> = chapters.into_iter().map(|(_, text)| text).collect();
    if texts.is_empty() {
        None
    } else {
        Some(texts.join("\n\n"))
    }
}

/// Inspect chapter count and extracted word count from raw EPUB archive bytes.
#[must_use]
pub(crate) fn inspect_epub_metrics(bytes: &[u8]) -> Option<(usize, usize)> {
    let chapters = extract_epub_chapters(bytes)?;
    let chapter_count = chapters.len().max(1);
    let word_count: usize = chapters
        .iter()
        .map(|(_, body)| body.split_whitespace().count())
        .sum();
    Some((chapter_count, word_count))
}

pub(super) fn extract_epub_chapters(bytes: &[u8]) -> Option<Vec<(Option<String>, String)>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut xhtml_paths = collect_epub_spine_paths(&mut archive);
    if xhtml_paths.is_empty() {
        for i in 0..archive.len() {
            if let Ok(file) = archive.by_index(i)
                && let Ok(name_cow) = file.name()
            {
                let lower = name_cow.to_ascii_lowercase();
                if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm")
                {
                    xhtml_paths.push(name_cow.into_owned());
                }
            }
        }
        xhtml_paths.sort();
    }
    let mut chapters = Vec::new();
    for path in xhtml_paths {
        if let Ok(mut f) = archive.by_name(&path) {
            let mut buf = String::new();
            if std::io::Read::read_to_string(&mut f, &mut buf).is_ok() {
                let text = strip_html_to_text(&buf);
                if !text.trim().is_empty() {
                    let heading = find_first_heading(&text)
                        .or_else(|| extract_html_title(&buf))
                        .or_else(|| {
                            path.rsplit('/').next().map(|f| {
                                f.trim_end_matches(".xhtml")
                                    .trim_end_matches(".html")
                                    .to_string()
                            })
                        });
                    chapters.push((heading, text));
                }
            }
        }
    }
    if chapters.is_empty() {
        None
    } else {
        Some(chapters)
    }
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title>")? + 7;
    let end = lower[start..].find("</title>")? + start;
    let title = html[start..end].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

fn collect_epub_spine_paths(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Vec<String> {
    let mut container_xml = String::new();
    let Ok(mut container) = archive.by_name("META-INF/container.xml") else {
        return Vec::new();
    };
    if std::io::Read::read_to_string(&mut container, &mut container_xml).is_err() {
        return Vec::new();
    }
    drop(container);

    let Ok(doc) = roxmltree::Document::parse(&container_xml) else {
        return Vec::new();
    };
    let Some(opf_path) = doc
        .descendants()
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .map(str::to_owned)
    else {
        return Vec::new();
    };
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(dir, _)| format!("{dir}/"))
        .unwrap_or_default();

    let mut opf_xml = String::new();
    let Ok(mut opf_file) = archive.by_name(&opf_path) else {
        return Vec::new();
    };
    if std::io::Read::read_to_string(&mut opf_file, &mut opf_xml).is_err() {
        return Vec::new();
    }
    drop(opf_file);

    let Ok(opf_doc) = roxmltree::Document::parse(&opf_xml) else {
        return Vec::new();
    };
    let mut id_to_href: BTreeMap<String, String> = BTreeMap::new();
    for item in opf_doc
        .descendants()
        .filter(|n| n.tag_name().name() == "item")
    {
        if let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) {
            id_to_href.insert(id.to_string(), format!("{opf_dir}{href}"));
        }
    }
    let mut spine = Vec::new();
    for itemref in opf_doc
        .descendants()
        .filter(|n| n.tag_name().name() == "itemref")
    {
        if let Some(idref) = itemref.attribute("idref")
            && let Some(href) = id_to_href.get(idref)
        {
            spine.push(href.clone());
        }
    }
    spine
}

fn extract_canvas_plain_text(bytes: &[u8]) -> Option<String> {
    let val: Value = serde_json::from_slice(bytes).ok()?;
    let nodes = val.get("nodes")?.as_array()?;
    let mut out = Vec::new();
    for node in nodes {
        if let Some(text) = node.get("text").and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            out.push(text.trim().to_string());
        } else if let Some(file) = node.get("file").and_then(Value::as_str) {
            out.push(format!("Canvas file reference: {file}"));
        }
    }
    Some(out.join("\n\n"))
}

fn strip_html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut skip_depth = 0usize;

    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let tag = tag_buf.trim().to_ascii_lowercase();
                let name = tag.split_whitespace().next().unwrap_or("");
                if matches!(name, "script" | "style") {
                    skip_depth += 1;
                } else if matches!(name, "/script" | "/style") {
                    skip_depth = skip_depth.saturating_sub(1);
                } else if matches!(
                    name,
                    "h1" | "h2"
                        | "h3"
                        | "p"
                        | "div"
                        | "li"
                        | "br"
                        | "br/"
                        | "/p"
                        | "/h1"
                        | "/h2"
                        | "/h3"
                ) {
                    if matches!(name, "h1" | "h2" | "h3") {
                        out.push_str("\n\n# ");
                    } else {
                        out.push('\n');
                    }
                }
            } else {
                tag_buf.push(ch);
            }
            continue;
        }
        if skip_depth == 0 {
            out.push(ch);
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }
    lines.join("\n")
}

fn build_bibliographic_fallback_text(entry: &LibraryEntry) -> String {
    let call = resolve_entry_call_number(entry);
    let mut parts = vec![format!("# {}", entry.title)];
    if !entry.authors.is_empty() {
        parts.push(format!("Authors: {}", entry.authors.join(", ")));
    }
    parts.push(format!("Call Number: {}", call.format_single_line()));
    if let Some(id_disp) = entry.publishing.ids.preferred_display() {
        parts.push(format!("Identifier: {id_disp}"));
    }
    if let Some(desc) = &entry.publishing.description {
        parts.push(desc.clone());
    }
    if !entry.tags.is_empty() {
        parts.push(format!("Tags: {}", entry.tags.join(", ")));
    }
    parts.join("\n\n")
}
