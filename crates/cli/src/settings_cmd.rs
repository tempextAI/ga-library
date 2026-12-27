//! CLI subcommands for unified `genesis-settings` configuration
//! (`ga-library settings {path|show|get|set|reset}`), themes (`ga-library themes`),
//! declarative keyboard bindings (`ga-library keybindings`), and opening cataloged
//! items (`ga-library open <id>`).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use clap::Subcommand;
use ga_library_core::{
    DEFAULT_OPENER_APP, LibraryAppSettings, LibraryStore, OpenerLaunchSpec, PrimaryDocumentType,
    available_themes, effective_keybindings,
};
use serde_json::json;

use crate::{Outcome, fail, ok};

/// Subcommands under `ga-library settings`.
#[derive(Debug, Subcommand)]
pub(crate) enum SettingsAction {
    /// Print the resolved path to `settings.toml`.
    Path,
    /// Show unified appearance, typography, API, keybindings, and per-type external opener settings.
    Show,
    /// Read one setting by dotted key (for example `appearance.dark_theme`, `typography.font_size_pt`).
    Get {
        /// Dotted key path inside `settings.toml`.
        key: String,
    },
    /// Set a dotted setting key (`appearance.dark_theme`, `typography.font_size_pt`, `typography.font_preset`)
    /// or a primary document type opener shorthand (`ebook`, `pdf`, `markdown`, `comic`, `audiobook`, `document`, `default`).
    Set {
        /// Dotted key (`appearance.dark_theme`, `typography.font_size_pt`) or primary document type (`pdf`, `ebook`, `default`).
        key: String,
        /// Value to set (theme name, non-Google font preset, point size 10..20, app name/path, or `system`).
        value: String,
    },
    /// Reset one primary document type (or all openers/settings when omitted) back to defaults.
    Reset {
        /// Optional primary document type (`ebook`, `pdf`, etc.) or `all` for full settings reset.
        scope: Option<String>,
    },
}

