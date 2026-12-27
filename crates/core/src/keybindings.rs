//! Declarative keyboard bindings and cross-OS menu specification for
//! `ga-library` built on `genesis-menu-model`.

use crate::menu_model::{
    Accelerator, KeySpec, MenuItemSpec, MenuPlatform, MenuSection, MenuSpec, Modifiers,
};
use serde::{Deserialize, Serialize};

use crate::settings::LibraryAppSettings;

/// Declarative keyboard shortcut descriptor exposed by the desktop UI,
/// `Ctrl+K` / `Cmd+K` Command Palette, CLI (`ga-library keybindings`), and HTTP
/// API (`GET /v1/keybindings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingDescriptor {
    /// Stable command identifier (for example `"palette.open"`, `"theme.cycle"`).
    pub action_id: String,
    /// Short operator-facing command title.
    pub label: String,
    /// Logical command category (`"Command"`, `"View"`, `"Drawer"`, `"Appearance"`, `"Library"`, `"App"`).
    pub category: String,
    /// Primary display shortcut (may reflect an operator override from `settings.keybindings`).
    pub shortcut: String,
    /// Additional accepted aliases (for example `["Cmd+K", "Ctrl+K"]`).
    pub aliases: Vec<String>,
    /// Concise plain-language description shown in the Command Palette and docs.
    pub description: String,
}

