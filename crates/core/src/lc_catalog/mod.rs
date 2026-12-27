//! Optional Library of Congress Classification (21-class `A`–`Z` schedule),
//! structured LC call-number & Cutter notation parser/sorter, and classic
//! 3×5 Library of Congress Card Catalog entry renderer.
//!
//! Designed as a first-class optional cataloging view alongside the default
//! Curated Salon Grid and Metadata Table modes. Maps 1-to-1 with Genesis OSM
//! Edge KO v6.0 `metadata.domain_specific.loc`.

mod card;

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

pub use card::{LcCatalogCard, build_lc_catalog_card};

use crate::lc_taxonomy::{classify_lc_section, lc_call_prefix};
use crate::store::LibraryEntry;

/// One main class from the full 21-class Library of Congress Classification schedule (`A`–`Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LcMainClass {
    /// Single-letter LC main class (`A`, `B`, `C`, ..., `Z`).
    pub code: &'static str,
    /// Official Library of Congress main class title.
    pub title: &'static str,
    /// Five-department Salon macro-group (`A`, `H`, `Q`, `T`, `Z`).
    pub salon_department: &'static str,
}

/// Complete 21-class Library of Congress Classification main schedule.
pub const FULL_LC_MAIN_CLASSES: [LcMainClass; 21] = [
    LcMainClass {
        code: "A",
        title: "General Works",
        salon_department: "A",
    },
    LcMainClass {
        code: "B",
        title: "Philosophy, Psychology, Religion",
        salon_department: "H",
    },
    LcMainClass {
        code: "C",
        title: "Auxiliary Sciences of History",
        salon_department: "H",
    },
    LcMainClass {
        code: "D",
        title: "World History",
        salon_department: "H",
    },
    LcMainClass {
        code: "E",
        title: "History of the Americas",
        salon_department: "H",
    },
    LcMainClass {
        code: "F",
        title: "History of the Americas (Local)",
        salon_department: "H",
    },
    LcMainClass {
        code: "G",
        title: "Geography, Anthropology, Recreation",
        salon_department: "Q",
    },
    LcMainClass {
        code: "H",
        title: "Social Sciences",
        salon_department: "H",
    },
    LcMainClass {
        code: "J",
        title: "Political Science",
        salon_department: "H",
    },
    LcMainClass {
        code: "K",
        title: "Law",
        salon_department: "H",
    },
    LcMainClass {
        code: "L",
        title: "Education",
        salon_department: "Z",
    },
    LcMainClass {
        code: "M",
        title: "Music",
        salon_department: "A",
    },
    LcMainClass {
        code: "N",
        title: "Fine Arts",
        salon_department: "A",
    },
    LcMainClass {
        code: "P",
        title: "Language and Literature",
        salon_department: "A",
    },
    LcMainClass {
        code: "Q",
        title: "Science",
        salon_department: "Q",
    },
    LcMainClass {
        code: "R",
        title: "Medicine",
        salon_department: "Q",
    },
    LcMainClass {
        code: "S",
        title: "Agriculture",
        salon_department: "Q",
    },
    LcMainClass {
        code: "T",
        title: "Technology",
        salon_department: "T",
    },
    LcMainClass {
        code: "U",
        title: "Military Science",
        salon_department: "T",
    },
    LcMainClass {
        code: "V",
        title: "Naval Science",
        salon_department: "T",
    },
    LcMainClass {
        code: "Z",
        title: "Bibliography, Library Science & Information",
        salon_department: "Z",
    },
];

/// Look up an official LC main class entry by its leading letter (`A`–`Z`).
#[must_use]
pub fn lookup_lc_main_class(code: &str) -> Option<LcMainClass> {
    let first = code.trim().chars().next()?.to_ascii_uppercase();
    let needle = first.to_string();
    FULL_LC_MAIN_CLASSES
        .iter()
        .copied()
        .find(|c| c.code == needle)
}

