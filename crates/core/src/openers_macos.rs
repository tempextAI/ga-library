//! Four-tier macOS runtime application bundle resolution for external openers.
//!
//! Resolution precedence:
//! 1. Explicit flag or environment variable (`GA_READER_APP`, `GENESIS_APP_<NAME>`).
//! 2. LaunchServices resolution by `CFBundleIdentifier` (preferring `$GENESIS_APPS_DIR`).
//! 3. Canonical user-owned fleet install root (`${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}/<App>.app`).
//! 4. Migration-window fallback (`~/Applications`, `/Applications`).

use std::path::{Path, PathBuf};

use super::DEFAULT_OPENER_APP;
#[cfg(any(target_os = "macos", test))]
use super::{OpenerLaunchSpec, PrimaryDocumentType, SYSTEM_DEFAULT_OPENER};

/// Canonical user-owned macOS fleet application directory name under `$HOME`.
pub const DEFAULT_GENESIS_APPS_DIR_NAME: &str = "Genesis-Apps";

/// Canonical macOS `CFBundleIdentifier` for `ga-reader.app`.
pub const GA_READER_BUNDLE_ID: &str = "com.tempext.ga-reader";

/// Canonical macOS `CFBundleIdentifier` for `ga-library.app`.
pub const GA_LIBRARY_BUNDLE_ID: &str = "com.tempext.ga-library";

/// Canonical macOS `CFBundleIdentifier` for `Genesis Quiet Notes.app`.
pub const QUIET_NOTES_BUNDLE_ID: &str = "com.tempext.genesis.quiet-notes";

/// Validate a macOS `CFBundleIdentifier` string before querying LaunchServices.
#[must_use]
pub fn is_valid_bundle_id(bundle_id: &str) -> bool {
    let trimmed = bundle_id.trim();
    if trimmed.is_empty()
        || !trimmed.contains('.')
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.contains("..")
    {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Map a friendly application name or explicit bundle identifier to its
/// canonical macOS `CFBundleIdentifier` for LaunchServices resolution.
#[must_use]
pub fn known_macos_bundle_id(app_name: &str) -> Option<&str> {
    let trimmed = app_name.trim().trim_end_matches('/');
    if trimmed.eq_ignore_ascii_case(DEFAULT_OPENER_APP) {
        return Some(GA_READER_BUNDLE_ID);
    }
    if trimmed.eq_ignore_ascii_case("ga-library") {
        return Some(GA_LIBRARY_BUNDLE_ID);
    }
    if trimmed.eq_ignore_ascii_case("Genesis Quiet Notes") {
        return Some(QUIET_NOTES_BUNDLE_ID);
    }
    let lower = trimmed.to_ascii_lowercase();
    if !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !lower.ends_with(".app")
        && is_valid_bundle_id(trimmed)
    {
        return Some(trimmed);
    }
    None
}

/// Return explicit environment-variable override keys checked for a macOS
/// application name (for example `GA_READER_APP`, `GENESIS_APP_GA_READER`).
#[must_use]
pub fn macos_app_env_keys(app_name: &str) -> Vec<String> {
    let trimmed = app_name.trim().trim_end_matches('/');
    if trimmed.eq_ignore_ascii_case(DEFAULT_OPENER_APP)
        || trimmed.eq_ignore_ascii_case(GA_READER_BUNDLE_ID)
    {
        return vec![
            "GA_READER_APP".to_string(),
            "GENESIS_APP_GA_READER".to_string(),
        ];
    }
    if trimmed.eq_ignore_ascii_case("ga-library")
        || trimmed.eq_ignore_ascii_case(GA_LIBRARY_BUNDLE_ID)
    {
        return vec![
            "GA_LIBRARY_APP".to_string(),
            "GENESIS_APP_GA_LIBRARY".to_string(),
        ];
    }
    let mut suffix = String::new();
    let mut prev_sep = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            suffix.push(ch.to_ascii_uppercase());
            prev_sep = false;
        } else if !suffix.is_empty() && !prev_sep {
            suffix.push('_');
            prev_sep = true;
        }
    }
    let clean = suffix.trim_end_matches('_');
    if clean.is_empty() {
        Vec::new()
    } else {
        vec![format!("GENESIS_APP_{clean}")]
    }
}

/// Resolve the canonical user-owned macOS fleet application root from explicit
/// inputs: `${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}`.
#[must_use]
pub fn default_genesis_apps_dir_from(
    genesis_apps_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = genesis_apps_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir.to_path_buf());
    }
    home_dir
        .filter(|h| !h.as_os_str().is_empty())
        .map(|h| h.join(DEFAULT_GENESIS_APPS_DIR_NAME))
}

