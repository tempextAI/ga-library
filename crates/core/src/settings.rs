//! Unified Genesis application settings for `ga-library` backed by
//! `genesis-settings` (`AppId`, typed TOML `settings.toml`, shared `Appearance`
//! and `Api` sections, 16+ Genesis/Flexoki/GenTerm palettes plus Evening Bookshop
//! and Pine-Slate, non-Google typography controls, font scale, per-document-type
//! external app openers, and declarative keybinding overrides).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::settings_store::{
    self as settings_backend, AppId, Appearance, Error as SettingsError, Palette, Rgb,
};
pub use crate::settings_store::{Api, ThemeMode};
use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::openers::OpenerSettings;

/// Canonical `genesis-settings` application identifier
/// (`~/Library/Application Support/GA Library/settings.toml` on macOS,
/// `~/.config/ga-library/settings.toml` on Linux, override via `GA_LIBRARY_CONFIG_DIR`).
pub const APP_ID: AppId = AppId {
    name: "GA Library",
    id: "com.tempext.ga-library",
    xdg: "ga-library",
    env: "GA_LIBRARY_CONFIG_DIR",
};

/// Minimum configurable UI font size in logical points.
pub const FONT_SIZE_MIN_PT: f32 = 10.0;

/// Default UI font size in logical points (`font_scale == 1.0`).
pub const FONT_SIZE_DEFAULT_PT: f32 = 13.0;

/// Maximum configurable UI font size in logical points.
pub const FONT_SIZE_MAX_PT: f32 = 20.0;

/// Canonical Evening Bookshop dark theme identifier (`SalonPalette::espresso_oak`).
pub const THEME_ESPRESSO_OAK: &str = "espresso-oak";

/// Canonical Pine-Slate Archive dark theme identifier (`SalonPalette::pine_slate`).
pub const THEME_PINE_SLATE: &str = "pine-slate";

/// Curated non-Google font preset identifiers cycled in the desktop UI and CLI.
pub const FONT_PRESETS: &[&str] = &[
    "bookshop",
    "eb-garamond",
    "plex-serif",
    "plex-sans",
    "editorial-mono",
];

/// Curated theme cycle order exposed in the desktop settings drawer and Command Palette.
pub const FEATURED_THEMES: &[&str] = &[
    THEME_ESPRESSO_OAK,
    THEME_PINE_SLATE,
    "slate-dark",
    "paper-light",
    "flexoki-dark",
    "flexoki-light",
    "nord",
    "rose-pine",
    "catppuccin-mocha",
    "tokyo-night",
];

/// Google-authored / Google-commissioned font family prefixes rejected by policy.
const FORBIDDEN_GOOGLE_FONT_PREFIXES: &[&str] = &[
    "noto",
    "roboto",
    "open sans",
    "arimo",
    "tinos",
    "cousine",
    "google sans",
    "product sans",
    "literata",
    "newsreader",
    "spectral",
    "lexend",
    "rubik",
    "droid ",
    "droid-",
];

/// Return `true` when `family` names a Google-authored or Google-licensed font family.
#[must_use]
pub fn is_forbidden_google_font(family: &str) -> bool {
    let lower = family.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    FORBIDDEN_GOOGLE_FONT_PREFIXES
        .iter()
        .any(|prefix| lower.contains(prefix))
}

/// Reject Google-authored font families under the zero-Google-font policy.
pub fn validate_non_google_font(family: &str) -> Result<(), LibraryError> {
    if is_forbidden_google_font(family) {
        return Err(LibraryError::InvalidInput {
            context: "settings.typography.font".to_string(),
            reason: format!(
                "font family '{family}' is rejected by the zero-Google-font licensing policy"
            ),
        });
    }
    Ok(())
}

/// Summary descriptor returned by `GET /v1/themes` and `ga-library themes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryThemeDescriptor {
    /// Stable wire identifier (for example `"espresso-oak"`, `"slate-dark"`, `"flexoki-light"`).
    pub id: String,
    /// Human-readable display title.
    pub name: String,
    /// Whether this theme targets dark appearance.
    pub dark: bool,
    /// Palette origin (`"ga-library"`, `"builtin-theme"`, or `"builtin-palette"`).
    pub source: String,
    /// Primary background hex color (`#RRGGBB`).
    pub bg_hex: String,
    /// Accent hex color (`#RRGGBB`).
    pub accent_hex: String,
}