/// Map any full 21-class LC class letter or call number to the 5-department Salon bucket (`A`/`H`/`Q`/`T`/`Z`).
#[must_use]
pub fn lc_class_to_salon_department(code: &str) -> &'static str {
    lookup_lc_main_class(code).map_or("A", |c| c.salon_department)
}

/// Parsed Library of Congress Call Number (e.g. `QA76.73 .R87 2026`).
///
/// Implements genuine Library of Congress shelf-order filing rules via [`Ord`]:
/// 1. Class letters sorted alphabetically (`Q` before `QA`, `QA` before `QB`).
/// 2. Whole class number sorted numerically (`76` before `100`, not string-lexicographically).
/// 3. Optional class decimal fraction sorted digit-by-digit (`73` before `8`).
/// 4. Primary Cutter letter alphabetically, then Cutter digits as a decimal fraction.
/// 5. Secondary Cutter (when present) by the same rule.
/// 6. Publication year ascending, followed by volume/copy suffix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LcCallNumber {
    /// 1–3 uppercase LC class letters (e.g. `"QA"`, `"T"`, `"Z"`).
    pub class_letters: String,
    /// Whole class number (`0` when absent, e.g. `76`).
    pub class_number: u32,
    /// Optional class decimal digits without leading dot (e.g. `"73"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_decimal: Option<String>,
    /// Optional primary Cutter number including leading dot (e.g. `".R87"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutter_1: Option<String>,
    /// Optional secondary Cutter number (e.g. `"G35"` or `".G35"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutter_2: Option<String>,
    /// Optional 4-digit publication year (e.g. `2026`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// Optional volume/copy/edition suffix (e.g. `"v.2"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

impl LcCallNumber {
    /// Parse a Library of Congress call number string (accepting both compact `"QA76.73.R87 2026"`
    /// and spaced `"QA 76.73 .R87 2026"` or simple `"T10.1"` notation).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut chars = trimmed.chars().peekable();
        let mut class_letters = String::new();
        while let Some(&ch) = chars.peek() {
            if ch.is_ascii_alphabetic() && class_letters.len() < 3 {
                class_letters.push(ch.to_ascii_uppercase());
                chars.next();
            } else {
                break;
            }
        }
        if class_letters.is_empty() {
            return None;
        }

        let rest: String = chars.collect();
        let rest = rest.trim();

        // Extract whole class number and optional numeric class decimal (`.73`) vs Cutter (`.R87`).
        let mut idx = 0usize;
        let bytes = rest.as_bytes();
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let class_number = if idx > 0 {
            rest[..idx].parse::<u32>().ok().unwrap_or(0)
        } else {
            0
        };

        let mut class_decimal: Option<String> = None;
        if idx < bytes.len()
            && bytes[idx] == b'.'
            && idx + 1 < bytes.len()
            && bytes[idx + 1].is_ascii_digit()
        {
            idx += 1;
            let dec_start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            if idx > dec_start {
                class_decimal = Some(rest[dec_start..idx].to_string());
            }
        }

        let tail = rest[idx..].trim();
        let mut cutter_1: Option<String> = None;
        let mut cutter_2: Option<String> = None;
        let mut year: Option<u16> = None;
        let mut suffix_parts: Vec<String> = Vec::new();

        for token in tokenize_lc_tail(tail) {
            if token.len() == 4
                && token.bytes().all(|b| b.is_ascii_digit())
                && year.is_none()
                && let Ok(y) = token.parse::<u16>()
                && (1400..=2999).contains(&y)
            {
                year = Some(y);
            } else if is_cutter_token(&token) {
                let normalized = normalize_cutter_token(&token);
                if cutter_1.is_none() {
                    cutter_1 = Some(normalized);
                } else if cutter_2.is_none() {
                    cutter_2 = Some(normalized);
                } else {
                    suffix_parts.push(token);
                }
            } else if !token.is_empty() {
                suffix_parts.push(token);
            }
        }

        let suffix = if suffix_parts.is_empty() {
            None
        } else {
            Some(suffix_parts.join(" "))
        };