/// Return the canonical default keyboard bindings for `ga-library`.
#[must_use]
pub fn default_keybindings() -> Vec<KeyBindingDescriptor> {
    vec![
        binding(
            "palette.open",
            "Open Command Palette",
            "Command",
            "Cmd+K",
            &["Cmd+K", "Ctrl+K", "cmd-k", "ctrl-k"],
            "Search and run any view, drawer, theme, font, zoom, or catalog command",
        ),
        binding(
            "search.focus",
            "Search Library",
            "Command",
            "Cmd+F",
            &["Cmd+F", "Ctrl+F", "/", "cmd-f", "ctrl-f"],
            "Focus and select the live library search input",
        ),
        binding(
            "edit.select_all",
            "Select All",
            "Edit",
            "Cmd+A",
            &["Cmd+A", "Ctrl+A", "cmd-a", "ctrl-a"],
            "Select all text in the active search bar, Command Palette, or Notes composer",
        ),
        binding(
            "edit.copy",
            "Copy Text or Citation",
            "Edit",
            "Cmd+C",
            &["Cmd+C", "Ctrl+C", "cmd-c", "ctrl-c"],
            "Copy active text selection or the selected volume citation to the OS clipboard",
        ),
        binding(
            "edit.paste",
            "Paste",
            "Edit",
            "Cmd+V",
            &["Cmd+V", "Ctrl+V", "cmd-v", "ctrl-v"],
            "Paste text from the OS clipboard into search, Command Palette, Notes, or Settings",
        ),
        binding(
            "edit.cut",
            "Cut",
            "Edit",
            "Cmd+X",
            &["Cmd+X", "Ctrl+X", "cmd-x", "ctrl-x"],
            "Cut text from the active search bar, Command Palette, or Notes composer",
        ),
        binding(
            "edit.undo",
            "Undo",
            "Edit",
            "Cmd+Z",
            &["Cmd+Z", "Ctrl+Z", "cmd-z", "ctrl-z"],
            "Undo the last text edit or Settings change",
        ),
        binding(
            "view.grid",
            "Oak Shelves View",
            "View",
            "1",
            &["1", "Cmd+1", "Ctrl+1", "grid"],
            "Switch shelf display to Oak Shelves cover grid",
        ),
        binding(
            "view.spines",
            "Spine Stacks View",
            "View",
            "2",
            &["2", "Cmd+2", "Ctrl+2", "spines"],
            "Switch shelf display to vertical standing Spine Stacks bookcase",
        ),
        binding(
            "view.table",
            "Archival Ledger View",
            "View",
            "3",
            &["3", "Cmd+3", "Ctrl+3", "table"],
            "Switch shelf display to dense bibliographic Ledger table",
        ),
        binding(
            "view.card_catalog",
            "3x5 LC Card Drawer",
            "View",
            "4",
            &["4", "Cmd+4", "Ctrl+4", "card-catalog"],
            "Switch shelf display to Library of Congress 3x5 archival catalog cards",
        ),
        binding(
            "catalog.add",
            "Add Document…",
            "Library",
            "Cmd+O",
            &["Cmd+O", "Ctrl+O", "cmd-o", "ctrl-o"],
            "Open the native file picker to ingest a document into the library",
        ),
        binding(
            "catalog.open",
            "Read Selected Item",
            "Library",
            "Enter",
            &["Enter", "Return"],
            "Open the selected item in its configured reader application",
        ),
        binding(
            "catalog.favorite",
            "Toggle Favorite",
            "Library",
            "Cmd+D",
            &["Cmd+D", "Ctrl+D", "f", "F", "cmd-d", "ctrl-d"],
            "Star or unstar the selected item as a favorite",
        ),
        binding(
            "catalog.remove",
            "Remove Selected Item from Catalog",
            "Library",
            "Cmd+Backspace",
            &[
                "Cmd+Backspace",
                "Ctrl+Backspace",
                "cmd-backspace",
                "ctrl-backspace",
            ],
            "Remove the selected item from the catalog without deleting the source file on disk",
        ),
        binding(
            "drawer.settings",
            "Open Settings & App Openers",
            "Drawer",
            "s",
            &["s", "S", "Cmd+,", "Ctrl+,", "cmd-,"],
            "Open or close Settings (theme, font, font size, and per-type app openers)",
        ),
        binding(
            "drawer.notes",
            "Open Notes & Highlights",
            "Drawer",
            "n",
            &["n", "N", "Cmd+Shift+N", "Ctrl+Shift+N", "cmd-shift-n"],
            "Open or close the Notes & Highlights inspector drawer for the selected item",
        ),
        binding(
            "theme.mode.toggle",
            "Toggle Light / Dark Mode",
            "Appearance",
            "Cmd+Shift+L",
            &["Cmd+Shift+L", "Ctrl+Shift+L", "cmd-shift-l", "ctrl-shift-l"],
            "Switch immediately between Light and Dark appearance modes",
        ),
        binding(
            "theme.cycle",
            "Cycle Theme",
            "Appearance",
            "Cmd+T",
            &["Cmd+T", "Ctrl+T", "cmd-t", "ctrl-t"],
            "Cycle through Evening Bookshop, Pine-Slate, Genesis, Flexoki, and GenTerm themes",
        ),
        binding(
            "font.cycle",
            "Cycle Font Preset",
            "Appearance",
            "Cmd+Shift+F",
            &["Cmd+Shift+F", "Ctrl+Shift+F", "cmd-shift-f"],
            "Cycle curated non-Google font presets (EB Garamond, IBM Plex Serif, IBM Plex Sans)",
        ),
        binding(
            "font.increase",
            "Increase Font Size",
            "Appearance",
            "Cmd+=",
            &[
                "Cmd+=",
                "Cmd++",
                "Cmd+Shift+=",
                "Ctrl+=",
                "Ctrl++",
                "Ctrl+Shift+=",
                "cmd-=",
            ],
            "Increase UI and shelf typography scale by 1 pt (up to 20 pt)",
        ),
        binding(
            "font.decrease",
            "Decrease Font Size",
            "Appearance",
            "Cmd+-",
            &["Cmd+-", "Cmd+_", "Ctrl+-", "Ctrl+_", "cmd--"],
            "Decrease UI and shelf typography scale by 1 pt (down to 10 pt)",
        ),
        binding(
            "font.reset",
            "Reset Font Size",
            "Appearance",
            "Cmd+0",
            &["Cmd+0", "Ctrl+0", "cmd-0"],
            "Reset typography scale to the 13 pt baseline",
        ),
        binding(
            "catalog.sync",
            "Sync Library Sources",
            "Library",
            "Cmd+R",
            &["Cmd+R", "Ctrl+R", "cmd-r", "ctrl-r"],
            "Rescan watched folders, LC archives, OKF bundles, and Obsidian vaults",
        ),
        binding(
            "catalog.page_next",
            "Next Shelf Page",
            "View",
            "Right",
            &["Right", "ArrowRight", "PageDown"],
            "Advance to the next shelf page",
        ),
        binding(
            "catalog.page_prev",
            "Previous Shelf Page",
            "View",
            "Left",
            &["Left", "ArrowLeft", "PageUp"],
            "Return to the previous shelf page",
        ),
        binding(
            "nav.first",
            "First Item",
            "View",
            "Home",
            &["Home", "Cmd+Up", "Ctrl+Up"],
            "Jump to the first item in the current shelf",
        ),
        binding(
            "nav.last",
            "Last Item",
            "View",
            "End",
            &["End", "Cmd+Down", "Ctrl+Down"],
            "Jump to the last item in the current shelf",
        ),
        binding(
            "catalog.reset_filters",
            "Close Overlay / Clear Filters",
            "Command",
            "Esc",
            &["Esc", "Escape"],
            "Cancel active edit, close Command Palette or drawer, or clear search and filters",
        ),
        binding(
            "app.quit",
            "Quit ga-library",
            "App",
            "Cmd+Q",
            &["Cmd+Q", "Ctrl+Q", "cmd-q", "ctrl-q"],
            "Close the native ga-library desktop window",
        ),
    ]
}