/// Return every supported theme: `ga-library`'s two signature bookshop palettes followed by
/// the complete `genesis-settings` / `genesis-theme` / `genesis-terminal` catalog.
#[must_use]
pub fn available_themes() -> Vec<LibraryThemeDescriptor> {
    let mut out = vec![
        LibraryThemeDescriptor {
            id: THEME_ESPRESSO_OAK.to_string(),
            name: "Evening Bookshop (Espresso Oak)".to_string(),
            dark: true,
            source: "ga-library".to_string(),
            bg_hex: "#18130F".to_string(),
            accent_hex: "#C8563A".to_string(),
        },
        LibraryThemeDescriptor {
            id: THEME_PINE_SLATE.to_string(),
            name: "Pine-Slate Archive".to_string(),
            dark: true,
            source: "ga-library".to_string(),
            bg_hex: "#13201D".to_string(),
            accent_hex: "#C75138".to_string(),
        },
    ];
    for (id, dark) in settings_backend::themes() {
        let pal = Palette::named(id, dark);
        let source = if matches!(
            id,
            "paper-light" | "slate-dark" | "flexoki-light" | "flexoki-dark"
        ) {
            "builtin-theme"
        } else {
            "builtin-palette"
        };
        out.push(LibraryThemeDescriptor {
            id: id.to_string(),
            name: humanize_theme_name(id),
            dark,
            source: source.to_string(),
            bg_hex: rgb_to_hex(pal.bg),
            accent_hex: rgb_to_hex(pal.accent),
        });
    }
    out
}

/// Return `true` when `name` matches an available theme in [`available_themes`].
#[must_use]
pub fn is_valid_theme_name(name: &str) -> bool {
    let trimmed = name.trim();
    available_themes()
        .iter()
        .any(|t| t.id.eq_ignore_ascii_case(trimmed))
}

/// Persistent typography and font-sizing settings shared across desktop, salon, CLI, and API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryTypographySettings {
    /// Named curated font preset (`bookshop`, `eb-garamond`, `plex-serif`, `plex-sans`, `editorial-mono`).
    pub font_preset: String,
    /// Display/book serif font stack (non-Google).
    pub serif_family: String,
    /// UI sans font stack (non-Google).
    pub sans_family: String,
    /// Tabular / call-number / shortcut monospace font stack (non-Google).
    pub mono_family: String,
    /// Base UI font size in logical points (`10.0..=20.0`, default `13.0`).
    pub font_size_pt: f32,
}

impl Default for LibraryTypographySettings {
    fn default() -> Self {
        Self::for_preset("bookshop")
    }
}

/// Closed enum for built-in curated non-Google font presets (`MEM-IDIOM-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CuratedFontPreset {
    Bookshop,
    EbGaramond,
    PlexSerif,
    PlexSans,
    EditorialMono,
}

impl CuratedFontPreset {
    fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        match lower.as_str() {
            "bookshop" => Some(Self::Bookshop),
            "eb-garamond" | "garamond" => Some(Self::EbGaramond),
            "plex-serif" => Some(Self::PlexSerif),
            "plex-sans" => Some(Self::PlexSans),
            "editorial-mono" | "mono" => Some(Self::EditorialMono),
            _ => None,
        }
    }
}

impl LibraryTypographySettings {
    /// Construct curated non-Google typography settings for a named preset.
    #[must_use]
    pub fn for_preset(preset: &str) -> Self {
        const SERIF_GARAMOND: &str = "EB Garamond, Georgia, serif";
        const SERIF_PLEX: &str = "IBM Plex Serif, Georgia, serif";
        const SANS_PLEX: &str = "IBM Plex Sans, Helvetica Neue, Arial, sans-serif";
        const MONO_UI: &str = "Menlo, Courier New, monospace";
        match CuratedFontPreset::parse(preset).unwrap_or(CuratedFontPreset::Bookshop) {
            CuratedFontPreset::EbGaramond => {
                Self::from_stacks("eb-garamond", SERIF_GARAMOND, SANS_PLEX, MONO_UI)
            }
            CuratedFontPreset::PlexSerif => {
                Self::from_stacks("plex-serif", SERIF_PLEX, SANS_PLEX, MONO_UI)
            }
            CuratedFontPreset::PlexSans => {
                Self::from_stacks("plex-sans", SANS_PLEX, SANS_PLEX, MONO_UI)
            }
            CuratedFontPreset::EditorialMono => {
                Self::from_stacks("editorial-mono", SERIF_PLEX, MONO_UI, MONO_UI)
            }
            CuratedFontPreset::Bookshop => {
                Self::from_stacks("bookshop", SERIF_GARAMOND, SANS_PLEX, MONO_UI)
            }
        }
    }

