//! Ubiquitous digital-publishing bibliographic metadata, standard identifiers,
//! format-native extractors (EPUB OPF, Calibre OPF, PDF Info/XMP, HTML meta,
//! Markdown/OKF/Obsidian YAML frontmatter), and lossless provenance retention.
//!
//! Every cataloged item retains both normalized digital-publishing metadata
//! (`ISBN-13`, `ISBN-10`, `ASIN`, `DOI`, `ISSN`, `LCCN`, `OCLC`, EPUB unique
//! identifier, Dublin Core, series/imprint, BISAC/Thema/Dewey/LCSH subjects,
//! rights, accessibility) and a lossless `ProvenanceRecord` (`source_sha256`,
//! `source_blake3`, `source_uri`, `acquisition_channel`, `lineage`, and raw
//! unrecognized metadata preserved verbatim in `raw_metadata`).

mod extract;
mod extract_formats;

use std::collections::BTreeMap;
use std::path::Path;

pub use extract::{
    ExtractedDocumentMetadata, extract_document_metadata, extract_markdown_frontmatter_metadata,
    parse_opf_xml,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frontmatter::sha256_hex;
use crate::item::MediaFormat;
use crate::store::now_epoch_secs;

/// Standard digital-publishing and bibliographic identifiers for provenance and deduplication.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibliographicIds {
    /// 13-digit International Standard Book Number (normalized digits, e.g. `"9780131103627"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn_13: Option<String>,
    /// 10-digit International Standard Book Number (normalized uppercase, e.g. `"0131103628"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn_10: Option<String>,
    /// Amazon Standard Identification Number (10-char alphanumeric, e.g. `"B08N5WRWNW"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// Digital Object Identifier (`"10.xxxx/..."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    /// International Standard Serial Number (`"NNNN-NNNX"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issn: Option<String>,
    /// Library of Congress Control Number (e.g. `"2025012345"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lccn: Option<String>,
    /// WorldCat OCLC Control Number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oclc: Option<String>,
    /// EPUB OPF `unique-identifier` value (e.g. `urn:uuid:...` or publisher UID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epub_unique_id: Option<String>,
    /// Canonical URI (`urn:`, `https:`, `ark:`, `handle:`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// Additional scheme-keyed identifiers (`calibre`, `google_books`, `goodreads`, `arxiv`, `pmid`, `gutenberg`, ...).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

impl BibliographicIds {
    /// Return `true` when no identifier is recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.isbn_13.is_none()
            && self.isbn_10.is_none()
            && self.asin.is_none()
            && self.doi.is_none()
            && self.issn.is_none()
            && self.lccn.is_none()
            && self.oclc.is_none()
            && self.epub_unique_id.is_none()
            && self.uri.is_none()
            && self.extra.is_empty()
    }

    /// Return the strongest primary bibliographic identifier string (for OPDS/card display).
    #[must_use]
    pub fn preferred_display(&self) -> Option<String> {
        if let Some(v) = &self.isbn_13 {
            return Some(format!("ISBN {v}"));
        }
        if let Some(v) = &self.isbn_10 {
            return Some(format!("ISBN {v}"));
        }
        if let Some(v) = &self.doi {
            return Some(format!("DOI {v}"));
        }
        if let Some(v) = &self.asin {
            return Some(format!("ASIN {v}"));
        }
        if let Some(v) = &self.lccn {
            return Some(format!("LCCN {v}"));
        }
        if let Some(v) = &self.oclc {
            return Some(format!("OCLC {v}"));
        }
        if let Some(v) = &self.issn {
            return Some(format!("ISSN {v}"));
        }
        self.epub_unique_id.clone().or_else(|| self.uri.clone())
    }

    /// Assign an identifier based on an optional scheme label (`"isbn"`, `"asin"`, `"doi"`, etc.)
    /// and raw identifier string (supporting `urn:isbn:`, `isbn:`, `doi:`, `asin:`, `urn:uuid:`, etc.).
    pub fn assign_scheme_value(&mut self, scheme: Option<&str>, raw_value: &str) {
        let trimmed = raw_value.trim();
        if trimmed.is_empty() {
            return;
        }
        let lower_scheme = scheme.unwrap_or("").trim().to_ascii_lowercase();
        let lower_val = trimmed.to_ascii_lowercase();

        if lower_scheme.contains("isbn")
            || lower_val.starts_with("urn:isbn:")
            || lower_val.starts_with("isbn:")
        {
            let stripped = trimmed
                .trim_start_matches("urn:isbn:")
                .trim_start_matches("URN:ISBN:")
                .trim_start_matches("isbn:")
                .trim_start_matches("ISBN:")
                .trim();
            let norm = normalize_isbn(stripped);
            if norm.len() == 13 {
                self.isbn_13 = Some(norm);
                return;
            }
            if norm.len() == 10 {
                self.isbn_10 = Some(norm);
                return;
            }
        }

        if lower_scheme == "asin"
            || lower_scheme == "mobi-asin"
            || lower_scheme == "amazon"
            || lower_val.starts_with("asin:")
        {
            let cleaned = trimmed
                .trim_start_matches("asin:")
                .trim_start_matches("ASIN:")
                .trim()
                .to_ascii_uppercase();
            if is_valid_asin(&cleaned) {
                self.asin = Some(cleaned);
                return;
            }
        }

        if lower_scheme == "doi"
            || lower_val.starts_with("doi:")
            || lower_val.starts_with("https://doi.org/")
            || lower_val.starts_with("http://dx.doi.org/")
            || trimmed.starts_with("10.")
        {
            let cleaned = trimmed
                .trim_start_matches("doi:")
                .trim_start_matches("DOI:")
                .trim_start_matches("https://doi.org/")
                .trim_start_matches("http://dx.doi.org/")
                .trim();
            if !cleaned.is_empty() {
                self.doi = Some(cleaned.to_string());
                return;
            }
        }

        if lower_scheme == "issn" || lower_val.starts_with("issn:") {
            let cleaned = trimmed
                .trim_start_matches("issn:")
                .trim_start_matches("ISSN:")
                .trim()
                .to_ascii_uppercase();
            if !cleaned.is_empty() {
                self.issn = Some(cleaned);
                return;
            }
        }

        if lower_scheme == "lccn" || lower_val.starts_with("lccn:") {
            let cleaned = trimmed
                .trim_start_matches("lccn:")
                .trim_start_matches("LCCN:")
                .trim();
            if !cleaned.is_empty() {
                self.lccn = Some(cleaned.to_string());
                return;
            }
        }

        if lower_scheme == "oclc" || lower_val.starts_with("oclc:") {
            let cleaned = trimmed
                .trim_start_matches("oclc:")
                .trim_start_matches("OCLC:")
                .trim();
            if !cleaned.is_empty() {
                self.oclc = Some(cleaned.to_string());
                return;
            }
        }

        if lower_scheme == "uuid" || lower_scheme == "epub" || lower_val.starts_with("urn:uuid:") {
            if self.epub_unique_id.is_none() {
                self.epub_unique_id = Some(trimmed.to_string());
            }
            return;
        }

        if lower_val.starts_with("https://")
            || lower_val.starts_with("http://")
            || lower_val.starts_with("urn:")
            || lower_val.starts_with("ark:")
        {
            if self.uri.is_none() {
                self.uri = Some(trimmed.to_string());
            }
            return;
        }

        // Heuristic fallback for bare ISBNs when no scheme was declared.
        let norm = normalize_isbn(trimmed);
        if norm.len() == 13 && is_valid_isbn13(&norm) {
            self.isbn_13 = Some(norm);
            return;
        }
        if norm.len() == 10 && is_valid_isbn10(&norm) {
            self.isbn_10 = Some(norm);
            return;
        }

        let key = if lower_scheme.is_empty() {
            "other".to_string()
        } else {
            lower_scheme
        };
        self.extra.entry(key).or_insert_with(|| trimmed.to_string());
    }

    /// Merge missing identifiers from `fallback` into `self` without overwriting populated fields.
    pub fn merge_missing_from(&mut self, fallback: &Self) {
        if self.isbn_13.is_none() {
            self.isbn_13 = fallback.isbn_13.clone();
        }
        if self.isbn_10.is_none() {
            self.isbn_10 = fallback.isbn_10.clone();
        }
        if self.asin.is_none() {
            self.asin = fallback.asin.clone();
        }
        if self.doi.is_none() {
            self.doi = fallback.doi.clone();
        }
        if self.issn.is_none() {
            self.issn = fallback.issn.clone();
        }
        if self.lccn.is_none() {
            self.lccn = fallback.lccn.clone();
        }
        if self.oclc.is_none() {
            self.oclc = fallback.oclc.clone();
        }
        if self.epub_unique_id.is_none() {
            self.epub_unique_id = fallback.epub_unique_id.clone();
        }
        if self.uri.is_none() {
            self.uri = fallback.uri.clone();
        }
        for (k, v) in &fallback.extra {
            self.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// Normalize an ISBN string by removing hyphens and whitespace and uppercasing `'X'`.
#[must_use]
pub fn normalize_isbn(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, 'x' | 'X'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Validate a normalized 13-digit ISBN-13 check digit.
#[must_use]
pub fn is_valid_isbn13(raw: &str) -> bool {
    let norm = normalize_isbn(raw);
    if norm.len() != 13 || !norm.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let sum: u32 = norm
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            if i % 2 == 0 { d } else { d * 3 }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// Validate a normalized 10-character ISBN-10 check digit.
#[must_use]
pub fn is_valid_isbn10(raw: &str) -> bool {
    let norm = normalize_isbn(raw);
    if norm.len() != 10 {
        return false;
    }
    let mut sum = 0u32;
    for (i, b) in norm.bytes().enumerate() {
        let weight = 10u32.saturating_sub(i as u32);
        let val = if i == 9 && b == b'X' {
            10
        } else if b.is_ascii_digit() {
            u32::from(b - b'0')
        } else {
            return false;
        };
        sum += val * weight;
    }
    sum.is_multiple_of(11)
}

/// Validate a 10-character alphanumeric Amazon Standard Identification Number (`ASIN`).
#[must_use]
pub fn is_valid_asin(raw: &str) -> bool {
    let s = raw.trim();
    s.len() == 10 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// MARC21 / EPUB 3 contributor record with relator role and optional authority reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contributor {
    /// Display name (e.g. `"Knuth, Donald Ervin"` or `"Donald E. Knuth"`).
    pub name: String,
    /// Relator role (`author`, `editor`, `translator`, `illustrator`, `narrator`, `compiler`, `contributor`, `commentator`, `adapter`).
    #[serde(default = "default_contributor_role")]
    pub role: String,
    /// Optional alphabetical filing form (`file-as`, e.g. `"Knuth, Donald E."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_as: Option<String>,
    /// Optional authority control ID (LCNAF, VIAF, ISNI, ORCID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_id: Option<String>,
}

fn default_contributor_role() -> String {
    "author".to_string()
}

/// EPUB 3 `belongs-to-collection` / Calibre series metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesInfo {
    /// Series or multi-volume set title.
    pub name: String,
    /// Optional volume/group position (e.g. `"1"`, `"2.5"`, `"IV"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    /// Optional EPUB 3 `collection-type` (`"series"` or `"set"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_type: Option<String>,
}

/// Controlled vocabulary authority for a subject heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectScheme {
    /// Library of Congress Subject Headings (`LCSH`).
    Lcsh,
    /// Book Industry Standards and Communications (`BISAC`).
    Bisac,
    /// EDItEUR Thema global book trade subject scheme.
    Thema,
    /// Dewey Decimal Classification (`DDC`).
    Dewey,
    /// Medical Subject Headings (`MeSH`).
    Mesh,
    /// Free-text or author-supplied subject keyword.
    #[default]
    Keyword,
}

/// Subject heading entry with authority scheme and optional linked-data URI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectHeading {
    /// Subject term or heading (e.g. `"Rust (Computer program language)"`).
    pub heading: String,
    /// Authority vocabulary (`lcsh`, `bisac`, `thema`, `dewey`, `mesh`, `keyword`).
    #[serde(default)]
    pub scheme: SubjectScheme,
    /// Optional authority URI (for example `https://id.loc.gov/authorities/subjects/...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

/// Ubiquitous digital-publishing bibliographic metadata (EPUB 3 OPF / Dublin Core / ONIX / MARC21 / Calibre).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishingMetadata {
    /// Standard identifiers (`ISBN-13`, `ISBN-10`, `ASIN`, `DOI`, `ISSN`, `LCCN`, `OCLC`, EPUB UID, URI).
    #[serde(default, skip_serializing_if = "BibliographicIds::is_empty")]
    pub ids: BibliographicIds,
    /// Subtitle or remainder of title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Filing / sort title (`calibre:title_sort` or EPUB `file-as`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_title: Option<String>,
    /// Uniform / standardized title for classic or translated works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniform_title: Option<String>,
    /// Structured contributors with roles (authors, editors, translators, narrators, illustrators).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributors: Vec<Contributor>,
    /// Publisher name (`dc:publisher`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Imprint or publishing division.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imprint: Option<String>,
    /// Place of publication (LC imprint line, e.g. `"Cambridge, Mass."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_place: Option<String>,
    /// Publication date (`YYYY`, `YYYY-MM`, or ISO-8601 `YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    /// Edition statement (e.g. `"2nd ed."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    /// BCP-47 / ISO 639 language tag (e.g. `"en"`, `"en-US"`, `"ja"`).
    #[serde(default = "default_pub_language")]
    pub language: String,
    /// Original language when this item is a translation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_language: Option<String>,
    /// Series or multi-volume collection membership (`belongs-to-collection`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesInfo>,
    /// Controlled and keyword subject headings (`LCSH`, `BISAC`, `Thema`, `Dewey`, `MeSH`, `Keyword`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<SubjectHeading>,
    /// Dewey Decimal Classification number (e.g. `"005.13/3"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dewey_decimal: Option<String>,
    /// BISAC subject codes (e.g. `"COM051010"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bisac_codes: Vec<String>,
    /// Thema subject codes (e.g. `"UMX"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thema_codes: Vec<String>,
    /// Synopsis, abstract, or publisher blurb (`dc:description`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Rights or license notice (`dc:rights`, SPDX expression, or copyright line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<String>,
    /// Print-equivalent page count or collation extent (e.g. `"xiv, 412 p."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<String>,
    /// EPUB Accessibility 1.1 `schema:accessibilitySummary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility_summary: Option<String>,
}

fn default_pub_language() -> String {
    "en".to_string()
}

impl PublishingMetadata {
    /// Return `true` when all optional fields are empty and language is default `"en"`.
    #[must_use]
    pub fn is_default_empty(&self) -> bool {
        self.ids.is_empty()
            && self.subtitle.is_none()
            && self.sort_title.is_none()
            && self.uniform_title.is_none()
            && self.contributors.is_empty()
            && self.publisher.is_none()
            && self.imprint.is_none()
            && self.publication_place.is_none()
            && self.published_date.is_none()
            && self.edition.is_none()
            && (self.language.is_empty() || self.language == "en")
            && self.original_language.is_none()
            && self.series.is_none()
            && self.subjects.is_empty()
            && self.dewey_decimal.is_none()
            && self.bisac_codes.is_empty()
            && self.thema_codes.is_empty()
            && self.description.is_none()
            && self.rights.is_none()
            && self.extent.is_none()
            && self.accessibility_summary.is_none()
    }

    /// Merge missing bibliographic fields from `fallback` into `self` so re-scans never strip metadata.
    pub fn merge_missing_from(&mut self, fallback: &Self) {
        self.ids.merge_missing_from(&fallback.ids);
        if self.subtitle.is_none() {
            self.subtitle = fallback.subtitle.clone();
        }
        if self.sort_title.is_none() {
            self.sort_title = fallback.sort_title.clone();
        }
        if self.uniform_title.is_none() {
            self.uniform_title = fallback.uniform_title.clone();
        }
        for c in &fallback.contributors {
            if !self
                .contributors
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(&c.name) && x.role == c.role)
            {
                self.contributors.push(c.clone());
            }
        }
        if self.publisher.is_none() {
            self.publisher = fallback.publisher.clone();
        }
        if self.imprint.is_none() {
            self.imprint = fallback.imprint.clone();
        }
        if self.publication_place.is_none() {
            self.publication_place = fallback.publication_place.clone();
        }
        if self.published_date.is_none() {
            self.published_date = fallback.published_date.clone();
        }
        if self.edition.is_none() {
            self.edition = fallback.edition.clone();
        }
        if (self.language.is_empty() || self.language == "en") && !fallback.language.is_empty() {
            self.language = fallback.language.clone();
        }
        if self.original_language.is_none() {
            self.original_language = fallback.original_language.clone();
        }
        if self.series.is_none() {
            self.series = fallback.series.clone();
        }
        for subj in &fallback.subjects {
            if !self
                .subjects
                .iter()
                .any(|s| s.heading.eq_ignore_ascii_case(&subj.heading))
            {
                self.subjects.push(subj.clone());
            }
        }
        if self.dewey_decimal.is_none() {
            self.dewey_decimal = fallback.dewey_decimal.clone();
        }
        for code in &fallback.bisac_codes {
            if !self
                .bisac_codes
                .iter()
                .any(|c| c.eq_ignore_ascii_case(code))
            {
                self.bisac_codes.push(code.clone());
            }
        }
        for code in &fallback.thema_codes {
            if !self
                .thema_codes
                .iter()
                .any(|c| c.eq_ignore_ascii_case(code))
            {
                self.thema_codes.push(code.clone());
            }
        }
        if self.description.is_none() {
            self.description = fallback.description.clone();
        }
        if self.rights.is_none() {
            self.rights = fallback.rights.clone();
        }
        if self.extent.is_none() {
            self.extent = fallback.extent.clone();
        }
        if self.accessibility_summary.is_none() {
            self.accessibility_summary = fallback.accessibility_summary.clone();
        }
    }

    /// Extract a 4-digit publication year when `published_date` begins with digits `YYYY`.
    #[must_use]
    pub fn publication_year(&self) -> Option<u16> {
        let raw = self.published_date.as_deref()?.trim();
        let digits: String = raw.chars().take(4).collect();
        if digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()) {
            digits.parse::<u16>().ok()
        } else {
            None
        }
    }
}

