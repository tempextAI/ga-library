//! Authentic 3×5 Library of Congress Card Catalog entry builder and text renderer.

use serde::{Deserialize, Serialize};

use crate::store::LibraryEntry;

#[cfg(test)]
use super::{FULL_LC_MAIN_CLASSES, lc_class_to_salon_department};
use super::{LcCallNumber, lookup_lc_main_class, resolve_entry_call_number};

/// Classic 3×5 Library of Congress Card Catalog representation for one catalog item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LcCatalogCard {
    /// Content-addressed library item ID (`blake3:...`).
    pub item_id: String,
    /// Structured LC call number.
    pub call_number: LcCallNumber,
    /// Stacked left-margin call number lines (`["QA", "76.73", ".R87", "2026"]`).
    pub call_number_lines: Vec<String>,
    /// Official LC main class heading (`"T — Technology"`).
    pub lc_class_heading: String,
    /// Main entry heading (inverted primary author `"Knuth, Donald."` or title entry).
    pub main_entry: String,
    /// Title, subtitle, statement of responsibility, and edition statement.
    pub title_statement: String,
    /// Publication / imprint statement (`Place : Publisher, Date.`).
    pub imprint: String,
    /// Physical / digital collation (`1 online resource (EPUB, 42,000 words) ; 1.2 MB.`).
    pub collation: String,
    /// Optional series statement (`(Foundations ; 2)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_note: Option<String>,
    /// Standard number & provenance notes (`ISBN`, `ASIN`, `DOI`, `DDC`, `Source`, `SHA-256`).
    pub notes: Vec<String>,
    /// Numbered LCSH / subject tracings and Roman-numeral added entries (`1. ... I. Title.`).
    pub tracings: Vec<String>,
    /// Bottom-right card control line (`LCCN ...` or `GA-LIB ...`).
    pub control_footer: String,
}

impl LcCatalogCard {
    /// Render this record as a classic fixed-width Library of Congress 3×5 text catalog card.
    #[must_use]
    pub fn render_text_card(&self) -> String {
        let mut body_lines: Vec<String> = Vec::with_capacity(8 + self.notes.len());
        body_lines.push(self.main_entry.clone());
        body_lines.push(format!("  {}", self.title_statement));
        if !self.imprint.is_empty() {
            body_lines.push(format!("  {}", self.imprint));
        }
        body_lines.push(format!("  {}", self.collation));
        if let Some(series) = &self.series_note {
            body_lines.push(format!("  ({series})"));
        }
        body_lines.push(String::new());
        for note in &self.notes {
            body_lines.push(format!("  {note}"));
        }
        if !self.tracings.is_empty() {
            body_lines.push(String::new());
            body_lines.push(format!("  {}", self.tracings.join("  ")));
        }

        let rows = body_lines.len().max(self.call_number_lines.len()).max(7);
        let mut out = String::with_capacity((rows + 4) * 76);
        out.push_str("+------------+----------------------------------------------------------+\n");
        for i in 0..rows {
            let left = self
                .call_number_lines
                .get(i)
                .map(String::as_str)
                .unwrap_or("");
            let right = body_lines.get(i).map(String::as_str).unwrap_or("");
            let left_pad = fit_col(left, 10);
            let right_pad = fit_col(right, 56);
            append_card_row(&mut out, &left_pad, &right_pad);
        }
        let foot_left = fit_col(&self.lc_class_heading, 10);
        let foot_right = fit_col(&self.control_footer, 56);
        out.push_str("+------------+----------------------------------------------------------+\n");
        append_card_row(&mut out, &foot_left, &foot_right);
        out.push_str("+------------+----------------------------------------------------------+");
        out
    }
}

fn append_card_row(out: &mut String, left_pad: &str, right_pad: &str) {
    out.push_str("| ");
    out.push_str(left_pad);
    out.push_str(" | ");
    out.push_str(right_pad);
    out.push_str(" |\n");
}

