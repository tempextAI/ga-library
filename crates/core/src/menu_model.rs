//! Cross-OS declarative menu model for `ga-library`.

use serde::{Deserialize, Serialize};

/// Target platform for accelerator formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuPlatform {
    /// macOS (Command primary modifier).
    MacOs,
    /// Windows (Control primary modifier).
    Windows,
    /// Linux (Control primary modifier).
    Linux,
    /// Web browser (Control primary modifier).
    Web,
}

impl MenuPlatform {
    /// Return the current host platform.
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::Linux
        }
    }
}

/// Bitflag keyboard modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers(u8);

impl Modifiers {
    /// No modifier keys.
    pub const NONE: Self = Self(0);
    /// Control key.
    pub const CTRL: Self = Self(1 << 0);
    /// Command / Super key.
    pub const CMD: Self = Self(1 << 1);
    /// Shift key.
    pub const SHIFT: Self = Self(1 << 2);
    /// Alt / Option key.
    pub const ALT: Self = Self(1 << 3);

    /// Combine two modifier sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Logical key identifier for menu accelerators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeySpec {
    /// Printable character key.
    Char(char),
}

/// Keyboard shortcut pairing a key with modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accelerator {
    /// Target key.
    pub key: KeySpec,
    /// Required modifiers.
    pub modifiers: Modifiers,
}

impl Accelerator {
    /// Construct an accelerator from explicit key and modifiers.
    #[must_use]
    pub const fn new(key: KeySpec, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    /// Construct a character-key accelerator.
    #[must_use]
    pub const fn char_key(ch: char, modifiers: Modifiers) -> Self {
        Self {
            key: KeySpec::Char(ch),
            modifiers,
        }
    }

    /// Parse a normalized shortcut token such as `"cmd-k"` or `"ctrl-shift-f"`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let mut mods = Modifiers::NONE;
        let mut key: Option<char> = None;
        for part in raw.split('-').filter(|p| !p.is_empty()) {
            match part {
                "cmd" | "meta" | "super" => mods = mods.union(Modifiers::CMD),
                "ctrl" | "control" => mods = mods.union(Modifiers::CTRL),
                "shift" => mods = mods.union(Modifiers::SHIFT),
                "alt" | "opt" | "option" => mods = mods.union(Modifiers::ALT),
                token => {
                    let mut chars = token.chars();
                    let ch = chars.next()?;
                    if chars.next().is_some() {
                        return None;
                    }
                    key = Some(ch);
                }
            }
        }
        Some(Self::char_key(key?, mods))
    }
}

/// Single entry inside a menu section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItemSpec {
    /// Stable action identifier (`""` for separators).
    pub id: String,
    /// Display label.
    pub label: String,
    /// Optional shortcut accelerator.
    pub accelerator: Option<Accelerator>,
    /// True when this entry represents a visual separator.
    pub separator: bool,
}

impl MenuItemSpec {
    /// Construct an actionable menu entry.
    #[must_use]
    pub fn action(id: &str, label: &str, accelerator: Option<Accelerator>) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            accelerator,
            separator: false,
        }
    }

    /// Construct a menu separator.
    #[must_use]
    pub fn separator() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            accelerator: None,
            separator: true,
        }
    }
}

/// Named top-level menu section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuSection {
    /// Menu title.
    pub title: String,
    /// Optional mnemonic character.
    pub mnemonic: Option<char>,
    /// Ordered entries.
    pub items: Vec<MenuItemSpec>,
}

impl MenuSection {
    /// Construct a menu section.
    #[must_use]
    pub fn new(title: &str, items: Vec<MenuItemSpec>) -> Self {
        Self {
            title: title.to_string(),
            mnemonic: None,
            items,
        }
    }

    /// Attach a mnemonic accelerator letter.
    #[must_use]
    pub const fn with_mnemonic(mut self, ch: char) -> Self {
        self.mnemonic = Some(ch);
        self
    }
}

/// Complete cross-OS menu specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuSpec {
    /// Platform this menu was built for.
    pub platform: MenuPlatform,
    /// Ordered menu sections.
    pub sections: Vec<MenuSection>,
}

impl MenuSpec {
    /// Construct a menu specification.
    #[must_use]
    pub fn new(platform: MenuPlatform, sections: Vec<MenuSection>) -> Self {
        Self { platform, sections }
    }
}