        Some(Self {
            class_letters,
            class_number,
            class_decimal,
            cutter_1,
            cutter_2,
            year,
            suffix,
        })
    }

    /// Format as canonical single-line LC call number (e.g. `"QA76.73 .R87 2026"`).
    #[must_use]
    pub fn format_single_line(&self) -> String {
        let mut out = self.class_letters.clone();
        if self.class_number > 0 {
            out.push_str(&self.class_number.to_string());
        }
        if let Some(dec) = &self.class_decimal {
            out.push('.');
            out.push_str(dec);
        }
        if let Some(c1) = &self.cutter_1 {
            out.push(' ');
            out.push_str(c1);
        }
        if let Some(c2) = &self.cutter_2 {
            out.push(' ');
            out.push_str(c2.trim_start_matches('.'));
        }
        if let Some(y) = self.year {
            out.push(' ');
            out.push_str(&y.to_string());
        }
        if let Some(suf) = &self.suffix {
            out.push(' ');
            out.push_str(suf);
        }
        out
    }

    /// Format as stacked left-margin call-number lines for classic 3×5 catalog cards and book spines.
    #[must_use]
    pub fn to_spine_lines(&self) -> Vec<String> {
        let mut lines = vec![self.class_letters.clone()];
        if self.class_number > 0 {
            let mut num = self.class_number.to_string();
            if let Some(dec) = &self.class_decimal {
                num.push('.');
                num.push_str(dec);
            }
            lines.push(num);
        }
        if let Some(c1) = &self.cutter_1 {
            lines.push(c1.clone());
        }
        if let Some(c2) = &self.cutter_2 {
            lines.push(c2.trim_start_matches('.').to_string());
        }
        if let Some(y) = self.year {
            lines.push(y.to_string());
        }
        if let Some(suf) = &self.suffix {
            lines.push(suf.clone());
        }
        lines
    }

    /// Leading LC main class letter (`"A"`–`"Z"`).
    #[must_use]
    pub fn main_class_letter(&self) -> String {
        self.class_letters
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "A".to_string())
    }
}

impl Ord for LcCallNumber {
    fn cmp(&self, other: &Self) -> Ordering {
        self.class_letters
            .cmp(&other.class_letters)
            .then_with(|| self.class_number.cmp(&other.class_number))
            .then_with(|| {
                self.class_decimal
                    .as_deref()
                    .unwrap_or("")
                    .cmp(other.class_decimal.as_deref().unwrap_or(""))
            })
            .then_with(|| compare_cutter_opt(self.cutter_1.as_deref(), other.cutter_1.as_deref()))
            .then_with(|| compare_cutter_opt(self.cutter_2.as_deref(), other.cutter_2.as_deref()))
            .then_with(|| self.year.cmp(&other.year))
            .then_with(|| self.suffix.cmp(&other.suffix))
    }
}

