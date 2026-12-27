//! Sync-source registration, reading insights, opener/app settings persistence,
//! and inventory summary methods on [`LibraryStore`].

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::LibraryError;
use crate::openers::OpenerSettings;
use crate::settings::LibraryAppSettings;

use super::{
    LibraryStore, LibrarySummary, LibrarySyncSource, ReadingInsights, read_json_or_default,
    write_json_atomic,
};

impl LibraryStore {
    /// List configured sync sources from `sync.json`, including managed `<root>/books`.
    pub fn list_sync_sources(&self) -> Result<Vec<LibrarySyncSource>, LibraryError> {
        let mut sources: Vec<LibrarySyncSource> = read_json_or_default(&self.sync_path())?;
        let managed = self.books_dir();
        let has_managed = sources.iter().any(|s| match s {
            LibrarySyncSource::LocalFolder { path, .. } => path == &managed,
            _ => false,
        });
        if !has_managed {
            sources.insert(
                0,
                LibrarySyncSource::LocalFolder {
                    label: "Local Library".to_string(),
                    path: managed,
                },
            );
        }
        Ok(sources)
    }

    /// Persist a watched local folder into `sync.json`, returning `Ok(true)` if newly added.
    pub fn register_local_folder(&self, dir: &Path) -> Result<bool, LibraryError> {
        if !dir.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::register_local_folder".to_string(),
                reason: format!("directory does not exist: {}", dir.display()),
            });
        }
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let _guard = self.lock_write("LibraryStore::register_local_folder")?;
        let mut sources = self.list_sync_sources()?;
        let already = sources.iter().any(|src| match src {
            LibrarySyncSource::LocalFolder { path, .. } => {
                fs::canonicalize(path).unwrap_or_else(|_| path.clone()) == canonical
            }
            _ => false,
        });
        if already {
            return Ok(false);
        }
        let label = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("Folder")
            .to_string();
        sources.push(LibrarySyncSource::LocalFolder {
            label,
            path: canonical,
        });
        write_json_atomic(&self.sync_path(), &sources)?;
        Ok(true)
    }

    /// Persist a Google OKF bundle/vault sync source into `sync.json`, returning `Ok(true)` if newly added.
    pub fn register_okf_bundle(
        &self,
        dir: &Path,
        manifest: Option<PathBuf>,
    ) -> Result<bool, LibraryError> {
        if !dir.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::register_okf_bundle".to_string(),
                reason: format!("OKF bundle directory does not exist: {}", dir.display()),
            });
        }
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let _guard = self.lock_write("LibraryStore::register_okf_bundle")?;
        let mut sources = self.list_sync_sources()?;
        let already = sources.iter().any(|src| match src {
            LibrarySyncSource::OkfBundle { path, .. } => {
                fs::canonicalize(path).unwrap_or_else(|_| path.clone()) == canonical
            }
            _ => false,
        });
        if already {
            return Ok(false);
        }
        let label = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("OKF Bundle")
            .to_string();
        sources.push(LibrarySyncSource::OkfBundle {
            label,
            path: canonical,
            manifest,
        });
        write_json_atomic(&self.sync_path(), &sources)?;
        Ok(true)
    }

    /// Persist an Obsidian Vault sync source into `sync.json`, returning `Ok(true)` if newly added.
    pub fn register_obsidian_vault(&self, dir: &Path) -> Result<bool, LibraryError> {
        if !dir.is_dir() {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::register_obsidian_vault".to_string(),
                reason: format!("Obsidian vault directory does not exist: {}", dir.display()),
            });
        }
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let _guard = self.lock_write("LibraryStore::register_obsidian_vault")?;
        let mut sources = self.list_sync_sources()?;
        let already = sources.iter().any(|src| match src {
            LibrarySyncSource::ObsidianVault { path, .. } => {
                fs::canonicalize(path).unwrap_or_else(|_| path.clone()) == canonical
            }
            _ => false,
        });
        if already {
            return Ok(false);
        }
        let label = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("Obsidian Vault")
            .to_string();
        sources.push(LibrarySyncSource::ObsidianVault {
            label,
            path: canonical,
        });
        write_json_atomic(&self.sync_path(), &sources)?;
        Ok(true)
    }

    /// Persist a single-binary `genesis-osm` Edge store sync target into `sync.json`.
    pub fn register_osm_edge_store(
        &self,
        store_path: &Path,
        partition_id: u64,
    ) -> Result<bool, LibraryError> {
        if partition_id < 0x10000 {
            return Err(LibraryError::InvalidInput {
                context: "LibraryStore::register_osm_edge_store".to_string(),
                reason: format!(
                    "partition_id {partition_id} is below T10 minimum user partition 65536 (0x10000)"
                ),
            });
        }
        let canonical = fs::canonicalize(store_path).unwrap_or_else(|_| store_path.to_path_buf());
        let _guard = self.lock_write("LibraryStore::register_osm_edge_store")?;
        let mut sources = self.list_sync_sources()?;
        let already = sources.iter().any(|src| match src {
            LibrarySyncSource::OsmEdgeStore {
                store_path: existing,
                partition_id: pid,
                ..
            } => {
                fs::canonicalize(existing).unwrap_or_else(|_| existing.clone()) == canonical
                    && *pid == partition_id
            }
            _ => false,
        });
        if already {
            return Ok(false);
        }
        let label = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("OSM Edge Store")
            .to_string();
        sources.push(LibrarySyncSource::OsmEdgeStore {
            label,
            store_path: canonical,
            partition_id,
        });
        write_json_atomic(&self.sync_path(), &sources)?;
        Ok(true)
    }

    /// Load local reading insights (`insights.json`).
    pub fn load_insights(&self) -> Result<ReadingInsights, LibraryError> {
        read_json_or_default(&self.insights_path())
    }

    /// Persist local reading insights (`insights.json`).
    pub fn save_insights(&self, insights: &ReadingInsights) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::save_insights")?;
        write_json_atomic(&self.insights_path(), insights)
    }

    /// Load persistent per-document-type external opener settings (`settings.toml` or legacy
    /// `settings.json`), defaulting every primary document type to `"ga-reader"` when absent.
    pub fn load_opener_settings(&self) -> Result<OpenerSettings, LibraryError> {
        if self.app_settings_path().is_file() {
            return Ok(self.load_app_settings()?.openers);
        }
        let mut settings: OpenerSettings = read_json_or_default(&self.settings_path())?;
        settings.normalize();
        Ok(settings)
    }

    /// Persist per-document-type external opener settings (`settings.json` and, when present,
    /// `settings.toml`) atomically.
    pub fn save_opener_settings(&self, settings: &OpenerSettings) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::save_opener_settings")?;
        settings.validate()?;
        let mut normalized = settings.clone();
        normalized.normalize();
        if self.app_settings_path().is_file() {
            // Load and validate settings.toml BEFORE mutating settings.json so a corrupt
            // TOML file never leaves settings.json diverged from settings.toml.
            let mut app = self.load_app_settings()?;
            app.openers = normalized;
            self.save_app_settings_unlocked(&app)?;
        } else {
            write_json_atomic(&self.settings_path(), &normalized)?;
        }
        Ok(())
    }

    /// Path to the legacy JSON opener settings file (`<root>/settings.json`).
    #[must_use]
    pub fn settings_path(&self) -> PathBuf {
        self.root_dir.join("settings.json")
    }

    /// Path to the canonical `genesis-settings` TOML file (`<root>/settings.toml`).
    #[must_use]
    pub fn app_settings_path(&self) -> PathBuf {
        self.root_dir.join(crate::settings_store::SETTINGS_FILE)
    }

    /// Load unified `genesis-settings` TOML configuration (`<root>/settings.toml`), seamlessly
    /// importing legacy `<root>/settings.json` opener overrides when `settings.toml` is absent.
    pub fn load_app_settings(&self) -> Result<LibraryAppSettings, LibraryError> {
        let toml_path = self.app_settings_path();
        let mut app = LibraryAppSettings::load_from(&toml_path).map_err(|err| match err {
            crate::settings_store::Error::Parse { .. } => LibraryError::Format {
                context: format!("load_app_settings({})", toml_path.display()),
                reason: err.to_string(),
            },
            other => LibraryError::Storage {
                context: format!("load_app_settings({})", toml_path.display()),
                reason: other.to_string(),
            },
        })?;
        if !toml_path.is_file() && self.settings_path().is_file() {
            let legacy: OpenerSettings = read_json_or_default(&self.settings_path())?;
            app.openers = legacy;
        }
        app.openers.normalize();
        app.validate()?;
        Ok(app)
    }

    /// Persist unified `genesis-settings` TOML configuration (`<root>/settings.toml`) atomically
    /// and mirror `openers` to `<root>/settings.json` for backward compatibility.
    pub fn save_app_settings(&self, settings: &LibraryAppSettings) -> Result<(), LibraryError> {
        settings.validate()?;
        let _guard = self.lock_write("LibraryStore::save_app_settings")?;
        self.save_app_settings_unlocked(settings)
    }

    pub(super) fn save_app_settings_unlocked(
        &self,
        settings: &LibraryAppSettings,
    ) -> Result<(), LibraryError> {
        let toml_path = self.app_settings_path();
        settings
            .save_to(&toml_path)
            .map_err(|err| LibraryError::Storage {
                context: format!("save_app_settings({})", toml_path.display()),
                reason: err.to_string(),
            })?;
        let mut openers = settings.openers.clone();
        openers.normalize();
        write_json_atomic(&self.settings_path(), &openers)
    }

    /// Compute storage and inventory summary across all cataloged entries.
    pub fn summary(&self) -> Result<LibrarySummary, LibraryError> {
        let entries = self.list_entries()?;
        Ok(LibrarySummary {
            root_dir: self.root_dir.clone(),
            books_dir: self.books_dir(),
            item_count: entries.len(),
            total_item_bytes: entries.iter().map(|e| e.file_bytes).sum(),
            total_bookmarks: entries.iter().map(|e| e.bookmark_count).sum(),
            total_highlights: entries.iter().map(|e| e.highlight_count).sum(),
        })
    }
}
