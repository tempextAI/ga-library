//! Persistent per-document-type external application opener settings (`settings.json`).
//!
//! Routes every primary document type (`Ebook`, `Pdf`, `Markdown`, `Comic`,
//! `Audiobook`, `Document`) to a configured host application, defaulting to
//! `"ga-reader"` out of the box with zero required setup (`Axiom 0`).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::MediaFormat;

#[path = "openers_macos.rs"]
mod macos;

pub use macos::{
    DEFAULT_GENESIS_APPS_DIR_NAME, GA_LIBRARY_BUNDLE_ID, GA_READER_BUNDLE_ID,
    QUIET_NOTES_BUNDLE_ID, default_genesis_apps_dir_from, is_valid_bundle_id,
    known_macos_bundle_id, lookup_launch_services_bundles, macos_app_env_keys,
    resolve_macos_app_bundle, resolve_macos_app_bundle_with_sources,
};

/// Default external opener application for every primary document type.
pub const DEFAULT_OPENER_APP: &str = "ga-reader";

/// Special app sentinel requesting the operating system's default file handler.
pub const SYSTEM_DEFAULT_OPENER: &str = "system";

/// Schema version for persisted opener settings (`settings.json`).
pub const OPENER_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Built-in preset cycle offered by interactive desktop settings UIs.
pub const OPENER_PRESET_APPS: &[&str] = &[
    DEFAULT_OPENER_APP,
    "Preview",
    "Obsidian",
    "Genesis Quiet Notes",
    SYSTEM_DEFAULT_OPENER,
];

/// Primary document type buckets that each route to a configured opener application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryDocumentType {
    /// Reflowable ebooks (`EPUB`, `MOBI`, `AZW3`, `KFX`, `FB2`).
    Ebook,
    /// Portable Document Format books, papers, and print magazines (`PDF`).
    Pdf,
    /// Markdown documents, Obsidian notes, and Google OKF folios (`MD`, `OKF`, `ObsidianNote`).
    Markdown,
    /// Visual narratives and comics (`CBZ`, `DiViNa`).
    Comic,
    /// Spoken-word audiobooks and DAISY talking books (`Audiobook`, `Daisy`).
    Audiobook,
    /// Web clips, plain text, office manuscripts, and canvases (`HTML`, `TXT`, `DOCX`, `ODT`, `Canvas`).
    Document,
}

impl PrimaryDocumentType {
    /// Ordered canonical list of all primary document types.
    pub const ALL: [Self; 6] = [
        Self::Ebook,
        Self::Pdf,
        Self::Markdown,
        Self::Comic,
        Self::Audiobook,
        Self::Document,
    ];

    /// Classify any [`MediaFormat`] into its primary document type.
    #[must_use]
    pub const fn from_media_format(format: MediaFormat) -> Self {
        match format {
            MediaFormat::Epub
            | MediaFormat::Mobi
            | MediaFormat::Azw3
            | MediaFormat::Kfx
            | MediaFormat::Fb2 => Self::Ebook,
            MediaFormat::Pdf => Self::Pdf,
            MediaFormat::Markdown | MediaFormat::Okf | MediaFormat::ObsidianNote => Self::Markdown,
            MediaFormat::Cbz | MediaFormat::DiViNa => Self::Comic,
            MediaFormat::Audiobook | MediaFormat::Daisy => Self::Audiobook,
            MediaFormat::Html
            | MediaFormat::PlainText
            | MediaFormat::Docx
            | MediaFormat::Odt
            | MediaFormat::ObsidianCanvas => Self::Document,
        }
    }