pub(crate) fn run_settings(home: &Path, dry_run: bool, action: &SettingsAction) -> Outcome {
    let readonly = dry_run
        || matches!(
            action,
            SettingsAction::Path | SettingsAction::Show | SettingsAction::Get { .. }
        );
    let store = match if readonly {
        LibraryStore::open_readonly(home)
    } else {
        LibraryStore::open(home)
    } {
        Ok(store) => store,
        Err(err) => return fail("settings", err.to_string()),
    };

    if matches!(action, SettingsAction::Path) {
        let path = store.app_settings_path();
        return ok(
            "settings.path",
            json!({
                "settings_path": path,
                "legacy_openers_path": store.settings_path(),
            }),
            path.display().to_string(),
        );
    }

    let mut app_settings = match store.load_app_settings() {
        Ok(s) => s,
        Err(err) => return fail("settings", err.to_string()),
    };

    match action {
        SettingsAction::Path => ok("settings.path", json!({}), ""),
        SettingsAction::Show => {
            let rows: Vec<serde_json::Value> = PrimaryDocumentType::ALL
                .into_iter()
                .map(|t| {
                    json!({
                        "type": t.wire_name(),
                        "label": t.label(),
                        "extensions": t.extensions_summary(),
                        "app": app_settings.openers.app_for_type(t),
                    })
                })
                .collect();
            let mut human = format!(
                "Settings ({})\n  theme:       {} (mode: {:?}, light: {}, dark: {})\n  typography:  preset={} size={}pt (serif: {})\n  default_app: {}\n",
                store.app_settings_path().display(),
                app_settings.active_theme_name(true),
                app_settings.appearance.mode,
                app_settings.appearance.light_theme,
                app_settings.appearance.dark_theme,
                app_settings.typography.font_preset,
                app_settings.typography.font_size_pt,
                app_settings.typography.serif_family,
                app_settings.openers.default_app
            );
            for t in PrimaryDocumentType::ALL {
                append_fmt(
                    &mut human,
                    format_args!(
                        "  {:<10} -> {:<22} ({})\n",
                        t.wire_name(),
                        app_settings.openers.app_for_type(t),
                        t.extensions_summary()
                    ),
                );
            }
            ok(
                "settings.show",
                json!({
                    "settings_path": store.app_settings_path(),
                    "legacy_openers_path": store.settings_path(),
                    "active_theme": app_settings.active_theme_name(true),
                    "app_settings": app_settings,
                    "settings": app_settings.openers,
                    "primary_types": rows,
                }),
                human.trim_end().to_string(),
            )
        }
        SettingsAction::Get { key } => match app_settings.get_key(key) {
            Ok(val) => ok(
                "settings.get",
                json!({
                    "key": key,
                    "value": val,
                    "settings_path": store.app_settings_path(),
                }),
                format!("{key} = {val}"),
            ),
            Err(err) => fail("settings.get", err.to_string()),
        },
        SettingsAction::Set { key, value } => {
            let trimmed = key.trim();
            if trimmed.contains('.') {
                let updated = match app_settings.set_key(trimmed, value) {
                    Ok(u) => u,
                    Err(err) => return fail("settings.set", err.to_string()),
                };
                if !dry_run && let Err(err) = store.save_app_settings(&updated) {
                    return fail("settings.set", err.to_string());
                }
                return ok(
                    "settings.set",
                    json!({
                        "dry_run": dry_run,
                        "key": trimmed,
                        "value": value.trim(),
                        "settings_path": store.app_settings_path(),
                        "app_settings": updated,
                        "settings": updated.openers,
                    }),
                    format!(
                        "Set {trimmed} = {}{}",
                        value.trim(),
                        if dry_run { " (dry-run)" } else { "" }
                    ),
                );
            }

            let target_label = if trimmed.eq_ignore_ascii_case("default") {
                if let Err(err) = app_settings.openers.set_default_app(value) {
                    return fail("settings.set", err.to_string());
                }
                "default".to_string()
            } else {
                let Some(parsed) = PrimaryDocumentType::parse_name(trimmed) else {
                    return fail(
                        "settings.set",
                        format!(
                            "unknown key or document type '{key}' (expected dotted key like appearance.dark_theme or ebook, pdf, markdown, comic, audiobook, document, default)"
                        ),
                    );
                };
                if let Err(err) = app_settings.openers.set_app_for_type(parsed, value) {
                    return fail("settings.set", err.to_string());
                }
                parsed.wire_name().to_string()
            };

            if !dry_run && let Err(err) = store.save_app_settings(&app_settings) {
                return fail("settings.set", err.to_string());
            }
            ok(
                "settings.set",
                json!({
                    "dry_run": dry_run,
                    "doc_type": target_label,
                    "app": value.trim(),
                    "settings_path": store.app_settings_path(),
                    "app_settings": app_settings,
                    "settings": app_settings.openers,
                }),
                format!(
                    "Set opener for {target_label} -> {}{}",
                    value.trim(),
                    if dry_run { " (dry-run)" } else { "" }
                ),
            )
        }
        SettingsAction::Reset { scope } => {
            let scope_label = match scope.as_deref() {
                Some(raw) if raw.eq_ignore_ascii_case("all") => {
                    app_settings = LibraryAppSettings::default();
                    "all-settings".to_string()
                }
                Some(raw) => {
                    let Some(parsed) = PrimaryDocumentType::parse_name(raw) else {
                        return fail(
                            "settings.reset",
                            format!(
                                "unknown reset scope '{raw}' (expected ebook, pdf, markdown, comic, audiobook, document, or all)"
                            ),
                        );
                    };
                    app_settings.openers.reset_type(parsed);
                    parsed.wire_name().to_string()
                }
                None => {
                    app_settings.openers.reset_all();
                    "all".to_string()
                }
            };
            if !dry_run && let Err(err) = store.save_app_settings(&app_settings) {
                return fail("settings.reset", err.to_string());
            }
            ok(
                "settings.reset",
                json!({
                    "dry_run": dry_run,
                    "scope": scope_label,
                    "default_app": DEFAULT_OPENER_APP,
                    "settings_path": store.app_settings_path(),
                    "app_settings": app_settings,
                    "settings": app_settings.openers,
                }),
                format!(
                    "Reset ({scope_label}) -> defaults ({DEFAULT_OPENER_APP}){}",
                    if dry_run { " (dry-run)" } else { "" }
                ),
            )
        }
    }
}

pub(crate) fn run_themes(home: &Path) -> Outcome {
    let active = LibraryStore::open_readonly(home)
        .and_then(|s| s.load_app_settings())
        .map(|s| s.active_theme_name(true).to_string())
        .unwrap_or_else(|_| "espresso-oak".to_string());
    let themes = available_themes();
    let mut human = format!("Available themes (active: {active})\n");
    for t in &themes {
        let marker = if t.id.eq_ignore_ascii_case(&active) {
            "*"
        } else {
            " "
        };
        let mode = if t.dark { "dark " } else { "light" };
        append_fmt(
            &mut human,
            format_args!(
                "  {marker} {:<20} [{}] {} / {}  ({})\n",
                t.id, mode, t.bg_hex, t.accent_hex, t.source
            ),
        );
    }
    ok(
        "themes",
        json!({
            "active_theme": active,
            "count": themes.len(),
            "themes": themes,
        }),
        human.trim_end().to_string(),
    )
}

