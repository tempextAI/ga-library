//! Self-contained TOML settings storage, dotted-key editor, and theme palette catalog.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

/// Canonical settings file name.
pub const SETTINGS_FILE: &str = "settings.toml";

/// Re-export `toml` crate for dotted-key typed values.
pub use toml;

/// Errors returned while loading, validating, or saving `settings.toml`.
#[derive(Debug, Error)]
pub enum Error {
    /// Filesystem I/O failure.
    #[error("settings I/O error at {path}: {source}")]
    Io {
        /// Target file path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// TOML parse or deserialize error.
    #[error("settings parse error at {path}: {message}")]
    Parse {
        /// Target file path.
        path: PathBuf,
        /// Parser diagnostic.
        message: String,
    },
    /// TOML serialization failure.
    #[error("settings serialization error: {0}")]
    Serialize(String),
    /// Unknown dotted key path.
    #[error("unknown settings key: {0}")]
    Key(String),
    /// Semantic validation error on a setting value.
    #[error("invalid value for '{key}': {reason}")]
    Invalid {
        /// Dotted key path.
        key: String,
        /// Failure detail.
        reason: String,
    },
}

impl From<toml::ser::Error> for Error {
    fn from(err: toml::ser::Error) -> Self {
        Self::Serialize(err.to_string())
    }
}

/// Application storage identity for default OS configuration directory lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppId {
    /// Human display name.
    pub name: &'static str,
    /// Reverse-DNS bundle identifier.
    pub id: &'static str,
    /// XDG directory slug.
    pub xdg: &'static str,
    /// Environment variable override for config directory.
    pub env: &'static str,
}

impl AppId {
    /// Resolve the default OS `settings.toml` path for this application.
    pub fn settings_path(&self) -> Result<PathBuf, Error> {
        if let Ok(raw) = std::env::var(self.env) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join(SETTINGS_FILE));
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(home) = std::env::var("HOME") {
                return Ok(PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join(self.name)
                    .join(SETTINGS_FILE));
            }
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return Ok(PathBuf::from(xdg).join(self.xdg).join(SETTINGS_FILE));
        }
        if let Ok(home) = std::env::var("HOME") {
            return Ok(PathBuf::from(home)
                .join(".config")
                .join(self.xdg)
                .join(SETTINGS_FILE));
        }
        Ok(PathBuf::from(".").join(SETTINGS_FILE))
    }
}

/// Appearance polarity selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Light mode.
    Light,
    /// Dark mode.
    #[default]
    Dark,
    /// Follow operating system appearance.
    System,
}

/// Shared appearance configuration section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// Active light, dark, or system mode.
    pub mode: ThemeMode,
    /// Theme identifier used in light mode.
    pub light_theme: String,
    /// Theme identifier used in dark mode.
    pub dark_theme: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Dark,
            light_theme: "flexoki-light".to_string(),
            dark_theme: "espresso-oak".to_string(),
        }
    }
}

/// Shared loopback HTTP API configuration section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Api {
    /// Loopback bind address.
    pub bind: String,
    /// TCP port.
    pub port: u16,
    /// Optional environment variable name carrying a bearer token.
    pub token_env: String,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".to_string(),
            port: 47820,
            token_env: String::new(),
        }
    }
}

/// 8-bit sRGB triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Resolved theme color palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// True when the palette targets dark backgrounds.
    pub dark: bool,
    /// Primary background color.
    pub bg: Rgb,
    /// Secondary background color.
    pub bg2: Rgb,
    /// Elevated surface color.
    pub ui: Rgb,
    /// Secondary surface color.
    pub ui2: Rgb,
    /// Border / divider color.
    pub ui3: Rgb,
    /// Primary text color.
    pub tx: Rgb,
    /// Secondary text color.
    pub tx2: Rgb,
    /// Muted text color.
    pub tx3: Rgb,
    /// Primary accent color.
    pub accent: Rgb,
    /// Soft accent highlight.
    pub accent_100: Rgb,
    /// Deep accent shade.
    pub accent_900: Rgb,
    /// Error / danger indicator.
    pub danger: Rgb,
}

const BUILTIN_THEMES: &[(&str, bool, Rgb, Rgb)] = &[
    ("paper-light", false, Rgb(250, 248, 243), Rgb(175, 65, 42)),
    ("slate-dark", true, Rgb(20, 24, 28), Rgb(208, 102, 68)),
    ("flexoki-light", false, Rgb(255, 252, 240), Rgb(175, 48, 41)),
    ("flexoki-dark", true, Rgb(16, 15, 15), Rgb(209, 77, 65)),
    ("nord", true, Rgb(46, 52, 64), Rgb(136, 192, 208)),
    ("rose-pine", true, Rgb(25, 23, 36), Rgb(235, 111, 146)),
    (
        "catppuccin-mocha",
        true,
        Rgb(30, 30, 46),
        Rgb(203, 166, 247),
    ),
    ("tokyo-night", true, Rgb(26, 27, 38), Rgb(122, 162, 247)),
    ("gruvbox-dark", true, Rgb(40, 40, 40), Rgb(215, 153, 33)),
    (
        "solarized-light",
        false,
        Rgb(253, 246, 227),
        Rgb(38, 139, 210),
    ),
    ("solarized-dark", true, Rgb(0, 43, 54), Rgb(38, 139, 210)),
    ("dracula", true, Rgb(40, 42, 54), Rgb(189, 147, 249)),
    ("one-dark", true, Rgb(40, 44, 52), Rgb(97, 175, 239)),
    (
        "high-contrast-light",
        false,
        Rgb(255, 255, 255),
        Rgb(0, 82, 204),
    ),
    (
        "high-contrast-dark",
        true,
        Rgb(10, 10, 12),
        Rgb(102, 178, 255),
    ),
];

