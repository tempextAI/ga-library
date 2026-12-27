//! Application-agnostic catalog item identifiers, media formats, and input descriptors.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::metadata::{ProvenanceRecord, PublishingMetadata};

/// Supported document, book, comic, audio, knowledge-bundle, and vault extensions scanned by default.
pub const SUPPORTED_ITEM_EXTENSIONS: &[&str] = &[
    "epub",
    "pdf",
    "mobi",
    "azw",
    "azw3",
    "kfx",
    "fb2",
    "cbz",
    "daisy",
    "opf",
    "audiobook",
    "lpf",
    "divina",
    "md",
    "markdown",
    "canvas",
    "html",
    "htm",
    "txt",
    "docx",
    "odt",
];

/// Content-addressed BLAKE3 identifier for any cataloged library item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ItemId(String);

impl ItemId {
    /// Compute a deterministic `blake3:<hex>` identifier from raw bytes.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let digest = blake3::hash(bytes).to_hex();
        Self(format!("blake3:{digest}"))
    }

    /// Construct from an existing identifier string (validating non-empty input).
    pub fn parse(raw: impl Into<String>) -> Option<Self> {
        let s = raw.into();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Self(trimmed.to_string()))
        }
    }

    /// Borrow the wire string representation (`blake3:...`).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ItemId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Source publication, knowledge bundle, or media format understood across Genesis library applications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaFormat {
    /// EPUB 2 / 3 publication.
    Epub,
    /// Portable Document Format.
    Pdf,
    /// Legacy Kindle MOBI.
    Mobi,
    /// Kindle KF8 / AZW3.
    Azw3,
    /// Kindle KFX.
    Kfx,
    /// CommonMark / GitHub-Flavored Markdown document.
    #[default]
    Markdown,
    /// Google Open Knowledge Format (OKF) typed concept or bundle document.
    Okf,
    /// Obsidian Vault Markdown note with properties, tags, and wikilinks.
    ObsidianNote,
    /// Obsidian JSON Canvas (`.canvas`) spatial knowledge graph.
    ObsidianCanvas,
    /// Sanitized HTML document or web clip.
    Html,
    /// Plain UTF-8 / UTF-16 text.
    PlainText,
    /// OOXML Word document.
    Docx,
    /// OpenDocument Text.
    Odt,
    /// FictionBook 2.0 XML.
    Fb2,
    /// Comic Book ZIP archive.
    Cbz,
    /// DAISY 2.02 / 3 Digital Talking Book or standalone OPF package.
    Daisy,
    /// W3C or Readium Audiobook package.
    Audiobook,
    /// DiViNa digital visual narrative.
    DiViNa,
}

impl MediaFormat {
    /// Infer a [`MediaFormat`] from a file path's extension.
    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("epub") => Self::Epub,
            Some("pdf") => Self::Pdf,
            Some("mobi" | "azw") => Self::Mobi,
            Some("azw3") => Self::Azw3,
            Some("kfx") => Self::Kfx,
            Some("canvas") => Self::ObsidianCanvas,
            Some("html" | "htm") => Self::Html,
            Some("txt") => Self::PlainText,
            Some("docx") => Self::Docx,
            Some("odt") => Self::Odt,
            Some("fb2") => Self::Fb2,
            Some("cbz") => Self::Cbz,
            Some("daisy" | "opf") => Self::Daisy,
            Some("audiobook" | "lpf") => Self::Audiobook,
            Some("divina") => Self::DiViNa,
            _ => Self::Markdown,
        }
    }

    /// Short uppercase badge printed on book jackets, cards, and metadata tables.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        self.label()
    }

    /// Short uppercase label printed on book jackets, filters, and metadata tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Epub => "EPUB",
            Self::Pdf => "PDF",
            Self::Mobi => "MOBI",
            Self::Azw3 => "AZW3",
            Self::Kfx => "KFX",
            Self::Markdown => "MD",
            Self::Okf => "OKF",
            Self::ObsidianNote => "NOTE",
            Self::ObsidianCanvas => "CANVAS",
            Self::Html => "HTML",
            Self::PlainText => "TXT",
            Self::Docx => "DOCX",
            Self::Odt => "ODT",
            Self::Fb2 => "FB2",
            Self::Cbz => "CBZ",
            Self::Daisy => "DAISY",
            Self::Audiobook => "AUDIO",
            Self::DiViNa => "DIVINA",
        }
    }

    /// Canonical IANA / digital-publishing MIME media type.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Epub => "application/epub+zip",
            Self::Pdf => "application/pdf",
            Self::Mobi => "application/x-mobipocket-ebook",
            Self::Azw3 => "application/vnd.amazon.ebook",
            Self::Kfx => "application/vnd.amazon.kfx",
            Self::Markdown | Self::Okf | Self::ObsidianNote => "text/markdown; charset=utf-8",
            Self::ObsidianCanvas => "application/vnd.obsidian.canvas+json",
            Self::Html => "text/html; charset=utf-8",
            Self::PlainText => "text/plain; charset=utf-8",
            Self::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Self::Odt => "application/vnd.oasis.opendocument.text",
            Self::Fb2 => "application/x-fictionbook+xml",
            Self::Cbz => "application/vnd.comicbook+zip",
            Self::Daisy => "application/oebps-package+xml",
            Self::Audiobook => "application/audiobook+zip",
            Self::DiViNa => "application/divina+zip",
        }
    }
}

/// Application-agnostic metadata input for registering any file or publication in [`crate::LibraryStore`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryItemInput {
    /// Stable content-addressed identifier.
    pub item_id: ItemId,
    /// Display title.
    pub title: String,
    /// Primary author or creator list.
    #[serde(default)]
    pub authors: Vec<String>,
    /// BCP-47 language tag (for example `"en"` or `"en-US"`).
    #[serde(default = "default_lang")]
    pub language: String,
    /// Detected media format.
    pub source_format: MediaFormat,
    /// Absolute local path to the source file.
    pub source_path: PathBuf,
    /// File size in bytes.
    pub file_size_bytes: u64,
    /// Optional word count estimate.
    #[serde(default)]
    pub word_count: usize,
    /// Optional chapter or section count.
    #[serde(default)]
    pub section_count: usize,
    /// Optional initial tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional initial collections.
    #[serde(default)]
    pub collections: Vec<String>,
    /// Optional Library of Congress section code (`A`–`Z`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lc_section: Option<String>,
    /// Optional Library of Congress call number (for example `"QA76.73 .R87 2026"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_number: Option<String>,
    /// Optional origin descriptor (for example `"local"`, `"okf-bundle"`, `"obsidian-vault"`, `"lc-archive"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_origin: Option<String>,
    /// True when synchronized audio/text overlays exist.
    #[serde(default)]
    pub has_media_overlays: bool,
    /// Preferred visual theme or skin ID stored alongside the item.
    #[serde(default = "default_skin_id")]
    pub skin_id: String,
    /// Digital-publishing bibliographic metadata (ISBN, ASIN, DOI, publisher, series, subjects, rights).
    #[serde(default, skip_serializing_if = "PublishingMetadata::is_default_empty")]
    pub publishing: PublishingMetadata,
    /// Cryptographic and raw-key provenance retained for every document.
    #[serde(default, skip_serializing_if = "ProvenanceRecord::is_empty")]
    pub provenance: ProvenanceRecord,
}

fn default_lang() -> String {
    "en".to_string()
}

fn default_skin_id() -> String {
    "atelier-folio".to_string()
}