/// Return effective keyboard bindings with any custom overrides from `settings.keybindings` applied.
#[must_use]
pub fn effective_keybindings(settings: &LibraryAppSettings) -> Vec<KeyBindingDescriptor> {
    let mut bindings = default_keybindings();
    for item in &mut bindings {
        if let Some(custom) = settings.keybindings.get(&item.action_id) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                item.shortcut = trimmed.to_string();
                if !item.aliases.iter().any(|a| a.eq_ignore_ascii_case(trimmed)) {
                    item.aliases.insert(0, trimmed.to_string());
                }
            }
        }
    }
    bindings
}

/// Resolve a shortcut token (`"Ctrl+K"`, `"Cmd+T"`, `"1"`, `"Esc"`, or custom override)
/// into its [`KeyBindingDescriptor`].
#[must_use]
pub fn resolve_keybinding(
    token: &str,
    settings: &LibraryAppSettings,
) -> Option<KeyBindingDescriptor> {
    let needle = token.trim();
    if needle.is_empty() {
        return None;
    }
    effective_keybindings(settings).into_iter().find(|b| {
        b.shortcut.eq_ignore_ascii_case(needle)
            || b.action_id.eq_ignore_ascii_case(needle)
            || b.aliases.iter().any(|a| a.eq_ignore_ascii_case(needle))
    })
}

