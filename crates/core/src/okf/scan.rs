//! Google OKF concept Markdown parser, compliance checkers, and filesystem helpers.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::frontmatter::{
    extract_first_h1, parse_yaml_mapping, sha256_hex, split_frontmatter, yaml_get_str,
    yaml_value_as_string_list,
};

use super::manifest::{OkfManifest, OkfTypeConfig};
use super::{MAX_OKF_CONCEPTS, OkfConceptDocument, OkfDiagnostic, OkfHashStatus};

pub(super) fn parse_okf_concept(
    bundle_id: &str,
    rel_path: &str,
    source_path: &Path,
    raw: &str,
    manifest: Option<&OkfManifest>,
    diagnostics: &mut Vec<OkfDiagnostic>,
) -> OkfConceptDocument {
    let (fm_opt, body) = split_frontmatter(raw);
    let computed_body_sha256 = sha256_hex(body.as_bytes());
    let computed_file_sha256 = sha256_hex(raw.as_bytes());

    let map = match fm_opt {
        Some(fm) => parse_yaml_mapping(fm),
        None => {
            diagnostics.push(OkfDiagnostic {
                code: "F001".to_string(),
                severity: "error".to_string(),
                file: rel_path.to_string(),
                message: "frontmatter absent or unparsable".to_string(),
            });
            BTreeMap::new()
        }
    };

    let doc_type = yaml_get_str(&map, "type").unwrap_or("").trim().to_string();
    if fm_opt.is_some() && doc_type.is_empty() {
        diagnostics.push(OkfDiagnostic {
            code: "F002".to_string(),
            severity: "error".to_string(),
            file: rel_path.to_string(),
            message: "`type` field absent or empty".to_string(),
        });
    }

    if let Some(m) = manifest
        && !m.types.is_empty()
        && !doc_type.is_empty()
    {
        let resolved = resolve_okf_type(&doc_type, &m.types);
        match resolved {
            None => diagnostics.push(OkfDiagnostic {
                code: "F101".to_string(),
                severity: "error".to_string(),
                file: rel_path.to_string(),
                message: format!("`type` value not in declared profile types: `{doc_type}`"),
            }),
            Some(cfg) => {
                for req in &cfg.required {
                    if req != "type" && crate::frontmatter::yaml_get_value(&map, req).is_none() {
                        diagnostics.push(OkfDiagnostic {
                            code: "F102".to_string(),
                            severity: "error".to_string(),
                            file: rel_path.to_string(),
                            message: format!("missing required field: `{req}`"),
                        });
                    }
                }
                for (prop, allowed) in &cfg.controlled_values {
                    if let Some(val) = crate::frontmatter::yaml_get_value(&map, prop) {
                        for item in yaml_value_as_string_list(val, false) {
                            if !allowed.iter().any(|a| a == &item) {
                                diagnostics.push(OkfDiagnostic {
                                    code: "F105".to_string(),
                                    severity: "error".to_string(),
                                    file: rel_path.to_string(),
                                    message: format!(
                                        "value `{item}` for `{prop}` outside controlled vocabulary"
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    let declared_content_hash = yaml_get_str(&map, "class.okf.content_hash")
        .or_else(|| yaml_get_str(&map, "content_hash"))
        .map(|s| {
            s.trim()
                .strip_prefix("sha256:")
                .unwrap_or(s.trim())
                .to_string()
        });

    let hash_status = match declared_content_hash.as_deref() {
        Some(declared) if !declared.is_empty() => {
            if declared.eq_ignore_ascii_case(&computed_body_sha256)
                || declared.eq_ignore_ascii_case(&computed_file_sha256)
            {
                OkfHashStatus::Verified
            } else {
                diagnostics.push(OkfDiagnostic {
                    code: "W08".to_string(),
                    severity: "warning".to_string(),
                    file: rel_path.to_string(),
                    message: format!(
                        "content hash mismatch (declared={declared}, body={computed_body_sha256})"
                    ),
                });
                OkfHashStatus::Mismatch
            }
        }
        _ => OkfHashStatus::Absent,
    };

    let concept_id = yaml_get_str(&map, "class.okf.concept_id")
        .or_else(|| yaml_get_str(&map, "id"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| rel_path.trim_start_matches('/').to_string());

    let title = yaml_get_str(&map, "title")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| extract_first_h1(body))
        .unwrap_or_else(|| {
            source_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled Concept")
                .replace(['-', '_'], " ")
        });

    let mut authors = Vec::new();
    for key in ["author", "authors"] {
        if let Some(v) = map.get(key) {
            for a in yaml_value_as_string_list(v, false) {
                if !authors.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) {
                    authors.push(a);
                }
            }
        }
    }
    let tags = map
        .get("tags")
        .map(|v| yaml_value_as_string_list(v, true))
        .unwrap_or_default();

    let outbound_links = extract_markdown_and_wiki_links(body);
    let word_count = body.split_whitespace().count();
    let file_bytes = raw.len() as u64;

    OkfConceptDocument {
        bundle_id: bundle_id.to_string(),
        concept_id,
        doc_type,
        title,
        authors,
        tags,
        relative_path: rel_path.to_string(),
        source_path: source_path.to_path_buf(),
        declared_content_hash,
        computed_body_sha256,
        computed_file_sha256,
        hash_status,
        outbound_links,
        word_count,
        file_bytes,
    }
}

pub(super) fn check_reserved_index(
    rel_path: &str,
    content: &str,
    is_root: bool,
    diagnostics: &mut Vec<OkfDiagnostic>,
) {
    let (fm_opt, _) = split_frontmatter(content);
    let Some(fm) = fm_opt else {
        return;
    };
    let map = parse_yaml_mapping(fm);
    let has_extra = map.keys().any(|k| k != "okf_version");
    if !is_root || has_extra {
        diagnostics.push(OkfDiagnostic {
            code: "R001".to_string(),
            severity: "error".to_string(),
            file: rel_path.to_string(),
            message: "frontmatter forbidden in index file (only `okf_version` allowed at root)"
                .to_string(),
        });
    }
}

pub(super) fn check_reserved_log(
    rel_path: &str,
    content: &str,
    diagnostics: &mut Vec<OkfDiagnostic>,
) {
    let (_, body) = split_frontmatter(content);
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            let heading = rest.trim();
            if !is_iso_date(heading) {
                diagnostics.push(OkfDiagnostic {
                    code: "R002".to_string(),
                    severity: "error".to_string(),
                    file: rel_path.to_string(),
                    message: format!("non-ISO date heading in log file: `{heading}`"),
                });
            }
        }
    }
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn resolve_okf_type<'a>(
    val_type: &str,
    types: &'a BTreeMap<String, OkfTypeConfig>,
) -> Option<&'a OkfTypeConfig> {
    if let Some(exact) = types.get(val_type) {
        return Some(exact);
    }
    for (k, cfg) in types {
        if k.eq_ignore_ascii_case(val_type)
            || cfg.aliases.iter().any(|a| a.eq_ignore_ascii_case(val_type))
        {
            return Some(cfg);
        }
    }
    None
}

pub(super) fn walk_bundle_files(
    dir: &Path,
    excludes: &[String],
    depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > 8 || out.len() >= MAX_OKF_CONCEPTS * 2 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "node_modules" || name == "target" {
            continue;
        }
        let p_str = path.to_string_lossy();
        if excludes.iter().any(|pat| {
            let clean = pat.trim_matches('*').trim_matches('/');
            !clean.is_empty() && p_str.contains(clean)
        }) {
            continue;
        }
        if meta.is_dir() {
            walk_bundle_files(&path, excludes, depth + 1, out);
        } else if meta.is_file() {
            out.push(path);
        }
    }
}

pub(super) fn make_root_relative_path(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
        .collect();
    format!("/{}", parts.join("/"))
}

fn extract_markdown_and_wiki_links(body: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Wikilinks [[target|alias]]
        let mut cursor = 0usize;
        while let Some(rel) = line[cursor..].find("[[") {
            let start = cursor + rel + 2;
            let Some(end_rel) = line[start..].find("]]") else {
                break;
            };
            let raw_target = &line[start..start + end_rel];
            let target = raw_target
                .split('|')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim();
            if !target.is_empty() && !links.iter().any(|l| l == target) {
                links.push(target.to_string());
            }
            cursor = start + end_rel + 2;
        }
        // Markdown links [text](href)
        let mut mcur = 0usize;
        while let Some(rel) = line[mcur..].find("](") {
            let start = mcur + rel + 2;
            let Some(end_rel) = line[start..].find(')') else {
                break;
            };
            let href = line[start..start + end_rel].trim();
            if !href.is_empty()
                && !href.starts_with("http://")
                && !href.starts_with("https://")
                && !href.starts_with('#')
                && !links.iter().any(|l| l == href)
            {
                links.push(href.to_string());
            }
            mcur = start + end_rel + 1;
        }
    }
    links
}

pub(crate) fn slugify_token(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Convert Unix epoch seconds to ISO-8601 `YYYY-MM-DD` (Howard Hinnant civil-from-days algorithm).
#[must_use]
pub(crate) fn epoch_to_iso_date(epoch_secs: u64) -> String {
    let z = (epoch_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}