/// Return all built-in theme identifiers and dark-mode flags.
#[must_use]
pub fn themes() -> Vec<(&'static str, bool)> {
    BUILTIN_THEMES
        .iter()
        .map(|(id, dark, _, _)| (*id, *dark))
        .collect()
}

impl Palette {
    /// Resolve a named built-in palette with sensible light/dark fallback.
    #[must_use]
    pub fn named(name: &str, dark_fallback: bool) -> Self {
        let found = BUILTIN_THEMES
            .iter()
            .find(|(id, _, _, _)| id.eq_ignore_ascii_case(name));
        let (dark, bg, accent) = match found {
            Some((_, d, b, a)) => (*d, *b, *a),
            None if dark_fallback => (true, Rgb(20, 24, 28), Rgb(208, 102, 68)),
            None => (false, Rgb(255, 252, 240), Rgb(175, 48, 41)),
        };
        if dark {
            Self {
                dark: true,
                bg,
                bg2: Rgb(
                    bg.0.saturating_add(8),
                    bg.1.saturating_add(8),
                    bg.2.saturating_add(8),
                ),
                ui: Rgb(
                    bg.0.saturating_add(16),
                    bg.1.saturating_add(16),
                    bg.2.saturating_add(16),
                ),
                ui2: Rgb(
                    bg.0.saturating_add(28),
                    bg.1.saturating_add(28),
                    bg.2.saturating_add(28),
                ),
                ui3: Rgb(
                    bg.0.saturating_add(44),
                    bg.1.saturating_add(44),
                    bg.2.saturating_add(44),
                ),
                tx: Rgb(238, 236, 230),
                tx2: Rgb(176, 172, 164),
                tx3: Rgb(128, 124, 116),
                accent,
                accent_100: Rgb(224, 176, 92),
                accent_900: Rgb(54, 28, 22),
                danger: Rgb(209, 77, 65),
            }
        } else {
            Self {
                dark: false,
                bg,
                bg2: Rgb(
                    bg.0.saturating_sub(8),
                    bg.1.saturating_sub(8),
                    bg.2.saturating_sub(8),
                ),
                ui: Rgb(
                    bg.0.saturating_sub(14),
                    bg.1.saturating_sub(14),
                    bg.2.saturating_sub(14),
                ),
                ui2: Rgb(
                    bg.0.saturating_sub(24),
                    bg.1.saturating_sub(24),
                    bg.2.saturating_sub(24),
                ),
                ui3: Rgb(
                    bg.0.saturating_sub(38),
                    bg.1.saturating_sub(38),
                    bg.2.saturating_sub(38),
                ),
                tx: Rgb(24, 22, 20),
                tx2: Rgb(86, 82, 76),
                tx3: Rgb(126, 122, 114),
                accent,
                accent_100: Rgb(244, 224, 214),
                accent_900: Rgb(120, 32, 24),
                danger: Rgb(186, 44, 36),
            }
        }
    }
}

/// Load a TOML settings struct from `path`, returning `T::default()` when absent.
pub fn load_from<T: DeserializeOwned + Default>(path: &Path) -> Result<T, Error> {
    if !path.exists() {
        return Ok(T::default());
    }
    let raw = std::fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&raw).map_err(|err| Error::Parse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

/// Atomically serialize and save a TOML settings struct to `path`.
pub fn save_to<T: Serialize>(value: &T, path: &Path) -> Result<(), Error> {
    let encoded = toml::to_string_pretty(value)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, encoded.as_bytes()).map_err(|source| Error::Io {
        path: tmp.clone(),
        source,
    })?;
    std::fs::rename(&tmp, path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Dotted-key TOML table lookup and mutation helpers.
pub mod edit {
    use super::Error;

    /// Read a nested value by dotted key path.
    pub fn get<'a>(table: &'a toml::Table, key: &str) -> Result<Option<&'a toml::Value>, Error> {
        let parts: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return Err(Error::Key(key.to_string()));
        }
        let mut cur = table.get(parts[0]);
        for seg in &parts[1..] {
            cur = cur.and_then(|v| v.as_table()).and_then(|t| t.get(*seg));
        }
        Ok(cur)
    }

    /// Parse a CLI string scalar into a typed TOML value.
    #[must_use]
    pub fn parse_value(raw: &str) -> toml::Value {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("true") {
            return toml::Value::Boolean(true);
        }
        if trimmed.eq_ignore_ascii_case("false") {
            return toml::Value::Boolean(false);
        }
        if let Ok(int_val) = trimmed.parse::<i64>() {
            return toml::Value::Integer(int_val);
        }
        if let Ok(float_val) = trimmed.parse::<f64>()
            && float_val.is_finite()
        {
            return toml::Value::Float(float_val);
        }
        toml::Value::String(trimmed.to_string())
    }

    /// Write a nested value by dotted key path, creating intermediate tables as needed.
    pub fn put(table: &mut toml::Table, key: &str, value: toml::Value) -> Result<(), Error> {
        let parts: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return Err(Error::Key(key.to_string()));
        }
        let mut cur = table;
        for seg in &parts[..parts.len() - 1] {
            let entry = cur
                .entry((*seg).to_string())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            cur = entry.as_table_mut().ok_or_else(|| Error::Invalid {
                key: key.to_string(),
                reason: format!("segment '{seg}' is not a TOML table"),
            })?;
        }
        cur.insert(parts[parts.len() - 1].to_string(), value);
        Ok(())
    }
}
