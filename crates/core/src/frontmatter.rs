//! Pure-Rust YAML frontmatter splitter, subset YAML mapping parser, and SHA-256 helper.
//!
//! Used by the digital-publishing metadata extractor, Google Open Knowledge Format
//! (OKF) adapter, and Obsidian Vault adapter without deprecated or C-backed YAML crates.

use std::collections::BTreeMap;

use serde_json::{Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// Encode arbitrary bytes as lowercase hexadecimal.
#[must_use]
pub fn hex_encode_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX_LOWER[usize::from(b >> 4)]));
        out.push(char::from(HEX_LOWER[usize::from(b & 0x0f)]));
    }
    out
}

/// Compute lowercase 64-character hex SHA-256 digest over raw bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    hex_encode_lower(&digest)
}

/// Split optional leading YAML frontmatter (`---` ... `---` or `...`) from a Markdown document.
///
/// Returns `(Some(yaml_block), body_after_closing_delimiter)` when a valid frontmatter
/// fence opens on line 1; otherwise `(None, raw)`. Preserves the exact bytes of the
/// body slice so OKF content-hash calculation matches SHA-256 over post-frontmatter bytes.
#[must_use]
pub fn split_frontmatter(raw: &str) -> (Option<&str>, &str) {
    let content = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = if let Some(rest) = content.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = content.strip_prefix("---\n") {
        rest
    } else {
        return (None, raw);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let yaml = &after_open[..offset];
            let body = &after_open[offset + line.len()..];
            return (Some(yaml), body);
        }
        offset += line.len();
    }

    let tail = &after_open[offset..];
    if tail == "---" || tail == "..." {
        return (Some(&after_open[..offset]), "");
    }

    (None, raw)
}

/// Parse a YAML mapping block (frontmatter or manifest) into a structured JSON-compatible map.
#[must_use]
pub fn parse_yaml_mapping(yaml: &str) -> BTreeMap<String, JsonValue> {
    let lines: Vec<(usize, &str)> = yaml
        .lines()
        .filter_map(|line| {
            let stripped = strip_yaml_comment(line);
            let trimmed_end = stripped.trim_end();
            if trimmed_end.trim().is_empty() {
                None
            } else {
                let indent = trimmed_end.len() - trimmed_end.trim_start_matches(' ').len();
                Some((indent, trimmed_end.trim_start_matches(' ')))
            }
        })
        .collect();

    let mut idx = 0usize;
    let map = parse_mapping_block(&lines, &mut idx, 0);
    map.into_iter().collect()
}

/// Extract a string value from a parsed YAML map by direct key or dot-separated nested path.
#[must_use]
pub fn yaml_get_str<'a>(map: &'a BTreeMap<String, JsonValue>, path: &str) -> Option<&'a str> {
    yaml_get_value(map, path).and_then(JsonValue::as_str)
}

/// Extract a JSON value from a parsed YAML map by direct key (e.g. `"class.okf.concept_id"`)
/// or nested object path (`class -> okf -> concept_id`).
#[must_use]
pub fn yaml_get_value<'a>(
    map: &'a BTreeMap<String, JsonValue>,
    path: &str,
) -> Option<&'a JsonValue> {
    if let Some(direct) = map.get(path) {
        return Some(direct);
    }
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut current = map.get(first)?;
    for seg in parts {
        current = current.as_object()?.get(seg)?;
    }
    Some(current)
}