/// Build the canonical cross-OS [`MenuSpec`] for `ga-library` backed by `genesis-menu-model`.
#[must_use]
pub fn build_library_menu_spec(platform: MenuPlatform, settings: &LibraryAppSettings) -> MenuSpec {
    let primary = match platform {
        MenuPlatform::MacOs => Modifiers::CMD,
        MenuPlatform::Windows | MenuPlatform::Linux | MenuPlatform::Web => Modifiers::CTRL,
    };
    let palette_accel = parse_override_accel(settings, "palette.open")
        .unwrap_or_else(|| Accelerator::char_key('k', primary));
    let settings_accel = parse_override_accel(settings, "drawer.settings")
        .unwrap_or_else(|| Accelerator::char_key(',', primary));
    let notes_accel = parse_override_accel(settings, "drawer.notes")
        .unwrap_or_else(|| Accelerator::char_key('n', primary.union(Modifiers::SHIFT)));
    let add_accel = parse_override_accel(settings, "catalog.add")
        .unwrap_or_else(|| Accelerator::char_key('o', primary));
    let sync_accel = parse_override_accel(settings, "catalog.sync")
        .unwrap_or_else(|| Accelerator::char_key('r', primary));
    let quit_accel = parse_override_accel(settings, "app.quit")
        .unwrap_or_else(|| Accelerator::char_key('q', primary));
    let theme_mode_accel = parse_override_accel(settings, "theme.mode.toggle")
        .unwrap_or_else(|| Accelerator::char_key('l', primary.union(Modifiers::SHIFT)));
    let theme_accel = parse_override_accel(settings, "theme.cycle")
        .unwrap_or_else(|| Accelerator::char_key('t', primary));
    let font_accel = parse_override_accel(settings, "font.cycle")
        .unwrap_or_else(|| Accelerator::char_key('f', primary.union(Modifiers::SHIFT)));
    let zoom_in_accel = parse_override_accel(settings, "font.increase")
        .unwrap_or_else(|| Accelerator::char_key('=', primary));
    let zoom_out_accel = parse_override_accel(settings, "font.decrease")
        .unwrap_or_else(|| Accelerator::char_key('-', primary));
    let zoom_reset_accel = parse_override_accel(settings, "font.reset")
        .unwrap_or_else(|| Accelerator::char_key('0', primary));
    let undo_accel = parse_override_accel(settings, "edit.undo")
        .unwrap_or_else(|| Accelerator::char_key('z', primary));
    let cut_accel = parse_override_accel(settings, "edit.cut")
        .unwrap_or_else(|| Accelerator::char_key('x', primary));
    let copy_accel = parse_override_accel(settings, "edit.copy")
        .unwrap_or_else(|| Accelerator::char_key('c', primary));
    let paste_accel = parse_override_accel(settings, "edit.paste")
        .unwrap_or_else(|| Accelerator::char_key('v', primary));
    let select_all_accel = parse_override_accel(settings, "edit.select_all")
        .unwrap_or_else(|| Accelerator::char_key('a', primary));
    let find_accel = parse_override_accel(settings, "search.focus")
        .unwrap_or_else(|| Accelerator::char_key('f', primary));

    let file_section = MenuSection::new(
        "Library",
        vec![
            MenuItemSpec::action("palette.open", "Command Palette…", Some(palette_accel)),
            MenuItemSpec::action("catalog.add", "Add Document…", Some(add_accel)),
            MenuItemSpec::action("catalog.sync", "Sync Library Sources", Some(sync_accel)),
            MenuItemSpec::action("catalog.remove", "Remove Selected from Catalog", None),
            MenuItemSpec::separator(),
            MenuItemSpec::action(
                "drawer.settings",
                "Settings & App Openers…",
                Some(settings_accel),
            ),
            MenuItemSpec::action("drawer.notes", "Notes & Highlights", Some(notes_accel)),
            MenuItemSpec::separator(),
            MenuItemSpec::action("app.quit", "Quit ga-library", Some(quit_accel)),
        ],
    )
    .with_mnemonic('L');

    let edit_section = MenuSection::new(
        "Edit",
        vec![
            MenuItemSpec::action("edit.undo", "Undo", Some(undo_accel)),
            MenuItemSpec::separator(),
            MenuItemSpec::action("edit.cut", "Cut", Some(cut_accel)),
            MenuItemSpec::action("edit.copy", "Copy", Some(copy_accel)),
            MenuItemSpec::action("edit.paste", "Paste", Some(paste_accel)),
            MenuItemSpec::action("edit.select_all", "Select All", Some(select_all_accel)),
            MenuItemSpec::separator(),
            MenuItemSpec::action("search.focus", "Find in Library…", Some(find_accel)),
        ],
    )
    .with_mnemonic('E');

    let view_section = MenuSection::new(
        "View",
        vec![
            MenuItemSpec::action(
                "view.grid",
                "Oak Shelves",
                Some(Accelerator::new(KeySpec::Char('1'), primary)),
            ),
            MenuItemSpec::action(
                "view.spines",
                "Spine Stacks",
                Some(Accelerator::new(KeySpec::Char('2'), primary)),
            ),
            MenuItemSpec::action(
                "view.table",
                "Archival Ledger",
                Some(Accelerator::new(KeySpec::Char('3'), primary)),
            ),
            MenuItemSpec::action(
                "view.card_catalog",
                "3x5 LC Card Drawer",
                Some(Accelerator::new(KeySpec::Char('4'), primary)),
            ),
            MenuItemSpec::separator(),
            MenuItemSpec::action(
                "theme.mode.toggle",
                "Toggle Light / Dark Mode",
                Some(theme_mode_accel),
            ),
            MenuItemSpec::action("theme.cycle", "Cycle Theme", Some(theme_accel)),
            MenuItemSpec::action("font.cycle", "Cycle Font Preset", Some(font_accel)),
            MenuItemSpec::action("font.increase", "Increase Font Size", Some(zoom_in_accel)),
            MenuItemSpec::action("font.decrease", "Decrease Font Size", Some(zoom_out_accel)),
            MenuItemSpec::action("font.reset", "Reset Font Size", Some(zoom_reset_accel)),
        ],
    )
    .with_mnemonic('V');

    MenuSpec::new(platform, vec![file_section, edit_section, view_section])
}