    fn from_stacks(preset: &str, serif: &str, sans: &str, mono: &str) -> Self {
        Self {
            font_preset: preset.to_string(),
            serif_family: serif.to_string(),
            sans_family: sans.to_string(),
            mono_family: mono.to_string(),
            font_size_pt: FONT_SIZE_DEFAULT_PT,
        }
    }

    /// Apply a named curated preset while keeping the operator's current `font_size_pt`.
    pub fn apply_preset(&mut self, preset: &str) -> Result<(), LibraryError> {
        validate_non_google_font(preset)?;
        let size = self.font_size_pt;
        let known = FONT_PRESETS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(preset.trim()));
        if known
            || matches!(
                preset.trim().to_ascii_lowercase().as_str(),
                "garamond" | "mono"
            )
        {
            *self = Self::for_preset(preset);
            self.font_size_pt = size.clamp(FONT_SIZE_MIN_PT, FONT_SIZE_MAX_PT);
            return Ok(());
        }
        let custom = preset.trim();
        if custom.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "settings.typography.font_preset".to_string(),
                reason: "font preset or family name must not be empty".to_string(),
            });
        }
        self.font_preset = custom.to_string();
        self.serif_family = format!("{custom}, Georgia, serif");
        self.sans_family = format!("{custom}, Helvetica Neue, Arial, sans-serif");
        self.font_size_pt = size.clamp(FONT_SIZE_MIN_PT, FONT_SIZE_MAX_PT);
        Ok(())
    }

    /// Relative font scale factor (`1.0` at [`FONT_SIZE_DEFAULT_PT`]).
    #[must_use]
    pub fn font_scale(&self) -> f32 {
        (self.font_size_pt.clamp(FONT_SIZE_MIN_PT, FONT_SIZE_MAX_PT) / FONT_SIZE_DEFAULT_PT)
            .clamp(0.75, 1.55)
    }

    /// Adjust `font_size_pt` by `delta_pt` (`0.0` resets to [`FONT_SIZE_DEFAULT_PT`]).
    pub fn adjust_font_size(&mut self, delta_pt: f32) -> f32 {
        if delta_pt.abs() < f32::EPSILON {
            self.font_size_pt = FONT_SIZE_DEFAULT_PT;
        } else {
            self.font_size_pt = (self.font_size_pt + delta_pt)
                .round()
                .clamp(FONT_SIZE_MIN_PT, FONT_SIZE_MAX_PT);
        }
        self.font_size_pt
    }

    /// Advance to the next curated non-Google font preset in [`FONT_PRESETS`].
    pub fn cycle_preset(&mut self) -> &str {
        let next = FONT_PRESETS
            .iter()
            .position(|p| p.eq_ignore_ascii_case(&self.font_preset))
            .map_or(FONT_PRESETS[0], |i| {
                FONT_PRESETS[(i + 1) % FONT_PRESETS.len()]
            });
        let size = self.font_size_pt;
        *self = Self::for_preset(next);
        self.font_size_pt = size.clamp(FONT_SIZE_MIN_PT, FONT_SIZE_MAX_PT);
        &self.font_preset
    }

    /// Validate font families and point size range.
    pub fn validate(&self) -> Result<(), LibraryError> {
        validate_non_google_font(&self.font_preset)?;
        validate_non_google_font(&self.serif_family)?;
        validate_non_google_font(&self.sans_family)?;
        validate_non_google_font(&self.mono_family)?;
        if !self.font_size_pt.is_finite()
            || self.font_size_pt < FONT_SIZE_MIN_PT
            || self.font_size_pt > FONT_SIZE_MAX_PT
        {
            return Err(LibraryError::InvalidInput {
                context: "settings.typography.font_size_pt".to_string(),
                reason: format!(
                    "font_size_pt must be between {FONT_SIZE_MIN_PT} and {FONT_SIZE_MAX_PT}, got {}",
                    self.font_size_pt
                ),
            });
        }
        Ok(())
    }
}