/// Extract a string list from a parsed YAML value (YAML array, scalar string, or comma-separated).
#[must_use]
pub fn yaml_value_as_string_list(val: &JsonValue, split_commas: bool) -> Vec<String> {
    match val {
        JsonValue::Array(items) => items
            .iter()
            .filter_map(|v| match v {
                JsonValue::String(s) => Some(s.trim().to_string()),
                JsonValue::Number(n) => Some(n.to_string()),
                JsonValue::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        JsonValue::String(s) => {
            if split_commas && s.contains(',') {
                s.split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect()
            } else {
                let clean = s.trim();
                if clean.is_empty() {
                    Vec::new()
                } else {
                    vec![clean.to_string()]
                }
            }
        }
        JsonValue::Number(n) => vec![n.to_string()],
        _ => Vec::new(),
    }
}

/// Extract the first Markdown H1 heading (`# Title`) outside fenced code blocks.
#[must_use]
pub fn extract_first_h1(markdown: &str) -> Option<String> {
    let mut in_fence = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim().trim_end_matches('#').trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Escape a string as a safe double-quoted YAML scalar.
#[must_use]
pub fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parse_mapping_block(
    lines: &[(usize, &str)],
    idx: &mut usize,
    min_indent: usize,
) -> JsonMap<String, JsonValue> {
    let mut out = JsonMap::new();
    while *idx < lines.len() {
        let (indent, text) = lines[*idx];
        if indent < min_indent {
            break;
        }
        if text.starts_with("- ") || text == "-" {
            break;
        }
        let Some((key_raw, val_raw)) = split_key_value(text) else {
            *idx += 1;
            continue;
        };
        let key = unquote_scalar(key_raw.trim()).into_owned();
        *idx += 1;
        let trimmed_val = val_raw.trim();
        if !trimmed_val.is_empty() {
            out.insert(key, parse_inline_value(trimmed_val));
        } else if *idx < lines.len() && lines[*idx].0 > indent {
            let child_indent = lines[*idx].0;
            let child_val = if lines[*idx].1.starts_with("- ") || lines[*idx].1 == "-" {
                JsonValue::Array(parse_sequence_block(lines, idx, child_indent))
            } else {
                JsonValue::Object(parse_mapping_block(lines, idx, child_indent))
            };
            out.insert(key, child_val);
        } else {
            out.insert(key, JsonValue::Null);
        }
    }
    out
}

fn parse_sequence_block(
    lines: &[(usize, &str)],
    idx: &mut usize,
    seq_indent: usize,
) -> Vec<JsonValue> {
    let mut items = Vec::new();
    while *idx < lines.len() {
        let (indent, text) = lines[*idx];
        if indent < seq_indent {
            break;
        }
        if indent > seq_indent {
            *idx += 1;
            continue;
        }
        let Some(rest) = text
            .strip_prefix("- ")
            .or_else(|| if text == "-" { Some("") } else { None })
        else {
            break;
        };
        *idx += 1;
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            if *idx < lines.len() && lines[*idx].0 > indent {
                let child_indent = lines[*idx].0;
                if lines[*idx].1.starts_with("- ") || lines[*idx].1 == "-" {
                    items.push(JsonValue::Array(parse_sequence_block(
                        lines,
                        idx,
                        child_indent,
                    )));
                } else {
                    items.push(JsonValue::Object(parse_mapping_block(
                        lines,
                        idx,
                        child_indent,
                    )));
                }
            } else {
                items.push(JsonValue::Null);
            }
            continue;
        }

        if let Some((k, v)) = split_key_value(trimmed) {
            let mut obj = JsonMap::new();
            let key = unquote_scalar(k.trim()).into_owned();
            let v_trim = v.trim();
            if !v_trim.is_empty() {
                obj.insert(key, parse_inline_value(v_trim));
            } else if *idx < lines.len() && lines[*idx].0 > indent + 2 {
                let child_indent = lines[*idx].0;
                if lines[*idx].1.starts_with("- ") {
                    obj.insert(
                        key,
                        JsonValue::Array(parse_sequence_block(lines, idx, child_indent)),
                    );
                } else {
                    obj.insert(
                        key,
                        JsonValue::Object(parse_mapping_block(lines, idx, child_indent)),
                    );
                }
            } else {
                obj.insert(key, JsonValue::Null);
            }
            if *idx < lines.len() && lines[*idx].0 > indent {
                let sibling_indent = lines[*idx].0;
                let extra = parse_mapping_block(lines, idx, sibling_indent);
                for (ek, ev) in extra {
                    obj.insert(ek, ev);
                }
            }
            items.push(JsonValue::Object(obj));
        } else {
            items.push(parse_inline_value(trimmed));
        }
    }
    items
}

fn parse_inline_value(raw: &str) -> JsonValue {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let parts = split_flow_items(inner);
        return JsonValue::Array(parts.into_iter().map(|p| parse_inline_value(&p)).collect());
    }
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut map = JsonMap::new();
        for pair in split_flow_items(inner) {
            if let Some((k, v)) = split_key_value(&pair) {
                map.insert(
                    unquote_scalar(k.trim()).into_owned(),
                    parse_inline_value(v.trim()),
                );
            }
        }
        return JsonValue::Object(map);
    }
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        return JsonValue::String(unquote_scalar(trimmed).into_owned());
    }
    match trimmed {
        "null" | "~" => JsonValue::Null,
        "true" => JsonValue::Bool(true),
        "false" => JsonValue::Bool(false),
        _ => {
            if let Ok(i) = trimmed.parse::<i64>() {
                JsonValue::Number(i.into())
            } else if let Ok(f) = trimmed.parse::<f64>()
                && let Some(num) = serde_json::Number::from_f64(f)
            {
                JsonValue::Number(num)
            } else {
                JsonValue::String(trimmed.to_string())
            }
        }
    }
}