/// Build a full Library of Congress [`LcCatalogCard`] from a [`LibraryEntry`].
#[must_use]
pub fn build_lc_catalog_card(entry: &LibraryEntry) -> LcCatalogCard {
    let call_number = resolve_entry_call_number(entry);
    let call_number_lines = call_number.to_spine_lines();
    let main_class = lookup_lc_main_class(&call_number.class_letters);
    let lc_class_heading = main_class.map_or_else(
        || call_number.main_class_letter(),
        |c| format!("{} — {}", c.code, c.title),
    );

    let main_entry = entry
        .authors
        .first()
        .map(|a| format_inverted_author(a))
        .unwrap_or_else(|| format!("{}.", entry.title.trim()));

    let mut title_stmt = entry.title.trim().to_string();
    if let Some(sub) = entry.publishing.subtitle.as_deref() {
        title_stmt.push_str(" : ");
        title_stmt.push_str(sub.trim());
    }
    if !entry.authors.is_empty() {
        title_stmt.push_str(" / ");
        title_stmt.push_str(&entry.authors.join(", "));
    }
    title_stmt.push('.');
    if let Some(ed) = entry.publishing.edition.as_deref() {
        title_stmt.push_str(" -- ");
        title_stmt.push_str(ed.trim());
        if !ed.trim().ends_with('.') {
            title_stmt.push('.');
        }
    }

    let mut imprint_parts = Vec::new();
    if let Some(place) = entry.publishing.publication_place.as_deref() {
        imprint_parts.push(format!("{} :", place.trim()));
    }
    if let Some(pub_name) = entry
        .publishing
        .imprint
        .as_deref()
        .or(entry.publishing.publisher.as_deref())
    {
        imprint_parts.push(pub_name.trim().to_string());
    }
    if let Some(date) = entry.publishing.published_date.as_deref() {
        if let Some(last) = imprint_parts.last_mut() {
            last.push(',');
        }
        imprint_parts.push(date.trim().to_string());
    }
    let mut imprint = imprint_parts.join(" ");
    if !imprint.is_empty() && !imprint.ends_with('.') {
        imprint.push('.');
    }

    let size_label = format_compact_bytes(entry.file_bytes);
    let words_label = format_thousands_usize(entry.word_count);
    let collation = if let Some(ext) = entry.publishing.extent.as_deref() {
        format!(
            "{ext} ({}, {words_label} words) · {size_label}",
            entry.source_format.label(),
        )
    } else {
        format!(
            "1 digital resource ({}, {words_label} words) · {size_label}",
            entry.source_format.label(),
        )
    };

    let series_note = entry.publishing.series.as_ref().map(|s| match &s.position {
        Some(pos) => format!("{} ; {}", s.name, pos),
        None => s.name.clone(),
    });

    let mut notes = Vec::new();
    let ids = &entry.publishing.ids;
    let mut id_tokens = Vec::new();
    if let Some(v) = &ids.isbn_13 {
        id_tokens.push(format!("ISBN {v}"));
    } else if let Some(v) = &ids.isbn_10 {
        id_tokens.push(format!("ISBN {v}"));
    }
    if let Some(v) = &ids.asin {
        id_tokens.push(format!("ASIN {v}"));
    }
    if let Some(v) = &ids.doi {
        id_tokens.push(format!("DOI {v}"));
    }
    if let Some(v) = &ids.issn {
        id_tokens.push(format!("ISSN {v}"));
    }
    if let Some(v) = &ids.oclc {
        id_tokens.push(format!("OCLC {v}"));
    }
    if !id_tokens.is_empty() {
        notes.push(id_tokens.join("  ·  "));
    }
    if let Some(ddc) = &entry.publishing.dewey_decimal {
        notes.push(format!("Dewey: {ddc}"));
    }
    if let Some(rights) = &entry.publishing.rights {
        notes.push(format!("Rights: {rights}"));
    }
    if !entry.provenance.source_sha256.is_empty() {
        let short_sha: String = entry.provenance.source_sha256.chars().take(16).collect();
        let chan = if entry.provenance.acquisition_channel.is_empty() {
            entry.source_origin.as_deref().unwrap_or("local")
        } else {
            &entry.provenance.acquisition_channel
        };
        notes.push(format!("Provenance: {chan} (sha256:{short_sha}...)"));
    }

    let mut tracings = Vec::new();
    let mut subject_idx = 1usize;
    if !entry.publishing.subjects.is_empty() {
        for subj in entry.publishing.subjects.iter().take(4) {
            tracings.push(format!("{subject_idx}. {}.", subj.heading.trim()));
            subject_idx += 1;
        }
    } else {
        for tag in entry.tags.iter().take(4) {
            tracings.push(format!("{subject_idx}. {}.", tag.trim()));
            subject_idx += 1;
        }
    }
    if !entry.authors.is_empty() {
        tracings.push("I. Title.".to_string());
    }

    let control_footer = if let Some(lccn) = &ids.lccn {
        format!("LCCN {lccn}  ·  {}", call_number.format_single_line())
    } else {
        let hex_prefix: String = entry
            .book_id
            .as_str()
            .strip_prefix("blake3:")
            .unwrap_or(entry.book_id.as_str())
            .chars()
            .take(8)
            .collect();
        format!("Ref {hex_prefix}  ·  {}", call_number.format_single_line())
    };

    LcCatalogCard {
        item_id: entry.book_id.as_str().to_string(),
        call_number,
        call_number_lines,
        lc_class_heading,
        main_entry,
        title_statement: title_stmt,
        imprint,
        collation,
        series_note,
        notes,
        tracings,
        control_footer,
    }
}