    /// Parse a primary document type name or common format alias.
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ebook" | "ebooks" | "book" | "books" | "epub" | "mobi" | "azw3" | "kfx" | "fb2" => {
                Some(Self::Ebook)
            }
            "pdf" | "magazine" | "magazines" | "periodical" => Some(Self::Pdf),
            "markdown" | "md" | "okf" | "obsidian" | "note" | "notes" => Some(Self::Markdown),
            "comic" | "comics" | "cbz" | "divina" | "manga" => Some(Self::Comic),
            "audiobook" | "audiobooks" | "audio" | "daisy" => Some(Self::Audiobook),
            "document" | "documents" | "doc" | "docs" | "html" | "txt" | "docx" | "odt"
            | "canvas" => Some(Self::Document),
            _ => None,
        }
    }

    /// Stable machine-readable wire identifier.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Ebook => "ebook",
            Self::Pdf => "pdf",
            Self::Markdown => "markdown",
            Self::Comic => "comic",
            Self::Audiobook => "audiobook",
            Self::Document => "document",
        }
    }

    /// Concise display label for UI rows and CLI tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ebook => "Ebooks",
            Self::Pdf => "PDF & Magazines",
            Self::Markdown => "Markdown & OKF",
            Self::Comic => "Comics",
            Self::Audiobook => "Audiobooks",
            Self::Document => "Documents",
        }
    }

    /// Short summary of included formats for settings drawers and CLI help.
    #[must_use]
    pub const fn extensions_summary(self) -> &'static str {
        match self {
            Self::Ebook => "EPUB, MOBI, AZW3, KFX, FB2",
            Self::Pdf => "PDF books, papers, print magazines",
            Self::Markdown => "MD, OKF bundles, Obsidian notes",
            Self::Comic => "CBZ, DiViNa visual editions",
            Self::Audiobook => "Audiobook, DAISY talking books",
            Self::Document => "HTML, TXT, DOCX, ODT, Canvas",
        }
    }
}

/// Concrete command specification resolved for opening one local document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenerLaunchSpec {
    /// Primary document type bucket used for lookup.
    pub doc_type: PrimaryDocumentType,
    /// Configured application name, `.app` bundle path, executable path, or `"system"`.
    pub configured_app: String,
    /// Host executable to spawn (for example `"open"` on macOS or a direct binary path).
    pub program: String,
    /// Exact argument list passed to `program`.
    pub args: Vec<String>,
}

/// Persistent per-primary-document-type external opener configuration (`settings.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenerSettings {
    /// Schema version (`1`).
    #[serde(default = "default_schema_version")]
    pub version: u32,
    /// Fallback application when a primary type entry is absent (`"ga-reader"`).
    #[serde(default = "default_opener_app")]
    pub default_app: String,
    /// Per-primary-document-type opener applications (all default to `"ga-reader"`).
    #[serde(default = "default_primary_apps")]
    pub primary_apps: BTreeMap<PrimaryDocumentType, String>,
}

impl Default for OpenerSettings {
    fn default() -> Self {
        Self {
            version: OPENER_SETTINGS_SCHEMA_VERSION,
            default_app: default_opener_app(),
            primary_apps: default_primary_apps(),
        }
    }
}

impl OpenerSettings {
    /// Ensure every [`PrimaryDocumentType`] has an explicit, non-empty entry
    /// (backfilling missing or blank keys from `default_app` or `"ga-reader"`).
    pub fn normalize(&mut self) {
        self.version = OPENER_SETTINGS_SCHEMA_VERSION;
        let trimmed_default = self.default_app.trim();
        if trimmed_default.is_empty() {
            self.default_app = DEFAULT_OPENER_APP.to_string();
        } else if trimmed_default.len() != self.default_app.len() {
            self.default_app = trimmed_default.to_string();
        }
        let fallback = self.default_app.clone();
        for doc_type in PrimaryDocumentType::ALL {
            let entry = self
                .primary_apps
                .entry(doc_type)
                .or_insert_with(|| fallback.clone());
            let clean = entry.trim();
            if clean.is_empty() {
                *entry = fallback.clone();
            } else if clean.len() != entry.len() {
                *entry = clean.to_string();
            }
        }
    }

    /// Validate `default_app` and every configured entry in `primary_apps` without
    /// silently replacing blank strings or accepting control characters.
    pub fn validate(&self) -> Result<(), LibraryError> {
        let _ = validate_app_name(self.default_app.clone(), "OpenerSettings::default_app")?;
        for (doc_type, app) in &self.primary_apps {
            let _ = validate_app_name(
                app.clone(),
                &format!("OpenerSettings::primary_apps.{}", doc_type.wire_name()),
            )?;
        }
        Ok(())
    }

