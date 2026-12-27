//! Google OKF documentary base (`okf-base.yaml`) and multi-bundle vault (`okf-vault.json`) manifests.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::LibraryError;
use crate::frontmatter::{parse_yaml_mapping, yaml_value_as_string_list};

/// Maximum OKF manifest file size accepted (`2 MiB`).
const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;

/// One root entry declared under `base.roots` in `okf-base.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfRootConfig {
    /// Resolved directory path.
    pub path: PathBuf,
    /// Optional glob/substring exclude patterns.
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
}

/// One declared concept type inside `profile.types` of `okf-base.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfTypeConfig {
    /// Required frontmatter keys.
    #[serde(default)]
    pub required: Vec<String>,
    /// Optional frontmatter keys.
    #[serde(default)]
    pub optional: Vec<String>,
    /// Aliases accepted for this type.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Controlled vocabularies (`field -> allowed values`).
    #[serde(default)]
    pub controlled_values: BTreeMap<String, Vec<String>>,
}

/// Parsed `okf-base.yaml` documentary base manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfManifest {
    /// OKF specification version (typically `"0.1"`).
    pub okf_version: Option<String>,
    /// Human-readable base name (`base.name`).
    pub base_name: String,
    /// Configured bundle roots (`base.roots`).
    pub roots: Vec<OkfRootConfig>,
    /// Reserved index filename (default `"index.md"` or `"INDEX.md"`).
    pub reserved_index: String,
    /// Reserved log filename (default `"log.md"` or `"LOG.md"`).
    pub reserved_log: String,
    /// Optional profile type definitions (`profile.types`).
    #[serde(default)]
    pub types: BTreeMap<String, OkfTypeConfig>,
    /// Optional external reference prefixes (`base.link_resolution.external_refs`).
    #[serde(default)]
    pub external_refs: Vec<String>,
}

/// One bundle reference inside an `okf-vault.json` multi-bundle vault manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfVaultBundleRef {
    /// Resolved bundle directory path.
    pub path: PathBuf,
    /// Resolved path to the bundle's `okf-base.yaml`.
    pub manifest_path: PathBuf,
}

/// Parsed `okf-vault.json` multi-bundle OKF vault manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfVaultManifest {
    /// Vault manifest schema version (typically `"0.1"`).
    pub okf_vault_version: Option<String>,
    /// Human-readable vault name.
    pub name: String,
    /// Constituent OKF bundles.
    pub bundles: Vec<OkfVaultBundleRef>,
}