fn format_inverted_author(author: &str) -> String {
    let trimmed = author.trim().trim_end_matches('.');
    if trimmed.contains(',') {
        return format!("{trimmed}.");
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() >= 2 {
        let last = parts[parts.len() - 1];
        let fore = parts[..parts.len() - 1].join(" ");
        format!("{last}, {fore}.")
    } else {
        format!("{trimmed}.")
    }
}

fn format_thousands_usize(n: usize) -> String {
    let digits = n.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_compact_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1_024 {
        format!("{} KB", bytes / 1_024)
    } else {
        format!("{bytes} B")
    }
}

fn fit_col(s: &str, width: usize) -> String {
    let mut out: String = s.chars().take(width).collect();
    while out.chars().count() < width {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, LibraryItemInput, MediaFormat};
    use crate::metadata::{BibliographicIds, PublishingMetadata, SubjectHeading, SubjectScheme};
    use std::path::PathBuf;

    #[test]
    fn lc_call_number_parses_formats_and_sorts_in_true_shelf_order() {
        let qa76_73 = LcCallNumber::parse("QA76.73 .R87 2026");
        let qa76_8 = LcCallNumber::parse("QA76.8 .A23 2024");
        let qa100 = LcCallNumber::parse("QA100 .B12 2020");
        assert!(qa76_73.is_some());
        assert!(qa76_8.is_some());
        assert!(qa100.is_some());
        let a = qa76_73.unwrap_or(LcCallNumber {
            class_letters: "Z".to_string(),
            class_number: 0,
            class_decimal: None,
            cutter_1: None,
            cutter_2: None,
            year: None,
            suffix: None,
        });
        let b = qa76_8.unwrap_or_else(|| a.clone());
        let c = qa100.unwrap_or_else(|| a.clone());
        assert!(a < b, "QA76.73 must file before QA76.8");
        assert!(b < c, "QA76.8 must file numerically before QA100");
        assert_eq!(a.format_single_line(), "QA76.73 .R87 2026");
        assert_eq!(a.to_spine_lines(), vec!["QA", "76.73", ".R87", "2026"]);
        assert_eq!(FULL_LC_MAIN_CLASSES.len(), 21);
        assert_eq!(lc_class_to_salon_department("QA"), "Q");
    }

    #[test]
    fn catalog_card_builder_renders_authentic_lc_notation_and_metadata() {
        let mut pub_meta = PublishingMetadata {
            ids: BibliographicIds {
                isbn_13: Some("9780131103627".to_string()),
                asin: Some("B08N5WRWNW".to_string()),
                lccn: Some("2026000123".to_string()),
                ..Default::default()
            },
            publisher: Some("Archival Press".to_string()),
            publication_place: Some("Cambridge".to_string()),
            published_date: Some("2026".to_string()),
            dewey_decimal: Some("005.13/3".to_string()),
            subjects: vec![SubjectHeading {
                heading: "Rust (Computer program language)".to_string(),
                scheme: SubjectScheme::Lcsh,
                uri: None,
            }],
            ..Default::default()
        };
        pub_meta.language = "en".to_string();
        let entry = LibraryEntry::from_input(LibraryItemInput {
            item_id: ItemId::from_bytes(b"card-test"),
            title: "Systems Craft".to_string(),
            authors: vec!["Donald Knuth".to_string()],
            language: "en".to_string(),
            source_format: MediaFormat::Epub,
            source_path: PathBuf::from("/tmp/systems.epub"),
            file_size_bytes: 204_800,
            word_count: 18_500,
            section_count: 10,
            tags: vec!["rust".to_string()],
            collections: vec!["Computing".to_string()],
            lc_section: Some("Q".to_string()),
            call_number: Some("QA76.73 .K68 2026".to_string()),
            source_origin: Some("local".to_string()),
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: pub_meta,
            provenance: Default::default(),
        });
        let card = build_lc_catalog_card(&entry);
        assert_eq!(card.main_entry, "Knuth, Donald.");
        assert_eq!(card.imprint, "Cambridge : Archival Press, 2026.");
        let rendered = card.render_text_card();
        assert!(rendered.contains("QA"));
        assert!(rendered.contains("76.73"));
        assert!(rendered.contains("ISBN 9780131103627"));
        assert!(rendered.contains("ASIN B08N5WRWNW"));
        assert!(rendered.contains("1. Rust (Computer program language)."));
        assert!(rendered.contains("LCCN 2026000123"));
    }
}