    /// Resolve the configured opener application for a primary document type.
    #[must_use]
    pub fn app_for_type(&self, doc_type: PrimaryDocumentType) -> &str {
        self.primary_apps
            .get(&doc_type)
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let d = self.default_app.trim();
                if d.is_empty() { DEFAULT_OPENER_APP } else { d }
            })
    }

    /// Resolve the configured opener application for a specific [`MediaFormat`].
    #[must_use]
    pub fn app_for_format(&self, format: MediaFormat) -> &str {
        self.app_for_type(PrimaryDocumentType::from_media_format(format))
    }

    /// Set the opener application for one primary document type.
    pub fn set_app_for_type(
        &mut self,
        doc_type: PrimaryDocumentType,
        app: impl Into<String>,
    ) -> Result<(), LibraryError> {
        let validated = validate_app_name(app.into(), "OpenerSettings::set_app_for_type")?;
        self.primary_apps.insert(doc_type, validated);
        Ok(())
    }

    /// Set the fallback default opener application.
    pub fn set_default_app(&mut self, app: impl Into<String>) -> Result<(), LibraryError> {
        let validated = validate_app_name(app.into(), "OpenerSettings::set_default_app")?;
        self.default_app = validated;
        Ok(())
    }

    /// Cycle one primary document type to the next preset application
    /// (`ga-reader` -> `Preview` -> `Obsidian` -> `Genesis Quiet Notes` -> `system` -> `ga-reader`).
    pub fn cycle_app_for_type(&mut self, doc_type: PrimaryDocumentType) -> &str {
        let current = self.app_for_type(doc_type).to_string();
        let next = OPENER_PRESET_APPS
            .iter()
            .position(|preset| preset.eq_ignore_ascii_case(&current))
            .map_or(DEFAULT_OPENER_APP, |idx| {
                OPENER_PRESET_APPS[(idx + 1) % OPENER_PRESET_APPS.len()]
            });
        self.primary_apps.insert(doc_type, next.to_string());
        self.app_for_type(doc_type)
    }

    /// Reset a single primary document type back to [`DEFAULT_OPENER_APP`] (`"ga-reader"`).
    pub fn reset_type(&mut self, doc_type: PrimaryDocumentType) {
        self.primary_apps
            .insert(doc_type, DEFAULT_OPENER_APP.to_string());
    }

    /// Reset `default_app` and all primary document types back to [`DEFAULT_OPENER_APP`] (`"ga-reader"`).
    pub fn reset_all(&mut self) {
        *self = Self::default();
    }

    /// Build the exact host command specification to open `path` with the
    /// configured application for `format`.
    #[must_use]
    pub fn build_launch_spec(&self, format: MediaFormat, path: &Path) -> OpenerLaunchSpec {
        let doc_type = PrimaryDocumentType::from_media_format(format);
        let configured_app = self.app_for_type(doc_type).to_string();
        let path_str = path.display().to_string();
        build_platform_launch_spec(doc_type, configured_app, path_str)
    }
}

fn build_platform_launch_spec(
    doc_type: PrimaryDocumentType,
    configured_app: String,
    path_str: String,
) -> OpenerLaunchSpec {
    #[cfg(target_os = "macos")]
    {
        let explicit_override = macos::read_explicit_app_env_override(&configured_app);
        let genesis_apps_dir = macos::non_empty_env_path("GENESIS_APPS_DIR");
        let home_dir = macos::non_empty_env_path("HOME");
        macos::build_macos_launch_spec_with_sources(
            doc_type,
            configured_app,
            path_str,
            explicit_override.as_deref(),
            lookup_launch_services_bundles,
            genesis_apps_dir.as_deref(),
            home_dir.as_deref(),
            &[Path::new("/Applications")],
        )
    }

    #[cfg(not(target_os = "macos"))]
    {
        let ga_reader = macos::is_ga_reader_app(&configured_app);
        if configured_app.eq_ignore_ascii_case(SYSTEM_DEFAULT_OPENER) {
            return OpenerLaunchSpec {
                doc_type,
                configured_app,
                program: "xdg-open".to_string(),
                args: vec![path_str],
            };
        }
        let args = if ga_reader {
            vec!["gui".to_string(), path_str]
        } else {
            vec![path_str]
        };
        OpenerLaunchSpec {
            doc_type,
            configured_app: configured_app.clone(),
            program: configured_app,
            args,
        }
    }
}

fn validate_app_name(raw: String, context: &str) -> Result<String, LibraryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: "application name or path must not be empty".to_string(),
        });
    }
    if trimmed
        .chars()
        .any(|c| c == '\0' || c == '\n' || c == '\r' || c.is_control())
    {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: "application name must not contain control characters".to_string(),
        });
    }
    Ok(trimmed.to_string())
}

const fn default_schema_version() -> u32 {
    OPENER_SETTINGS_SCHEMA_VERSION
}

fn default_opener_app() -> String {
    DEFAULT_OPENER_APP.to_string()
}

fn default_primary_apps() -> BTreeMap<PrimaryDocumentType, String> {
    PrimaryDocumentType::ALL
        .into_iter()
        .map(|doc_type| (doc_type, DEFAULT_OPENER_APP.to_string()))
        .collect()
}

#[cfg(test)]
#[path = "openers_tests.rs"]
mod tests;