impl PartialOrd for LcCallNumber {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Generate a deterministic Library of Congress Cutter number (e.g. `".K68"` for `"Knuth"`)
/// following the official Library of Congress Cutter Table (G 63).
#[must_use]
pub fn generate_lc_cutter(name_or_title: &str) -> String {
    let surname = extract_filing_word(name_or_title);
    let mut chars = surname.chars().filter(char::is_ascii_alphabetic);
    let Some(first) = chars.next() else {
        return ".A1".to_string();
    };
    let initial = first.to_ascii_uppercase();
    let second = chars.next().map(|c| c.to_ascii_lowercase());
    let third = chars.next().map(|c| c.to_ascii_lowercase());

    let d1 = match second {
        None => '1',
        Some(ch) => lc_cutter_second_digit(initial, ch),
    };
    let mut out = format!(".{initial}{d1}");
    if let Some(ch3) = third {
        out.push(lc_cutter_expansion_digit(ch3));
    }
    out
}

/// Derive or parse a structured [`LcCallNumber`] for any [`LibraryEntry`].
///
/// Uses the entry's explicit `call_number` if parseable; otherwise synthesizes
/// a valid LC notation from `lc_section` (or heuristic LC classification),
/// a deterministic Cutter number from primary author/title, and publication year.
#[must_use]
pub fn resolve_entry_call_number(entry: &LibraryEntry) -> LcCallNumber {
    if let Some(raw) = entry.call_number.as_deref()
        && let Some(mut parsed) = LcCallNumber::parse(raw)
    {
        if parsed.cutter_1.is_none() {
            let basis = entry
                .authors
                .first()
                .map(String::as_str)
                .unwrap_or(&entry.title);
            parsed.cutter_1 = Some(generate_lc_cutter(basis));
        }
        if parsed.year.is_none() {
            parsed.year = entry.publishing.publication_year();
        }
        return parsed;
    }

    let sec = entry.lc_section.as_deref().unwrap_or_else(|| {
        let group = entry
            .collections
            .first()
            .or_else(|| entry.tags.first())
            .map(String::as_str)
            .unwrap_or("general");
        classify_lc_section(group, &entry.title, None).0
    });
    let prefix = lc_call_prefix(sec);
    let mut base = LcCallNumber::parse(prefix).unwrap_or(LcCallNumber {
        class_letters: "A".to_string(),
        class_number: 10,
        class_decimal: None,
        cutter_1: None,
        cutter_2: None,
        year: None,
        suffix: None,
    });
    let basis = entry
        .authors
        .first()
        .map(String::as_str)
        .unwrap_or(&entry.title);
    base.cutter_1 = Some(generate_lc_cutter(basis));
    base.year = entry.publishing.publication_year();
    base
}

fn tokenize_lc_tail(tail: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for part in tail.split_whitespace() {
        if part.starts_with('.') && part.matches('.').count() > 1 {
            for seg in part.split('.').filter(|s| !s.is_empty()) {
                tokens.push(format!(".{seg}"));
            }
        } else {
            tokens.push(part.to_string());
        }
    }
    tokens
}

fn is_cutter_token(token: &str) -> bool {
    let clean = token.trim_start_matches('.');
    let mut chars = clean.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.clone().count() >= 1 && chars.all(|c| c.is_ascii_digit())
}

fn normalize_cutter_token(token: &str) -> String {
    let clean = token.trim_start_matches('.');
    let mut chars = clean.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest: String = chars.collect();
    format!(".{}{rest}", first.to_ascii_uppercase())
}

fn compare_cutter_opt(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => x.trim_start_matches('.').cmp(y.trim_start_matches('.')),
    }
}

fn extract_filing_word(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((surname, _)) = trimmed.split_once(',') {
        return surname.trim().to_string();
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() >= 2 {
        // Strip leading English articles when filing by title; otherwise use last token as surname.
        let first_lower = words[0].to_ascii_lowercase();
        if matches!(first_lower.as_str(), "the" | "a" | "an") {
            return words[1].to_string();
        }
        return words[words.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn lc_cutter_second_digit(initial: char, second: char) -> char {
    match initial {
        'A' | 'E' | 'I' | 'O' | 'U' => match second {
            'a'..='b' => '2',
            'c'..='d' => '3',
            'e'..='l' => '4',
            'm'..='n' => '5',
            'o'..='p' => '6',
            'q'..='r' => '7',
            's'..='t' => '8',
            _ => '9',
        },
        'S' => match second {
            'a' => '2',
            'b'..='c' => '3',
            'd'..='e' => '4',
            'f'..='i' => '5',
            'j'..='p' => '6',
            'q'..='t' => '7',
            'u' => '8',
            _ => '9',
        },
        _ => match second {
            'a'..='d' => '3',
            'e'..='h' => '4',
            'i'..='n' => '5',
            'o'..='q' => '6',
            'r'..='t' => '7',
            'u'..='x' => '8',
            _ => '9',
        },
    }
}

fn lc_cutter_expansion_digit(ch: char) -> char {
    match ch {
        'a'..='d' => '3',
        'e'..='h' => '4',
        'i'..='l' => '5',
        'm'..='o' => '6',
        'p'..='s' => '7',
        't'..='v' => '8',
        _ => '9',
    }
}