/// Complete persistent `ga-library` settings file embedding standard Genesis
/// `genesis-settings` [`Appearance`] and [`Api`] sections alongside typography,
/// per-document-type external app openers, and keyboard shortcut overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryAppSettings {
    /// Shared Genesis appearance (`mode`, `light_theme`, `dark_theme`).
    pub appearance: Appearance,
    /// Shared Genesis loopback HTTP API configuration (`bind`, `port`, `token_env`).
    pub api: Api,
    /// Non-Google typography and font-size scaling settings.
    pub typography: LibraryTypographySettings,
    /// Per-primary-document-type external application openers (`ga-reader` default).
    pub openers: OpenerSettings,
    /// Optional keyboard shortcut overrides keyed by `action_id`.
    pub keybindings: BTreeMap<String, String>,
}

impl Default for LibraryAppSettings {
    fn default() -> Self {
        Self {
            appearance: Appearance {
                mode: ThemeMode::Dark,
                light_theme: "paper-light".to_string(),
                dark_theme: THEME_ESPRESSO_OAK.to_string(),
            },
            api: Api::default(),
            typography: LibraryTypographySettings::default(),
            openers: OpenerSettings::default(),
            keybindings: BTreeMap::new(),
        }
    }
}

impl LibraryAppSettings {
    /// Return the canonical shared path to `ga-library`'s `settings.toml`
    /// (`<default-library-root>/settings.toml`, matching [`crate::LibraryStore::app_settings_path`]).
    pub fn settings_path() -> Result<PathBuf, SettingsError> {
        Ok(crate::store::LibraryStore::default_root_dir().join("settings.toml"))
    }

    /// Load persistent settings from [`Self::settings_path`], falling back to a legacy
    /// OS config file if present before returning defaults.
    pub fn load_default() -> Result<Self, SettingsError> {
        let path = Self::settings_path()?;
        if !path.is_file()
            && let Ok(legacy) = APP_ID.settings_path()
            && legacy.is_file()
        {
            return Self::load_from(&legacy);
        }
        Self::load_from(&path)
    }