/// Mandatory cryptographic and source provenance retained on every cataloged document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProvenanceRecord {
    /// Unix epoch seconds when the item was first ingested into this library.
    #[serde(default)]
    pub ingested_at_epoch_secs: u64,
    /// Unix epoch seconds of the most recent metadata refresh.
    #[serde(default)]
    pub updated_at_epoch_secs: u64,
    /// Lowercase 64-character hex SHA-256 of the raw source file bytes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_sha256: String,
    /// Lowercase 64-character hex BLAKE3 of the raw source file bytes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_blake3: String,
    /// Source URI (`file://...`, `okf://...`, `obsidian://...`, `opds://...`, `osm://...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_uri: Option<String>,
    /// Canonical IANA MIME media type for the source file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_media_type: String,
    /// Producer tool and version that recorded this provenance (e.g. `"ga-library/0.1.0"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ingested_by: String,
    /// Acquisition channel (`"local-file"`, `"okf-bundle"`, `"obsidian-vault"`, `"lc-archive"`, `"calibre"`, `"opds"`, `"osm-edge"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub acquisition_channel: String,
    /// Ordered derivation lineage (`wasDerivedFrom` hashes, URLs, or KO IDs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lineage: Vec<String>,
    /// Lossless bag preserving EVERY unrecognized source metadata key/value verbatim.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub raw_metadata: BTreeMap<String, Value>,
}