/// Query macOS LaunchServices (`mdfind`) for `.app` bundles matching a
/// `CFBundleIdentifier`. Invalid bundle identifiers fail closed with an empty
/// vector.
#[cfg(target_os = "macos")]
#[must_use]
pub fn lookup_launch_services_bundles(bundle_id: &str) -> Vec<PathBuf> {
    if !is_valid_bundle_id(bundle_id) {
        return Vec::new();
    }
    let query = format!("kMDItemCFBundleIdentifier == \"{bundle_id}\"");
    let Ok(output) = std::process::Command::new("mdfind").arg(query).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .filter(|path| {
            path.is_dir()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
        .collect()
}

/// Non-macOS stub returning no LaunchServices bundle entries.
#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn lookup_launch_services_bundles(_bundle_id: &str) -> Vec<PathBuf> {
    Vec::new()
}

/// Pure four-tier macOS runtime bundle resolver:
/// 1. Explicit flag or environment override (fails closed if set to a missing path).
/// 2. LaunchServices resolution by `CFBundleIdentifier` (preferring `$GENESIS_APPS_DIR`).
/// 3. Canonical fleet install root (`${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}/<App>.app`).
/// 4. Migration-window fallback (`~/Applications` and `/Applications`).
#[must_use]
pub fn resolve_macos_app_bundle_with_sources<FLs>(
    app_name: &str,
    explicit_override: Option<&Path>,
    lookup_bundle_id: FLs,
    genesis_apps_dir: Option<&Path>,
    home_dir: Option<&Path>,
    migration_roots: &[&Path],
) -> Option<PathBuf>
where
    FLs: FnOnce(&str) -> Vec<PathBuf>,
{
    let trimmed = app_name.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    // Tier 1: explicit flag or environment variable (fails closed if missing).
    if let Some(explicit) = explicit_override.filter(|p| !p.as_os_str().is_empty()) {
        return explicit.exists().then(|| explicit.to_path_buf());
    }

    let canonical_root = default_genesis_apps_dir_from(genesis_apps_dir, home_dir);

    // Tier 2: LaunchServices resolution by CFBundleIdentifier (prefer canonical root).
    if let Some(bundle_id) = known_macos_bundle_id(trimmed) {
        let candidates = lookup_bundle_id(bundle_id);
        if let Some(ref preferred_root) = canonical_root {
            for candidate in &candidates {
                if candidate.starts_with(preferred_root) && candidate.is_dir() {
                    return Some(candidate.clone());
                }
            }
        }
        for candidate in &candidates {
            if candidate.is_dir() {
                return Some(candidate.clone());
            }
        }
    }

    let bundle_name = if trimmed.to_ascii_lowercase().ends_with(".app") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.app")
    };

    // Tier 3: canonical user-owned fleet install root (${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}).
    if let Some(ref root) = canonical_root {
        let candidate = root.join(&bundle_name);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }

    // Tier 4: migration-window fallback under ~/Applications and configured fallback roots.
    if let Some(home) = home_dir.filter(|h| !h.as_os_str().is_empty()) {
        let user_legacy = home.join("Applications").join(&bundle_name);
        if user_legacy.is_dir() {
            return Some(user_legacy);
        }
    }
    for root in migration_roots {
        let candidate = root.join(&bundle_name);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Resolve an installed macOS application bundle for `app_name` using the live
/// process environment and LaunchServices in four-tier order:
/// (1) explicit env override (`GA_READER_APP`, `GENESIS_APP_<NAME>`),
/// (2) LaunchServices lookup by `CFBundleIdentifier`,
/// (3) `${GENESIS_APPS_DIR:-$HOME/Genesis-Apps}/<App>.app`,
/// (4) migration-window fallback (`~/Applications`, `/Applications`).
#[must_use]
pub fn resolve_macos_app_bundle(app_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let explicit_override = read_explicit_app_env_override(app_name);
        let genesis_apps_dir = non_empty_env_path("GENESIS_APPS_DIR");
        let home_dir = non_empty_env_path("HOME");
        resolve_macos_app_bundle_with_sources(
            app_name,
            explicit_override.as_deref(),
            lookup_launch_services_bundles,
            genesis_apps_dir.as_deref(),
            home_dir.as_deref(),
            &[Path::new("/Applications")],
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app_name;
        None
    }
}

#[cfg(target_os = "macos")]
pub(super) fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "macos")]
pub(super) fn read_explicit_app_env_override(app_name: &str) -> Option<PathBuf> {
    for key in macos_app_env_keys(app_name) {
        if let Some(path) = non_empty_env_path(&key) {
            return Some(path);
        }
    }
    None
}