    /// Load persistent TOML settings from an explicit path.
    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        let mut loaded: Self = settings_backend::load_from(path)?;
        loaded.openers.normalize();
        Ok(loaded)
    }

    /// Save persistent TOML settings atomically to an explicit path.
    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let mut normalized = self.clone();
        normalized.openers.normalize();
        settings_backend::save_to(&normalized, path)
    }

    /// Validate all sections (`appearance`, `typography`, `openers`).
    pub fn validate(&self) -> Result<(), LibraryError> {
        if !is_valid_theme_name(&self.appearance.dark_theme) {
            return Err(LibraryError::InvalidInput {
                context: "settings.appearance.dark_theme".to_string(),
                reason: format!("unknown theme '{}'", self.appearance.dark_theme),
            });
        }
        if !is_valid_theme_name(&self.appearance.light_theme) {
            return Err(LibraryError::InvalidInput {
                context: "settings.appearance.light_theme".to_string(),
                reason: format!("unknown theme '{}'", self.appearance.light_theme),
            });
        }
        self.typography.validate()?;
        self.openers.validate()
    }

    /// Resolve the active theme identifier for `desktop_dark`.
    #[must_use]
    pub fn active_theme_name(&self, desktop_dark: bool) -> &str {
        match self.appearance.mode {
            ThemeMode::Light => &self.appearance.light_theme,
            ThemeMode::Dark => &self.appearance.dark_theme,
            ThemeMode::System => {
                if desktop_dark {
                    &self.appearance.dark_theme
                } else {
                    &self.appearance.light_theme
                }
            }
        }
    }

    /// Return whether the resolved theme is dark for `desktop_dark`.
    #[must_use]
    pub fn is_dark(&self, desktop_dark: bool) -> bool {
        let active = self.active_theme_name(desktop_dark);
        available_themes()
            .into_iter()
            .find(|t| t.id.eq_ignore_ascii_case(active))
            .map_or(desktop_dark, |t| t.dark)
    }

    /// Resolve the underlying `genesis-settings` [`Palette`] for `desktop_dark`.
    #[must_use]
    pub fn resolve_genesis_palette(&self, desktop_dark: bool) -> Palette {
        let name = self.active_theme_name(desktop_dark);
        let dark = self.is_dark(desktop_dark);
        if name.eq_ignore_ascii_case(THEME_ESPRESSO_OAK) {
            return Palette {
                dark: true,
                bg: Rgb(24, 19, 15),
                bg2: Rgb(30, 23, 18),
                ui: Rgb(35, 28, 22),
                ui2: Rgb(49, 39, 30),
                ui3: Rgb(62, 49, 38),
                tx: Rgb(244, 237, 226),
                tx2: Rgb(184, 167, 146),
                tx3: Rgb(140, 124, 105),
                accent: Rgb(200, 86, 58),
                accent_100: Rgb(221, 168, 79),
                accent_900: Rgb(62, 30, 22),
                danger: Rgb(209, 77, 65),
            };
        }
        if name.eq_ignore_ascii_case(THEME_PINE_SLATE) {
            return Palette {
                dark: true,
                bg: Rgb(19, 32, 29),
                bg2: Rgb(22, 37, 33),
                ui: Rgb(27, 44, 40),
                ui2: Rgb(36, 55, 50),
                ui3: Rgb(45, 67, 61),
                tx: Rgb(237, 242, 240),
                tx2: Rgb(155, 179, 172),
                tx3: Rgb(118, 140, 134),
                accent: Rgb(199, 81, 56),
                accent_100: Rgb(212, 155, 56),
                accent_900: Rgb(45, 24, 20),
                danger: Rgb(209, 77, 65),
            };
        }
        Palette::named(name, dark)
    }

    /// Cycle through [`FEATURED_THEMES`], updating `mode` and the matching light/dark theme slot.
    pub fn cycle_theme(&mut self) -> String {
        let current = self.active_theme_name(true);
        let next = FEATURED_THEMES
            .iter()
            .position(|t| t.eq_ignore_ascii_case(current))
            .map_or(FEATURED_THEMES[0], |i| {
                FEATURED_THEMES[(i + 1) % FEATURED_THEMES.len()]
            });
        let next_dark = available_themes()
            .into_iter()
            .find(|t| t.id.eq_ignore_ascii_case(next))
            .is_none_or(|t| t.dark);
        if next_dark {
            self.appearance.mode = ThemeMode::Dark;
            self.appearance.dark_theme = next.to_string();
        } else {
            self.appearance.mode = ThemeMode::Light;
            self.appearance.light_theme = next.to_string();
        }
        next.to_string()
    }

    /// Select any valid theme by name from [`available_themes`].
    pub fn set_theme(&mut self, name: &str) -> Result<String, LibraryError> {
        let Some(desc) = available_themes()
            .into_iter()
            .find(|t| t.id.eq_ignore_ascii_case(name.trim()))
        else {
            return Err(LibraryError::InvalidInput {
                context: "settings.theme".to_string(),
                reason: format!("unknown theme '{name}'"),
            });
        };
        if desc.dark {
            self.appearance.mode = ThemeMode::Dark;
            self.appearance.dark_theme = desc.id.clone();
        } else {
            self.appearance.mode = ThemeMode::Light;
            self.appearance.light_theme = desc.id.clone();
        }
        Ok(desc.id)
    }

    /// Toggle between explicit Light and Dark appearance modes while keeping the
    /// operator's configured `light_theme` and `dark_theme` palettes intact.
    pub fn toggle_appearance_mode(&mut self, desktop_dark: bool) -> ThemeMode {
        let next = if self.is_dark(desktop_dark) {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.appearance.mode = next;
        next
    }

    /// Explicitly set `appearance.mode` to `Light`, `Dark`, or `System`.
    pub fn set_appearance_mode(&mut self, mode: ThemeMode) -> ThemeMode {
        self.appearance.mode = mode;
        mode
    }

    /// Read one setting by dotted key (`appearance.dark_theme`, `typography.font_size_pt`,
    /// `openers.primary_apps.pdf`, `api.port`, etc.) using `genesis-settings::edit`.
    pub fn get_key(&self, key: &str) -> Result<settings_backend::toml::Value, SettingsError> {
        let table = settings_backend::toml::Table::try_from(self)?;
        settings_backend::edit::get(&table, key)?
            .cloned()
            .ok_or_else(|| SettingsError::Key(key.to_string()))
    }

    /// Update one setting by dotted key using `genesis-settings::edit`, validating typography,
    /// theme names, font-size bounds, and openers before returning the updated struct.
    pub fn set_key(&self, key: &str, raw_value: &str) -> Result<Self, SettingsError> {
        if key.contains("font") && is_forbidden_google_font(raw_value) {
            return Err(SettingsError::Invalid {
                key: key.to_string(),
                reason: format!("Google-licensed font '{raw_value}' is not permitted"),
            });
        }
        let mut table = settings_backend::toml::Table::try_from(self)?;
        let value = settings_backend::edit::parse_value(raw_value);
        settings_backend::edit::put(&mut table, key, value)?;
        let mut updated: Self =
            table
                .try_into()
                .map_err(
                    |err: settings_backend::toml::de::Error| SettingsError::Invalid {
                        key: key.to_string(),
                        reason: err.to_string(),
                    },
                )?;
        if key == "typography.font_preset" {
            updated
                .typography
                .apply_preset(raw_value)
                .map_err(|err| SettingsError::Invalid {
                    key: key.to_string(),
                    reason: err.to_string(),
                })?;
        }
        if key.starts_with("openers.") {
            updated
                .openers
                .validate()
                .map_err(|err| SettingsError::Invalid {
                    key: key.to_string(),
                    reason: err.to_string(),
                })?;
        }
        updated.openers.normalize();
        updated.validate().map_err(|err| SettingsError::Invalid {
            key: key.to_string(),
            reason: err.to_string(),
        })?;
        Ok(updated)
    }
}

