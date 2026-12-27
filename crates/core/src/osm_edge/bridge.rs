//! Single-binary `genesis-osm` Edge bridge (`init`, `bundle-load`, `create`, `search`, `sparql`, `doctor`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::LibraryError;
use crate::okf::OkfObjectAttributes;
use crate::store::LibraryStore;

use super::{OSM_EDGE_DEFAULT_PARTITION, export_store_to_osm_bundle};

/// Configuration for [`OsmEdgeBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsmEdgeConfig {
    /// Path to the installed single `genesis-osm` binary.
    pub binary_path: PathBuf,
    /// Target local Genesis OSM Edge store directory.
    pub store_path: PathBuf,
    /// Edge single-tenant application partition (`>= 0x10000`, default `65536`).
    pub partition_id: u64,
}

impl OsmEdgeConfig {
    /// Create a validated Edge configuration with default partition `0x10000` (`65536`).
    pub fn new(store_path: impl Into<PathBuf>) -> Result<Self, LibraryError> {
        let store_path = store_path.into();
        if store_path.as_os_str().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeConfig::new".to_string(),
                reason: "OSM store_path must not be empty".to_string(),
            });
        }
        let binary_path = resolve_genesis_osm_binary().ok_or_else(|| LibraryError::Storage {
            context: "OsmEdgeConfig::new".to_string(),
            reason: "genesis-osm binary not found; install the single release binary into ~/.local/bin/genesis-osm (see docs/OSM_EDGE_INTEGRATION.md)".to_string(),
        })?;
        Ok(Self {
            binary_path,
            store_path,
            partition_id: OSM_EDGE_DEFAULT_PARTITION,
        })
    }

    /// Override the partition ID, rejecting any reserved ID below `0x10000`.
    pub fn with_partition(mut self, partition_id: u64) -> Result<Self, LibraryError> {
        if partition_id < OSM_EDGE_DEFAULT_PARTITION {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeConfig::with_partition".to_string(),
                reason: format!(
                    "partition_id {partition_id} is below T10 minimum user partition {OSM_EDGE_DEFAULT_PARTITION}"
                ),
            });
        }
        self.partition_id = partition_id;
        Ok(self)
    }
}

/// Structured result of invoking `genesis-osm doctor --context downstream --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmDoctorReport {
    /// Doctor status string (`"ok"`, `"warning"`, or `"error"`).
    pub status: String,
    /// Total findings reported.
    pub finding_count: usize,
    /// Finding codes emitted by `genesis-osm doctor`.
    pub finding_codes: Vec<String>,
    /// True when doctor reports `ready_for_normal_use: true`.
    pub ready_for_normal_use: bool,
    /// Complete parsed doctor JSON payload.
    pub raw: Value,
}

/// Structured result of invoking `genesis-osm bundle-load`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsmBundleLoadReport {
    /// Target OSM store path.
    pub store_path: PathBuf,
    /// Target partition ID (`>= 0x10000`).
    pub partition_id: u64,
    /// Number of KO records exported and loaded.
    pub node_count: usize,
    /// Number of SPARQL relationship edges loaded.
    pub edge_count: usize,
    /// Raw stdout reported by `genesis-osm bundle-load`.
    pub stdout: String,
}

/// Downstream adapter executing canonical commands on the single installed `genesis-osm` binary.
#[derive(Debug, Clone)]
pub struct OsmEdgeBridge {
    config: OsmEdgeConfig,
}