pub(super) fn is_ga_reader_app(configured_app: &str) -> bool {
    let trimmed = configured_app.trim().trim_end_matches('/');
    if trimmed.eq_ignore_ascii_case(DEFAULT_OPENER_APP)
        || trimmed.eq_ignore_ascii_case(GA_READER_BUNDLE_ID)
    {
        return true;
    }
    Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case(DEFAULT_OPENER_APP))
}

#[cfg(any(target_os = "macos", test))]
fn is_direct_binary_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("app"))
}

#[cfg(any(target_os = "macos", test))]
fn is_explicit_app_path(configured_app: &str) -> bool {
    let trimmed = configured_app.trim();
    trimmed.contains('/') || trimmed.to_ascii_lowercase().ends_with(".app")
}

#[cfg(any(target_os = "macos", test))]
fn open_bundle_spec(
    doc_type: PrimaryDocumentType,
    configured_app: String,
    target_app: String,
    path_str: String,
    ga_reader: bool,
) -> OpenerLaunchSpec {
    let args = if ga_reader {
        vec![
            "-n".to_string(),
            "-a".to_string(),
            target_app,
            "--args".to_string(),
            "gui".to_string(),
            path_str,
        ]
    } else {
        vec!["-a".to_string(), target_app, path_str]
    };
    OpenerLaunchSpec {
        doc_type,
        configured_app,
        program: "open".to_string(),
        args,
    }
}

#[cfg(any(target_os = "macos", test))]
#[allow(clippy::too_many_arguments)]
pub(super) fn build_macos_launch_spec_with_sources<FLs>(
    doc_type: PrimaryDocumentType,
    configured_app: String,
    path_str: String,
    explicit_override: Option<&Path>,
    lookup_bundle_id: FLs,
    genesis_apps_dir: Option<&Path>,
    home_dir: Option<&Path>,
    migration_roots: &[&Path],
) -> OpenerLaunchSpec
where
    FLs: FnOnce(&str) -> Vec<PathBuf>,
{
    let ga_reader = is_ga_reader_app(&configured_app);

    if configured_app.eq_ignore_ascii_case(SYSTEM_DEFAULT_OPENER) {
        return OpenerLaunchSpec {
            doc_type,
            configured_app,
            program: "open".to_string(),
            args: vec![path_str],
        };
    }

    let app_path = Path::new(&configured_app);
    if is_direct_binary_path(app_path) {
        let args = if ga_reader {
            vec!["gui".to_string(), path_str]
        } else {
            vec![path_str]
        };
        return OpenerLaunchSpec {
            doc_type,
            configured_app: configured_app.clone(),
            program: configured_app,
            args,
        };
    }

    if is_explicit_app_path(&configured_app) {
        let target = configured_app.clone();
        return open_bundle_spec(doc_type, configured_app, target, path_str, ga_reader);
    }

    let non_empty_override = explicit_override.filter(|p| !p.as_os_str().is_empty());
    if let Some(resolved) = resolve_macos_app_bundle_with_sources(
        &configured_app,
        non_empty_override,
        lookup_bundle_id,
        genesis_apps_dir,
        home_dir,
        migration_roots,
    ) {
        if is_direct_binary_path(&resolved) {
            let args = if ga_reader {
                vec!["gui".to_string(), path_str]
            } else {
                vec![path_str]
            };
            return OpenerLaunchSpec {
                doc_type,
                configured_app,
                program: resolved.display().to_string(),
                args,
            };
        }
        return open_bundle_spec(
            doc_type,
            configured_app,
            resolved.display().to_string(),
            path_str,
            ga_reader,
        );
    }

    // Fail closed when an explicit env override was set to a missing path:
    // pass the missing path to `open -a` rather than silently picking another bundle.
    if let Some(missing_override) = non_empty_override {
        return open_bundle_spec(
            doc_type,
            configured_app,
            missing_override.display().to_string(),
            path_str,
            ga_reader,
        );
    }

    if ga_reader && let Some(home) = home_dir.filter(|h| !h.as_os_str().is_empty()) {
        let local_bin = home.join(".local/bin/ga-reader");
        if local_bin.is_file() {
            return OpenerLaunchSpec {
                doc_type,
                configured_app,
                program: local_bin.display().to_string(),
                args: vec!["gui".to_string(), path_str],
            };
        }
    }

    let target = configured_app.clone();
    open_bundle_spec(doc_type, configured_app, target, path_str, ga_reader)
}