pub(crate) fn run_keybindings(home: &Path) -> Outcome {
    let settings = match LibraryStore::open_readonly(home).and_then(|s| s.load_app_settings()) {
        Ok(s) => s,
        Err(err) => return fail("keybindings", err.to_string()),
    };
    let bindings = effective_keybindings(&settings);
    let mut human =
        String::from("ga-library Keyboard Bindings (Command Palette: Ctrl+K / Cmd+K)\n");
    for b in &bindings {
        append_fmt(
            &mut human,
            format_args!(
                "  {:<12} {:<22} [{}] {}\n",
                b.shortcut, b.action_id, b.category, b.label
            ),
        );
    }
    ok(
        "keybindings",
        json!({
            "command_palette": "Ctrl+K / Cmd+K",
            "count": bindings.len(),
            "keybindings": bindings,
        }),
        human.trim_end().to_string(),
    )
}

fn append_fmt(dst: &mut String, args: std::fmt::Arguments<'_>) {
    if std::fmt::Write::write_fmt(dst, args).is_err() {
        // Writing into an in-memory String is infallible.
    }
}

pub(crate) fn run_open_item(
    home: &Path,
    dry_run: bool,
    id_or_title: &str,
    app_override: Option<&str>,
) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(store) => store,
        Err(err) => return fail("open", err.to_string()),
    };
    let entries = match store.list_entries() {
        Ok(list) => list,
        Err(err) => return fail("open", err.to_string()),
    };
    let needle = id_or_title.trim();
    let Some(entry) = entries.iter().find(|e| {
        e.book_id.as_str() == needle
            || e.book_id.as_str().starts_with(needle)
            || e.title.eq_ignore_ascii_case(needle)
    }) else {
        return fail("open", format!("catalog item not found: '{needle}'"));
    };

    let mut settings = match store.load_opener_settings() {
        Ok(s) => s,
        Err(err) => return fail("open", err.to_string()),
    };
    if let Some(custom) = app_override {
        let doc_type = PrimaryDocumentType::from_media_format(entry.source_format);
        if let Err(err) = settings.set_app_for_type(doc_type, custom) {
            return fail("open", err.to_string());
        }
    }

    let spec = settings.build_launch_spec(entry.source_format, &entry.source_path);
    if !dry_run {
        if !entry.source_path.exists() {
            return fail(
                "open",
                format!(
                    "source file missing on disk: {}",
                    entry.source_path.display()
                ),
            );
        }
        if let Err(err) = launch_opener_spec(&spec) {
            return fail("open", err);
        }
    }

    ok(
        "open",
        json!({
            "dry_run": dry_run,
            "item_id": entry.book_id.as_str(),
            "title": entry.title,
            "source_path": entry.source_path,
            "source_format": entry.source_format,
            "launch": spec,
        }),
        format!(
            "{} '{}' with {} ({} {})",
            if dry_run { "Would open" } else { "Opened" },
            entry.title,
            spec.configured_app,
            spec.program,
            spec.args.join(" ")
        ),
    )
}

/// Spawn `spec` without blocking indefinitely or leaving zombie child processes.
///
/// Waits briefly (`<= 400 ms` for macOS `open`, `<= 150 ms` for direct binaries)
/// so immediate launch errors surface stderr cleanly, then reaps any running
/// child on a detached background thread.
pub(crate) fn launch_opener_spec(spec: &OpenerLaunchSpec) -> Result<(), String> {
    let mut child = Command::new(&spec.program)
        .args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            format!(
                "failed launching '{}' via {}: {err}",
                spec.configured_app, spec.program
            )
        })?;

    let wait_budget_ms = if spec.program == "open" {
        400_u64
    } else {
        150_u64
    };
    let poll_step = Duration::from_millis(20);
    let mut elapsed = 0_u64;
    while elapsed < wait_budget_ms {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut stderr_buf = String::new();
                if let Some(mut err_pipe) = child.stderr.take()
                    && err_pipe.read_to_string(&mut stderr_buf).is_err()
                {
                    stderr_buf.clear();
                }
                let detail = stderr_buf.trim();
                return Err(if detail.is_empty() {
                    format!("'{}' exited with status {status}", spec.configured_app)
                } else {
                    format!("'{}' failed: {detail}", spec.configured_app)
                });
            }
            Ok(None) => {
                std::thread::sleep(poll_step);
                elapsed = elapsed.saturating_add(20);
            }
            Err(err) => {
                return Err(format!("failed checking launcher status: {err}"));
            }
        }
    }

    if let Err(err) = std::thread::Builder::new()
        .name("ga-library-opener-reaper".to_string())
        .spawn(move || {
            if child.wait().is_err() {
                // Child already exited or was reaped by OS.
            }
        })
    {
        return Err(format!("failed spawning opener reaper thread: {err}"));
    }
    Ok(())
}