/// Parse and validate an `okf-base.yaml` manifest file.
pub fn load_okf_manifest(path: &Path) -> Result<OkfManifest, LibraryError> {
    let meta = fs::symlink_metadata(path).map_err(|err| LibraryError::Format {
        context: "load_okf_manifest".to_string(),
        reason: format!("cannot stat {}: {err}", path.display()),
    })?;
    if meta.file_type().is_symlink() || meta.len() > MAX_MANIFEST_BYTES {
        return Err(LibraryError::Format {
            context: "load_okf_manifest".to_string(),
            reason: format!(
                "refusing symlinked or oversized manifest {}",
                path.display()
            ),
        });
    }
    let raw = fs::read_to_string(path).map_err(|err| LibraryError::Format {
        context: "load_okf_manifest".to_string(),
        reason: format!("cannot read {}: {err}", path.display()),
    })?;
    let map = parse_yaml_mapping(&raw);
    let base_obj =
        map.get("base")
            .and_then(Value::as_object)
            .ok_or_else(|| LibraryError::Format {
                context: "load_okf_manifest".to_string(),
                reason: format!("key 'base' absent in {}", path.display()),
            })?;

    let manifest_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut roots = Vec::new();
    if let Some(arr) = base_obj.get("roots").and_then(Value::as_array) {
        for item in arr {
            if let Some(obj) = item.as_object()
                && let Some(raw_p) = obj.get("path").and_then(Value::as_str)
            {
                let p = PathBuf::from(raw_p);
                let resolved = if p.is_absolute() {
                    p
                } else {
                    manifest_dir.join(p)
                };
                let excludes = obj
                    .get("exclude_patterns")
                    .map(|v| yaml_value_as_string_list(v, false))
                    .unwrap_or_default();
                roots.push(OkfRootConfig {
                    path: resolved,
                    exclude_patterns: excludes,
                });
            }
        }
    }
    if roots.is_empty() {
        return Err(LibraryError::Format {
            context: "load_okf_manifest".to_string(),
            reason: "base.roots must be a non-empty list".to_string(),
        });
    }

    let reserved = base_obj
        .get("reserved_files")
        .and_then(Value::as_object)
        .ok_or_else(|| LibraryError::Format {
            context: "load_okf_manifest".to_string(),
            reason: "base.reserved_files mapping required with 'index' and 'log'".to_string(),
        })?;
    let reserved_index = reserved
        .get("index")
        .and_then(Value::as_str)
        .ok_or_else(|| LibraryError::Format {
            context: "load_okf_manifest".to_string(),
            reason: "base.reserved_files.index missing".to_string(),
        })?
        .to_string();
    let reserved_log = reserved
        .get("log")
        .and_then(Value::as_str)
        .ok_or_else(|| LibraryError::Format {
            context: "load_okf_manifest".to_string(),
            reason: "base.reserved_files.log missing".to_string(),
        })?
        .to_string();

    let base_name = base_obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let external_refs = base_obj
        .get("link_resolution")
        .and_then(Value::as_object)
        .and_then(|lr| lr.get("external_refs"))
        .map(|v| yaml_value_as_string_list(v, false))
        .unwrap_or_default();

    let mut types = BTreeMap::new();
    if let Some(types_obj) = map
        .get("profile")
        .and_then(Value::as_object)
        .and_then(|p| p.get("types"))
        .and_then(Value::as_object)
    {
        for (type_name, raw_cfg) in types_obj {
            if let Some(cfg_obj) = raw_cfg.as_object() {
                let required = cfg_obj
                    .get("required")
                    .map(|v| yaml_value_as_string_list(v, false))
                    .unwrap_or_default();
                let optional = cfg_obj
                    .get("optional")
                    .map(|v| yaml_value_as_string_list(v, false))
                    .unwrap_or_default();
                let aliases = cfg_obj
                    .get("aliases")
                    .map(|v| yaml_value_as_string_list(v, false))
                    .unwrap_or_default();
                let mut controlled_values = BTreeMap::new();
                for (k, v) in cfg_obj {
                    if let Some(prop) = k.strip_suffix("_values") {
                        controlled_values
                            .insert(prop.to_string(), yaml_value_as_string_list(v, false));
                    }
                }
                types.insert(
                    type_name.clone(),
                    OkfTypeConfig {
                        required,
                        optional,
                        aliases,
                        controlled_values,
                    },
                );
            }
        }
    }

    let okf_version = map.get("okf_version").and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });

    Ok(OkfManifest {
        okf_version,
        base_name,
        roots,
        reserved_index,
        reserved_log,
        types,
        external_refs,
    })
}

/// Parse and validate an `okf-vault.json` multi-bundle manifest.
pub fn load_okf_vault(path: &Path) -> Result<OkfVaultManifest, LibraryError> {
    let raw = fs::read_to_string(path).map_err(|err| LibraryError::Format {
        context: "load_okf_vault".to_string(),
        reason: format!("cannot read {}: {err}", path.display()),
    })?;
    let val: Value = serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
        context: "load_okf_vault".to_string(),
        reason: format!("invalid JSON in {}: {err}", path.display()),
    })?;
    let obj = val.as_object().ok_or_else(|| LibraryError::Format {
        context: "load_okf_vault".to_string(),
        reason: "okf-vault.json root must be a JSON object".to_string(),
    })?;
    let vault_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let raw_bundles = obj
        .get("bundles")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| LibraryError::Format {
            context: "load_okf_vault".to_string(),
            reason: "okf-vault.json 'bundles' must be a non-empty array".to_string(),
        })?;
    let mut bundles = Vec::with_capacity(raw_bundles.len());
    for entry in raw_bundles {
        let Some(eobj) = entry.as_object() else {
            return Err(LibraryError::Format {
                context: "load_okf_vault".to_string(),
                reason: "bundle entry must be a JSON object".to_string(),
            });
        };
        let raw_p =
            eobj.get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| LibraryError::Format {
                    context: "load_okf_vault".to_string(),
                    reason: "bundle entry missing string 'path'".to_string(),
                })?;
        let p = PathBuf::from(raw_p);
        let bundle_path = if p.is_absolute() {
            p
        } else {
            vault_dir.join(p)
        };
        let manifest_rel = eobj
            .get("manifest")
            .and_then(Value::as_str)
            .unwrap_or("okf-base.yaml");
        let manifest_path = bundle_path.join(manifest_rel);
        bundles.push(OkfVaultBundleRef {
            path: bundle_path,
            manifest_path,
        });
    }
    Ok(OkfVaultManifest {
        okf_vault_version: obj
            .get("okf_vault_version")
            .and_then(Value::as_str)
            .map(str::to_owned),
        name: obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        bundles,
    })
}