impl OsmEdgeBridge {
    /// Construct a validated bridge around `config`.
    pub fn new(config: OsmEdgeConfig) -> Result<Self, LibraryError> {
        if config.partition_id < OSM_EDGE_DEFAULT_PARTITION {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::new".to_string(),
                reason: format!(
                    "partition_id {} is below T10 minimum user partition {OSM_EDGE_DEFAULT_PARTITION}",
                    config.partition_id
                ),
            });
        }
        Ok(Self { config })
    }

    /// Access bridge configuration.
    #[must_use]
    pub const fn config(&self) -> &OsmEdgeConfig {
        &self.config
    }

    /// Initialize the local Genesis OSM Edge store and ensure the application partition exists.
    pub fn init_store(&self) -> Result<String, LibraryError> {
        let out = self.run_cmd(&["init"])?;
        if self.config.partition_id > OSM_EDGE_DEFAULT_PARTITION {
            let part_out = self.run_cmd_capture(&["create-partition"])?;
            let stdout = String::from_utf8_lossy(&part_out.stdout);
            let stderr = String::from_utf8_lossy(&part_out.stderr);
            let already_exists = stdout.to_ascii_lowercase().contains("already exists")
                || stderr.to_ascii_lowercase().contains("already exists");
            if !part_out.status.success() && !already_exists {
                return Err(LibraryError::Storage {
                    context: "OsmEdgeBridge::init_store".to_string(),
                    reason: format!(
                        "genesis-osm create-partition exited {:?}: {} {}",
                        part_out.status.code(),
                        stderr.trim(),
                        stdout.trim()
                    ),
                });
            }
            let detail = if stdout.trim().is_empty() {
                stderr.trim()
            } else {
                stdout.trim()
            };
            return Ok(format!("{}\n{}", out.trim(), detail));
        }
        Ok(out.trim().to_string())
    }

    /// Run `genesis-osm doctor --context downstream --json` and return structured diagnostics.
    pub fn doctor(&self, project_path: Option<&Path>) -> Result<OsmDoctorReport, LibraryError> {
        let mut args = vec![
            "doctor".to_string(),
            "--context".to_string(),
            "downstream".to_string(),
            "--json".to_string(),
        ];
        if let Some(proj) = project_path {
            args.push("--project".to_string());
            args.push(proj.display().to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let raw_stdout = self.run_cmd_allow_failure(&refs)?;
        let raw: Value = serde_json::from_str(&raw_stdout).map_err(|err| LibraryError::Format {
            context: "OsmEdgeBridge::doctor".to_string(),
            reason: format!("invalid JSON from genesis-osm doctor: {err}"),
        })?;
        let status = raw
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let finding_count = raw
            .get("summary")
            .and_then(|s| s.get("finding_count"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ready_for_normal_use = raw
            .get("summary")
            .and_then(|s| s.get("ready_for_normal_use"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let finding_codes = raw
            .get("findings")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.get("code").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok(OsmDoctorReport {
            status,
            finding_count,
            finding_codes,
            ready_for_normal_use,
            raw,
        })
    }

    /// Store one validated `object.class=okf` payload using `genesis-osm create` with `object_id = 0`
    /// (OSD auto-generation) and schema-checked `class.okf.*` attributes.
    pub fn create_okf_object(
        &self,
        attrs: &OkfObjectAttributes,
        payload_file: &Path,
    ) -> Result<String, LibraryError> {
        if !payload_file.is_file() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::create_okf_object".to_string(),
                reason: format!("payload file not found: {}", payload_file.display()),
            });
        }
        let pairs = attrs.to_attr_pairs()?;
        let part_str = self.config.partition_id.to_string();
        let mut args = vec![
            "create".to_string(),
            "--partition".to_string(),
            part_str,
            "--object".to_string(),
            "0".to_string(),
            "--file".to_string(),
            payload_file.display().to_string(),
        ];
        for (k, v) in pairs {
            args.push("--attr".to_string());
            args.push(format!("{k}={v}"));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run_cmd(&refs)
    }

    /// Export `store` to a `genesis-osm-ko-bundle` in `staging_dir` and durably ingest all KOs
    /// and SPARQL relationships via `genesis-osm bundle-load`.
    pub fn bundle_load_catalog(
        &self,
        store: &LibraryStore,
        staging_dir: &Path,
    ) -> Result<OsmBundleLoadReport, LibraryError> {
        let export = export_store_to_osm_bundle(store, staging_dir, self.config.partition_id)?;
        let part_str = self.config.partition_id.to_string();
        let bundle_arg = export.bundle_dir.display().to_string();
        let stdout = self.run_cmd(&["bundle-load", "--partition", &part_str, &bundle_arg])?;
        Ok(OsmBundleLoadReport {
            store_path: self.config.store_path.clone(),
            partition_id: self.config.partition_id,
            node_count: export.node_count,
            edge_count: export.edge_count,
            stdout,
        })
    }

    /// Run BM25 full-text search against the Edge store (`genesis-osm search`).
    pub fn search(&self, query: &str, limit: usize) -> Result<String, LibraryError> {
        if query.trim().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::search".to_string(),
                reason: "search query must not be empty".to_string(),
            });
        }
        let part_str = self.config.partition_id.to_string();
        let lim_str = limit.max(1).to_string();
        self.run_cmd(&[
            "search",
            "--partition",
            &part_str,
            "--query",
            query,
            "--limit",
            &lim_str,
        ])
    }

    /// Execute a SPARQL SELECT query against the store's knowledge graph (`genesis-osm sparql`).
    pub fn sparql(&self, query: &str) -> Result<String, LibraryError> {
        if query.trim().is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::sparql".to_string(),
                reason: "SPARQL query must not be empty".to_string(),
            });
        }
        self.run_cmd(&["sparql", "--query", query])
    }

    /// List objects in the application partition (`genesis-osm list`).
    pub fn list_objects(&self) -> Result<String, LibraryError> {
        let part_str = self.config.partition_id.to_string();
        self.run_cmd(&["list", "--partition", &part_str])
    }

    /// Read one stored object payload (`genesis-osm read`).
    pub fn read_object(&self, object_id: u64) -> Result<Vec<u8>, LibraryError> {
        if object_id < OSM_EDGE_DEFAULT_PARTITION {
            return Err(LibraryError::InvalidInput {
                context: "OsmEdgeBridge::read_object".to_string(),
                reason: format!("object_id {object_id} must be >= {OSM_EDGE_DEFAULT_PARTITION}"),
            });
        }
        let part_str = self.config.partition_id.to_string();
        let obj_str = object_id.to_string();
        let output = Command::new(&self.config.binary_path)
            .arg("--path")
            .arg(&self.config.store_path)
            .args(["read", "--partition", &part_str, "--object", &obj_str])
            .output()
            .map_err(|err| LibraryError::Storage {
                context: "OsmEdgeBridge::read_object".to_string(),
                reason: format!(
                    "failed to spawn {}: {err}",
                    self.config.binary_path.display()
                ),
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(LibraryError::Storage {
                context: "OsmEdgeBridge::read_object".to_string(),
                reason: format!("genesis-osm read failed: {}", stderr.trim()),
            });
        }
        Ok(output.stdout)
    }

    /// Query store health and object/partition counts (`genesis-osm status`).
    pub fn status(&self) -> Result<String, LibraryError> {
        self.run_cmd(&["status"])
    }

    pub(super) fn run_cmd(&self, args: &[&str]) -> Result<String, LibraryError> {
        let output = Command::new(&self.config.binary_path)
            .arg("--path")
            .arg(&self.config.store_path)
            .args(args)
            .output()
            .map_err(|err| LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd".to_string(),
                reason: format!(
                    "failed to spawn {}: {err}",
                    self.config.binary_path.display()
                ),
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd".to_string(),
                reason: format!(
                    "genesis-osm {:?} exited {:?}: {} {}",
                    args,
                    output.status.code(),
                    stderr.trim(),
                    stdout.trim()
                ),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    pub(super) fn run_cmd_with_stdin(
        &self,
        args: &[&str],
        stdin_bytes: &[u8],
    ) -> Result<String, LibraryError> {
        let mut child = Command::new(&self.config.binary_path)
            .arg("--path")
            .arg(&self.config.store_path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd_with_stdin".to_string(),
                reason: format!(
                    "failed to spawn {}: {err}",
                    self.config.binary_path.display()
                ),
            })?;
        let payload = stdin_bytes.to_vec();
        let writer = child.stdin.take().map(|mut stdin| {
            std::thread::spawn(move || -> std::io::Result<()> {
                stdin.write_all(&payload)?;
                stdin.flush()
            })
        });
        let output = child
            .wait_with_output()
            .map_err(|err| LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd_with_stdin".to_string(),
                reason: format!("failed waiting on genesis-osm: {err}"),
            })?;
        let write_res = match writer {
            Some(handle) => match handle.join() {
                Ok(res) => res,
                Err(_) => Err(std::io::Error::other("stdin writer thread panicked")),
            },
            None => Ok(()),
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd_with_stdin".to_string(),
                reason: format!(
                    "genesis-osm {:?} exited {:?}: {} {}",
                    args,
                    output.status.code(),
                    stderr.trim(),
                    stdout.trim()
                ),
            });
        }
        if let Err(err) = write_res {
            return Err(LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd_with_stdin".to_string(),
                reason: format!("failed writing stdin to genesis-osm: {err}"),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn run_cmd_capture(&self, args: &[&str]) -> Result<std::process::Output, LibraryError> {
        Command::new(&self.config.binary_path)
            .arg("--path")
            .arg(&self.config.store_path)
            .args(args)
            .output()
            .map_err(|err| LibraryError::Storage {
                context: "OsmEdgeBridge::run_cmd_capture".to_string(),
                reason: format!(
                    "failed to spawn {}: {err}",
                    self.config.binary_path.display()
                ),
            })
    }

    fn run_cmd_allow_failure(&self, args: &[&str]) -> Result<String, LibraryError> {
        let output = self.run_cmd_capture(args)?;
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locate the installed single `genesis-osm` executable without linking source crates.
#[must_use]
pub fn resolve_genesis_osm_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("GENESIS_OSM_BIN")
        && !custom.trim().is_empty()
    {
        let p = PathBuf::from(custom.trim());
        if is_executable_file(&p) {
            return Some(p);
        }
    }
    let names: &[&str] = if cfg!(windows) {
        &["genesis-osm.exe", "genesis-osm"]
    } else {
        &["genesis-osm"]
    };
    if let Ok(home) = std::env::var("HOME") {
        let local_bin = PathBuf::from(home).join(".local/bin");
        for name in names {
            let managed = local_bin.join(name);
            if is_executable_file(&managed) {
                return Some(managed);
            }
        }
    }
    if let Ok(path_env) = std::env::var("PATH") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        for dir in path_env.split(sep) {
            for name in names {
                let candidate = PathBuf::from(dir).join(name);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