fn rgb_to_hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

fn humanize_theme_name(id: &str) -> String {
    id.split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_app_settings_round_trip_themes_fonts_size_and_negative_controls()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.toml");

        assert_eq!(
            LibraryAppSettings::settings_path()?,
            crate::store::LibraryStore::default_root_dir().join("settings.toml")
        );
        let _default_loaded = LibraryAppSettings::load_default()?;

        let mut settings = LibraryAppSettings::load_from(&path)?;
        assert_eq!(settings.active_theme_name(true), THEME_ESPRESSO_OAK);
        assert!(settings.is_dark(true));
        assert!((settings.typography.font_scale() - 1.0).abs() < 0.01);
        assert_eq!(settings.openers.default_app, "ga-reader");

        // All themes resolve cleanly to genesis-settings Palette.
        let themes = available_themes();
        assert!(themes.len() >= 10);
        assert!(is_valid_theme_name("espresso-oak"));
        assert!(is_valid_theme_name("paper-light"));
        assert!(!is_valid_theme_name("nonexistent-theme"));

        let pal_oak = settings.resolve_genesis_palette(true);
        assert_eq!(pal_oak.bg, Rgb(24, 19, 15));
        assert_eq!(settings.set_theme(THEME_PINE_SLATE)?, THEME_PINE_SLATE);
        assert_eq!(settings.resolve_genesis_palette(true).bg, Rgb(19, 32, 29));
        assert_eq!(settings.set_theme("flexoki-light")?, "flexoki-light");
        assert!(!settings.is_dark(true));
        let _pal_flex = settings.resolve_genesis_palette(true);
        let cycled = settings.cycle_theme();
        assert!(is_valid_theme_name(&cycled));

        // Typography preset, custom non-Google family, and font-size bounds.
        assert_eq!(
            LibraryTypographySettings::for_preset("eb-garamond").font_preset,
            "eb-garamond"
        );
        assert_eq!(settings.typography.cycle_preset(), "eb-garamond");
        settings.typography.apply_preset("plex-serif")?;
        assert!(settings.typography.serif_family.contains("IBM Plex Serif"));
        settings.typography.apply_preset("Charter")?;
        assert!(settings.typography.serif_family.contains("Charter"));
        assert!((settings.typography.adjust_font_size(2.0) - 15.0).abs() < 0.01);
        assert!((settings.typography.adjust_font_size(0.0) - FONT_SIZE_DEFAULT_PT).abs() < 0.01);

        // Dotted-key get/set + TOML persistence.
        let updated = settings
            .set_key("appearance.dark_theme", "slate-dark")?
            .set_key("typography.font_size_pt", "16")?
            .set_key("typography.font_preset", "plex-sans")?;
        assert_eq!(
            updated.get_key("appearance.dark_theme")?.as_str(),
            Some("slate-dark")
        );
        updated.save_to(&path)?;
        let reloaded = LibraryAppSettings::load_from(&path)?;
        assert_eq!(reloaded.appearance.dark_theme, "slate-dark");
        assert!((reloaded.typography.font_size_pt - 16.0).abs() < 0.01);
        assert_eq!(reloaded.typography.font_preset, "plex-sans");

        // Direct negative witnesses for every fallible function.
        assert!(is_forbidden_google_font("Roboto Flex"));
        assert!(!is_forbidden_google_font("IBM Plex Sans"));
        assert!(matches!(
            validate_non_google_font("Noto Serif"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            settings.typography.apply_preset(""),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            settings.set_theme("unknown-theme"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            settings.get_key("no.such.key"),
            Err(SettingsError::Key(_))
        ));
        assert!(matches!(
            settings.set_key("typography.serif_family", "Roboto"),
            Err(SettingsError::Invalid { .. })
        ));
        assert!(matches!(
            settings.set_key("typography.font_size_pt", "99"),
            Err(SettingsError::Invalid { .. })
        ));
        assert!(matches!(
            settings.set_key("appearance.dark_theme", "bad-theme"),
            Err(SettingsError::Invalid { .. })
        ));
        let bad_typo = LibraryTypographySettings {
            font_size_pt: 4.0,
            ..Default::default()
        };
        assert!(matches!(
            bad_typo.validate(),
            Err(LibraryError::InvalidInput { .. })
        ));
        let mut bad_app = LibraryAppSettings::default();
        bad_app.appearance.light_theme = "missing".to_string();
        assert!(matches!(
            bad_app.validate(),
            Err(LibraryError::InvalidInput { .. })
        ));
        let mut bad_openers = LibraryAppSettings::default();
        bad_openers.openers.default_app = "   ".to_string();
        assert!(matches!(
            bad_openers.validate(),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            settings.set_key("openers.primary_apps.pdf", "   "),
            Err(SettingsError::Invalid { .. })
        ));
        assert!(matches!(
            settings.set_key("openers.primary_apps.pdf", "Preview\x07"),
            Err(SettingsError::Invalid { .. })
        ));
        assert!(matches!(
            settings.set_key("openers.default_app", "   "),
            Err(SettingsError::Invalid { .. })
        ));

        let corrupt_path = tmp.path().join("bad.toml");
        std::fs::write(&corrupt_path, "appearance = [broken")?;
        assert!(matches!(
            LibraryAppSettings::load_from(&corrupt_path),
            Err(SettingsError::Parse { .. })
        ));
        assert!(matches!(
            settings.save_to(&corrupt_path.join("s.toml")),
            Err(SettingsError::Io { .. })
        ));

        let mut mode_cfg = LibraryAppSettings::default();
        assert_eq!(
            mode_cfg.set_appearance_mode(ThemeMode::Light),
            ThemeMode::Light
        );
        assert!(!mode_cfg.is_dark(true));
        assert_eq!(mode_cfg.toggle_appearance_mode(true), ThemeMode::Dark);
        assert!(mode_cfg.is_dark(false));
        assert_eq!(mode_cfg.toggle_appearance_mode(false), ThemeMode::Light);
        assert_eq!(
            mode_cfg.set_appearance_mode(ThemeMode::System),
            ThemeMode::System
        );
        assert!(mode_cfg.is_dark(true));
        assert!(!mode_cfg.is_dark(false));
        Ok(())
    }
}