impl ProvenanceRecord {
    /// Construct a fresh provenance record from raw source bytes and path.
    #[must_use]
    pub fn from_bytes(bytes: &[u8], path: &Path, format: MediaFormat, channel: &str) -> Self {
        let now = now_epoch_secs();
        let blake3_hex = blake3::hash(bytes).to_hex().to_string();
        Self {
            ingested_at_epoch_secs: now,
            updated_at_epoch_secs: now,
            source_sha256: sha256_hex(bytes),
            source_blake3: blake3_hex,
            source_uri: Some(format!("file://{}", path.display())),
            source_media_type: format.mime_type().to_string(),
            ingested_by: format!("ga-library/{}", crate::VERSION),
            acquisition_channel: channel.to_string(),
            lineage: Vec::new(),
            raw_metadata: BTreeMap::new(),
        }
    }

    /// Return `true` when this provenance record has no hashes, URI, or raw metadata.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.source_sha256.is_empty()
            && self.source_blake3.is_empty()
            && self.source_uri.is_none()
            && self.raw_metadata.is_empty()
            && self.lineage.is_empty()
    }

    /// Merge missing provenance and raw metadata from an existing entry so metadata is never lost.
    pub fn merge_preserved_from(&mut self, prev: &Self) {
        if prev.ingested_at_epoch_secs > 0
            && (self.ingested_at_epoch_secs == 0
                || prev.ingested_at_epoch_secs < self.ingested_at_epoch_secs)
        {
            self.ingested_at_epoch_secs = prev.ingested_at_epoch_secs;
        }
        if self.updated_at_epoch_secs == 0 {
            self.updated_at_epoch_secs = prev.updated_at_epoch_secs;
        }
        if self.source_sha256.is_empty() {
            self.source_sha256 = prev.source_sha256.clone();
        }
        if self.source_blake3.is_empty() {
            self.source_blake3 = prev.source_blake3.clone();
        }
        if self.source_uri.is_none() {
            self.source_uri = prev.source_uri.clone();
        }
        if self.source_media_type.is_empty() {
            self.source_media_type = prev.source_media_type.clone();
        }
        if self.ingested_by.is_empty() {
            self.ingested_by = prev.ingested_by.clone();
        }
        if self.acquisition_channel.is_empty() {
            self.acquisition_channel = prev.acquisition_channel.clone();
        }
        for item in &prev.lineage {
            if !self.lineage.iter().any(|x| x == item) {
                self.lineage.push(item.clone());
            }
        }
        for (k, v) in &prev.raw_metadata {
            self.raw_metadata
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
    }
}