fn parse_override_accel(settings: &LibraryAppSettings, action_id: &str) -> Option<Accelerator> {
    let raw = settings.keybindings.get(action_id)?;
    let normalized = raw.trim().to_ascii_lowercase().replace('+', "-");
    Accelerator::parse(&normalized)
}

fn binding(
    action_id: &str,
    label: &str,
    category: &str,
    shortcut: &str,
    aliases: &[&str],
    description: &str,
) -> KeyBindingDescriptor {
    KeyBindingDescriptor {
        action_id: action_id.to_string(),
        label: label.to_string(),
        category: category.to_string(),
        shortcut: shortcut.to_string(),
        aliases: aliases.iter().map(|s| (*s).to_string()).collect(),
        description: description.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybindings_and_menu_spec_cover_ctrl_k_views_theme_font_and_overrides() {
        let mut settings = LibraryAppSettings::default();
        let defaults = default_keybindings();
        assert!(defaults.iter().any(|b| b.action_id == "palette.open"));
        assert!(defaults.iter().any(|b| b.action_id == "font.increase"));
        assert!(defaults.iter().any(|b| b.action_id == "theme.cycle"));

        assert_eq!(
            resolve_keybinding("Ctrl+K", &settings).map(|b| b.action_id),
            Some("palette.open".to_string())
        );
        assert_eq!(
            resolve_keybinding("Cmd+K", &settings).map(|b| b.action_id),
            Some("palette.open".to_string())
        );
        assert!(resolve_keybinding("", &settings).is_none());
        assert!(resolve_keybinding("nonexistent", &settings).is_none());

        settings
            .keybindings
            .insert("palette.open".to_string(), "Cmd+P".to_string());
        let effective = effective_keybindings(&settings);
        assert_eq!(
            effective
                .iter()
                .find(|b| b.action_id == "palette.open")
                .map(|b| b.shortcut.as_str()),
            Some("Cmd+P")
        );
        assert_eq!(
            resolve_keybinding("Cmd+P", &settings).map(|b| b.action_id),
            Some("palette.open".to_string())
        );

        let menu = build_library_menu_spec(MenuPlatform::MacOs, &settings);
        assert_eq!(menu.sections.len(), 3);
        assert!(
            menu.sections[0]
                .items
                .iter()
                .any(|item| item.id == "palette.open")
        );
        assert!(
            menu.sections[0]
                .items
                .iter()
                .any(|item| item.id == "catalog.add")
        );
        assert!(
            menu.sections[1]
                .items
                .iter()
                .any(|item| item.id == "edit.copy")
        );
        assert!(
            menu.sections[1]
                .items
                .iter()
                .any(|item| item.id == "edit.paste")
        );
        assert!(
            menu.sections[1]
                .items
                .iter()
                .any(|item| item.id == "edit.select_all")
        );
        let grid_item = menu.sections[2]
            .items
            .iter()
            .find(|item| item.id == "view.grid");
        assert!(
            grid_item
                .and_then(|item| item.accelerator)
                .is_some_and(|acc| acc.modifiers == Modifiers::CMD),
            "macOS View menu shortcuts must require Cmd so digit typing in search stays free"
        );
        assert!(
            menu.sections[2]
                .items
                .iter()
                .any(|item| item.id == "theme.mode.toggle")
        );
        let linux_menu = build_library_menu_spec(MenuPlatform::Linux, &settings);
        assert_eq!(linux_menu.sections.len(), 3);
    }
}