fn split_flow_items(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            cur.push(ch);
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                cur.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                cur.push(ch);
            }
            '[' | '{' if !in_single && !in_double => {
                depth += 1;
                cur.push(ch);
            }
            ']' | '}' if !in_single && !in_double => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if !in_single && !in_double && depth == 0 => {
                let s = cur.trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim().to_string();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b':' if !in_single && !in_double => {
                let next_ok =
                    idx + 1 == bytes.len() || bytes[idx + 1] == b' ' || bytes[idx + 1] == b'\t';
                if next_ok && idx > 0 {
                    return Some((&line[..idx], &line[idx + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote_scalar(s: &str) -> std::borrow::Cow<'_, str> {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        if !inner.contains('\\') {
            return std::borrow::Cow::Borrowed(inner);
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return std::borrow::Cow::Owned(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        let inner = &s[1..s.len() - 1];
        if !inner.contains("''") {
            return std::borrow::Cow::Borrowed(inner);
        }
        return std::borrow::Cow::Owned(inner.replace("''", "'"));
    }
    std::borrow::Cow::Borrowed(s)
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single
                && !in_double
                && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) =>
            {
                return &line[..idx];
            }
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_splitter_and_yaml_parser_round_trip() {
        let doc = "---\nid: note-1\ntitle: \"Local Retrieval\"\ntype: concept\ntags: [rust, okf]\nclass:\n  okf:\n    concept_id: local-retrieval\n    content_hash: \"abc\"\n---\n# Heading\n\nBody text.\n";
        let (fm, body) = split_frontmatter(doc);
        assert!(fm.is_some());
        assert_eq!(body, "# Heading\n\nBody text.\n");
        let parsed = parse_yaml_mapping(fm.unwrap_or_default());
        assert_eq!(yaml_get_str(&parsed, "title"), Some("Local Retrieval"));
        assert_eq!(
            yaml_get_str(&parsed, "class.okf.concept_id"),
            Some("local-retrieval")
        );
        assert!(yaml_get_value(&parsed, "tags").is_some());
        assert_eq!(hex_encode_lower(&[0x0a, 0xff]), "0aff");
        let tags = parsed
            .get("tags")
            .map(|v| yaml_value_as_string_list(v, false))
            .unwrap_or_default();
        assert_eq!(tags, vec!["rust", "okf"]);
        assert_eq!(extract_first_h1(body).as_deref(), Some("Heading"));
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(yaml_quote("a\"b"), "\"a\\\"b\"");
    }
}
