//! Native Obsidian Vault adapter: `.obsidian/` root detection, YAML frontmatter
//! properties, inline `#tags` / `#nested/tags`, `[[wikilinks]]` / `![[embeds]]`,
//! full cross-vault backlink resolution, JSON Canvas (`.canvas`) indexing,
//! folder-to-collection mapping, and lossless metadata-retaining vault export.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::LibraryError;
use crate::frontmatter::{
    extract_first_h1, parse_yaml_mapping, sha256_hex, split_frontmatter, yaml_get_str,
    yaml_value_as_string_list,
};
use crate::item::{ItemId, LibraryItemInput, MediaFormat};
use crate::lc_taxonomy::classify_lc_section;
use crate::metadata::extract_document_metadata;
pub use crate::obsidian_export::{
    export_entries_to_obsidian_vault, export_entries_with_annotations_to_obsidian_vault,
    export_store_to_obsidian_vault,
};
use crate::store::{LibraryEntry, LibraryStore};

/// Maximum notes scanned per Obsidian vault (`4,000`).
const MAX_VAULT_NOTES: usize = 4_000;

/// Detected Obsidian vault configuration and metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsidianVaultInfo {
    /// Vault display name (directory basename).
    pub vault_name: String,
    /// Canonical root directory of the vault.
    pub root_dir: PathBuf,
    /// True when `.obsidian/` exists at `root_dir`.
    pub has_obsidian_dir: bool,
    /// Optional configured attachment folder from `.obsidian/app.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_folder: Option<String>,
    /// Keys discovered in `.obsidian/app.json`.
    #[serde(default)]
    pub config_keys: Vec<String>,
}

/// One `[[wikilink]]` or `![[embed]]` extracted from an Obsidian note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsidianLink {
    /// Raw link target without heading or display alias (e.g. `"Architecture/OSM"`).
    pub target: String,
    /// Optional heading or block reference (`#Section` or `#^block`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// Optional display alias (`|Readable Label`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// True when written as an embed (`![[...]]`).
    pub is_embed: bool,
}

/// One parsed Obsidian Markdown note with YAML properties, inline tags, links, and backlinks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsidianNote {
    /// Vault-relative POSIX path (e.g. `"Projects/Architecture.md"`).
    pub relative_path: String,
    /// Absolute local filesystem path.
    pub source_path: PathBuf,
    /// Resolved note title.
    pub title: String,
    /// Declared YAML `aliases` / `alias`.
    pub aliases: Vec<String>,
    /// Primary authors from YAML `author`/`authors`.
    pub authors: Vec<String>,
    /// Union of YAML tags and inline `#tags` (without leading `#`).
    pub tags: Vec<String>,
    /// Top-level subfolder name inside the vault (mapped to a collection).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_collection: Option<String>,
    /// Outbound wikilinks and embeds.
    pub links: Vec<ObsidianLink>,
    /// Vault-relative paths of notes linking to this note.
    pub backlinks: Vec<String>,
    /// Word count estimate.
    pub word_count: usize,
    /// Raw file size in bytes.
    pub file_bytes: u64,
    /// SHA-256 digest of file bytes.
    pub content_sha256: String,
}

/// One parsed Obsidian JSON Canvas (`.canvas`) file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsidianCanvas {
    /// Vault-relative POSIX path.
    pub relative_path: String,
    /// Absolute filesystem path.
    pub source_path: PathBuf,
    /// Canvas title (derived from filename).
    pub title: String,
    /// Number of nodes declared in JSON Canvas `nodes[]`.
    pub node_count: usize,
    /// Number of edges declared in JSON Canvas `edges[]`.
    pub edge_count: usize,
    /// Referenced note/asset paths inside file nodes.
    pub referenced_files: Vec<String>,
    /// File size in bytes.
    pub file_bytes: u64,
}

/// Complete scan of an Obsidian Vault including notes, canvases, assets, and resolved backlinks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsidianVaultScan {
    /// Vault configuration summary.
    pub info: ObsidianVaultInfo,
    /// Parsed Markdown notes with backlinks resolved.
    pub notes: Vec<ObsidianNote>,
    /// Parsed JSON Canvas files.
    pub canvases: Vec<ObsidianCanvas>,
    /// Non-Markdown/non-Canvas vault assets (PDFs, EPUBs, images).
    pub assets: Vec<PathBuf>,
    /// Unresolved `(source_relative_path, missing_target)` wikilinks.
    pub unresolved_links: Vec<(String, String)>,
}

/// Summary returned after syncing an Obsidian vault into [`LibraryStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsidianSyncReport {
    /// Vault display name.
    pub vault_name: String,
    /// Notes indexed into the library catalog.
    pub notes_indexed: usize,
    /// Canvases indexed into the library catalog.
    pub canvases_indexed: usize,
    /// Non-note assets indexed (PDFs, EPUBs, etc.).
    pub assets_indexed: usize,
    /// Total resolved wikilink edges across the vault.
    pub resolved_links: usize,
    /// Total unresolved wikilinks reported.
    pub unresolved_links: usize,
    /// True when the vault was newly registered in `sync.json`.
    pub source_registered: bool,
}

/// Summary returned after exporting a [`LibraryStore`] into an Obsidian Vault directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsidianExportReport {
    /// Destination vault directory.
    pub output_dir: PathBuf,
    /// Path to generated Home Map-of-Content (`Home.md`).
    pub home_note_path: PathBuf,
    /// Number of item notes exported.
    pub notes_written: usize,
}

/// Return `true` when `dir` is an Obsidian vault root containing a `.obsidian/` directory.
#[must_use]
pub fn is_obsidian_vault_dir(dir: &Path) -> bool {
    dir.is_dir() && dir.join(".obsidian").is_dir()
}

/// Scan an Obsidian vault directory, parsing notes, YAML properties, inline `#tags`,
/// `[[wikilinks]]`, `![[embeds]]`, backlinks, and `.canvas` files.
pub fn scan_obsidian_vault(dir: &Path) -> Result<ObsidianVaultScan, LibraryError> {
    if !dir.is_dir() {
        return Err(LibraryError::InvalidInput {
            context: "scan_obsidian_vault".to_string(),
            reason: format!("vault directory does not exist: {}", dir.display()),
        });
    }
    let root_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let vault_name = root_dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Obsidian Vault")
        .to_string();
    let obs_dir = root_dir.join(".obsidian");
    let has_obsidian_dir = obs_dir.is_dir();

    let mut attachment_folder = None;
    let mut config_keys = Vec::new();
    let app_json = obs_dir.join("app.json");
    if app_json.is_file()
        && let Ok(raw_cfg) = fs::read_to_string(&app_json)
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_cfg)
    {
        attachment_folder = map
            .get("attachmentFolderPath")
            .and_then(Value::as_str)
            .map(str::to_owned);
        config_keys = map.keys().cloned().collect();
    }

    let mut files = Vec::new();
    walk_vault_files(&root_dir, 0, &mut files);
    files.sort();

    let mut notes = Vec::new();
    let mut canvases = Vec::new();
    let mut assets = Vec::new();

    for path in files {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let rel_path = make_vault_relative_path(&root_dir, &path);
        match ext.as_deref() {
            Some("md" | "markdown") => {
                if notes.len() >= MAX_VAULT_NOTES {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&path) {
                    notes.push(parse_obsidian_note(&rel_path, &path, &raw));
                }
            }
            Some("canvas") => {
                if let Ok(raw) = fs::read_to_string(&path) {
                    canvases.push(parse_obsidian_canvas(&rel_path, &path, &raw));
                }
            }
            _ => assets.push(path),
        }
    }

    // Build case-insensitive lookup index from stem, full relative path (with/without `.md`), and aliases.
    let mut target_index: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, note) in notes.iter().enumerate() {
        let lower_rel = note.relative_path.to_ascii_lowercase();
        target_index.insert(lower_rel.clone(), idx);
        if let Some(no_ext) = lower_rel
            .strip_suffix(".md")
            .or_else(|| lower_rel.strip_suffix(".markdown"))
        {
            target_index.insert(no_ext.to_string(), idx);
        }
        if let Some(stem) = Path::new(&note.relative_path)
            .file_stem()
            .and_then(|s| s.to_str())
        {
            target_index.entry(stem.to_ascii_lowercase()).or_insert(idx);
        }
        for alias in &note.aliases {
            let key = alias.trim().to_ascii_lowercase();
            if !key.is_empty() {
                target_index.entry(key).or_insert(idx);
            }
        }
    }

    let mut asset_keys: BTreeSet<String> = BTreeSet::new();
    for asset in &assets {
        let rel = make_vault_relative_path(&root_dir, asset).to_ascii_lowercase();
        asset_keys.insert(rel);
        if let Some(name) = asset.file_name().and_then(|n| n.to_str()) {
            asset_keys.insert(name.to_ascii_lowercase());
        }
    }
    for c in &canvases {
        asset_keys.insert(c.relative_path.to_ascii_lowercase());
    }

    let mut unresolved_links = Vec::new();
    let mut backlink_edges: Vec<(usize, String)> = Vec::new();
    for note in &notes {
        for link in &note.links {
            let key = link.target.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            if let Some(&target_idx) = target_index.get(&key) {
                backlink_edges.push((target_idx, note.relative_path.clone()));
            } else if !asset_keys.contains(&key) {
                unresolved_links.push((note.relative_path.clone(), link.target.clone()));
            }
        }
    }
    for (target_idx, source_rel) in backlink_edges {
        if let Some(target_note) = notes.get_mut(target_idx)
            && !target_note.backlinks.iter().any(|b| b == &source_rel)
        {
            target_note.backlinks.push(source_rel);
        }
    }

    Ok(ObsidianVaultScan {
        info: ObsidianVaultInfo {
            vault_name,
            root_dir,
            has_obsidian_dir,
            attachment_folder,
            config_keys,
        },
        notes,
        canvases,
        assets,
        unresolved_links,
    })
}

/// Sync an Obsidian vault into [`LibraryStore`], retaining all YAML publishing metadata,
/// provenance hashes, wikilinks, backlinks, aliases, tags, and JSON Canvases.
pub fn sync_obsidian_vault_into_store(
    store: &LibraryStore,
    dir: &Path,
    register_source: bool,
) -> Result<ObsidianSyncReport, LibraryError> {
    let scan = scan_obsidian_vault(dir)?;
    let vault_col = format!("vault:{}", scan.info.vault_name);
    let mut notes_indexed = 0usize;
    let mut resolved_links = 0usize;

    for note in &scan.notes {
        let Ok(bytes) = fs::read(&note.source_path) else {
            continue;
        };
        let extracted = extract_document_metadata(
            &bytes,
            &note.source_path,
            MediaFormat::ObsidianNote,
            "obsidian-vault",
        );
        let group = note
            .folder_collection
            .as_deref()
            .unwrap_or(&scan.info.vault_name);
        let (lc_sec, default_call, _) = classify_lc_section(group, &note.title, None);
        let lc_section = extracted.lc_section.unwrap_or_else(|| lc_sec.to_string());
        let call_number = extracted.call_number.unwrap_or(default_call);

        let mut tags = note.tags.clone();
        for t in extracted.tags {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
        }
        if !tags.iter().any(|t| t.eq_ignore_ascii_case("obsidian")) {
            tags.push("obsidian".to_string());
        }

        let mut collections = vec![vault_col.clone()];
        if let Some(folder) = &note.folder_collection
            && !collections.iter().any(|c| c.eq_ignore_ascii_case(folder))
        {
            collections.push(folder.clone());
        }

        resolved_links += note.backlinks.len();
        let link_targets: Vec<String> = note.links.iter().map(|l| l.target.clone()).collect();
        let input = LibraryItemInput {
            item_id: ItemId::from_bytes(&bytes),
            title: note.title.clone(),
            authors: if note.authors.is_empty() {
                extracted.authors
            } else {
                note.authors.clone()
            },
            language: extracted.publishing.language.clone(),
            source_format: MediaFormat::ObsidianNote,
            source_path: note.source_path.clone(),
            file_size_bytes: note.file_bytes,
            word_count: note.word_count,
            section_count: 1,
            tags,
            collections,
            lc_section: Some(lc_section),
            call_number: Some(call_number),
            source_origin: Some("obsidian-vault".to_string()),
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: extracted.publishing,
            provenance: extracted.provenance,
        };
        let mut entry = LibraryEntry::from_input(input);
        entry.extensions.insert(
            "obsidian".to_string(),
            json!({
                "vault_name": scan.info.vault_name,
                "relative_path": note.relative_path,
                "aliases": note.aliases,
                "links": link_targets,
                "backlinks": note.backlinks,
                "content_sha256": note.content_sha256,
            }),
        );
        store.upsert_entry(entry)?;
        notes_indexed += 1;
    }

    let mut canvases_indexed = 0usize;
    for canvas in &scan.canvases {
        let Ok(bytes) = fs::read(&canvas.source_path) else {
            continue;
        };
        let extracted = extract_document_metadata(
            &bytes,
            &canvas.source_path,
            MediaFormat::ObsidianCanvas,
            "obsidian-vault",
        );
        let input = LibraryItemInput {
            item_id: ItemId::from_bytes(&bytes),
            title: canvas.title.clone(),
            authors: Vec::new(),
            language: "en".to_string(),
            source_format: MediaFormat::ObsidianCanvas,
            source_path: canvas.source_path.clone(),
            file_size_bytes: canvas.file_bytes,
            word_count: canvas.node_count,
            section_count: canvas.node_count.max(1),
            tags: vec!["obsidian".to_string(), "canvas".to_string()],
            collections: vec![vault_col.clone()],
            lc_section: Some("Z".to_string()),
            call_number: Some("Z30".to_string()),
            source_origin: Some("obsidian-vault".to_string()),
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: extracted.publishing,
            provenance: extracted.provenance,
        };
        let mut entry = LibraryEntry::from_input(input);
        entry.extensions.insert(
            "obsidian_canvas".to_string(),
            json!({
                "vault_name": scan.info.vault_name,
                "relative_path": canvas.relative_path,
                "node_count": canvas.node_count,
                "edge_count": canvas.edge_count,
                "referenced_files": canvas.referenced_files,
            }),
        );
        store.upsert_entry(entry)?;
        canvases_indexed += 1;
    }

    let mut assets_indexed = 0usize;
    for asset_path in &scan.assets {
        let supported = asset_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                crate::SUPPORTED_ITEM_EXTENSIONS
                    .iter()
                    .any(|allowed| ext.eq_ignore_ascii_case(allowed))
            });
        if !supported {
            continue;
        }
        if let Ok(mut entry) = store.register_file(asset_path, None, None) {
            entry.source_origin = Some("obsidian-vault".to_string());
            if !entry.collections.iter().any(|c| c == &vault_col) {
                entry.collections.push(vault_col.clone());
            }
            store.upsert_entry(entry)?;
            assets_indexed += 1;
        }
    }

    let source_registered = if register_source {
        store.register_obsidian_vault(&scan.info.root_dir)?
    } else {
        false
    };

    Ok(ObsidianSyncReport {
        vault_name: scan.info.vault_name,
        notes_indexed,
        canvases_indexed,
        assets_indexed,
        resolved_links,
        unresolved_links: scan.unresolved_links.len(),
        source_registered,
    })
}

fn parse_obsidian_note(rel_path: &str, source_path: &Path, raw: &str) -> ObsidianNote {
    let (fm_opt, body) = split_frontmatter(raw);
    let map = fm_opt.map(parse_yaml_mapping).unwrap_or_default();

    let title = yaml_get_str(&map, "title")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| extract_first_h1(body))
        .unwrap_or_else(|| {
            source_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled Note")
                .to_string()
        });

    let mut aliases = Vec::new();
    for key in ["aliases", "alias"] {
        if let Some(val) = map.get(key) {
            for a in yaml_value_as_string_list(val, true) {
                if !aliases.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) {
                    aliases.push(a);
                }
            }
        }
    }

    let mut authors = Vec::new();
    for key in ["author", "authors"] {
        if let Some(val) = map.get(key) {
            for a in yaml_value_as_string_list(val, false) {
                if !authors.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) {
                    authors.push(a);
                }
            }
        }
    }

    let mut tags = Vec::new();
    for key in ["tags", "tag"] {
        if let Some(val) = map.get(key) {
            for t in yaml_value_as_string_list(val, true) {
                let clean = t.trim_start_matches('#').to_string();
                if !clean.is_empty()
                    && !tags.iter().any(|x: &String| x.eq_ignore_ascii_case(&clean))
                {
                    tags.push(clean);
                }
            }
        }
    }
    for inline_tag in extract_inline_obsidian_tags(body) {
        if !tags.iter().any(|x| x.eq_ignore_ascii_case(&inline_tag)) {
            tags.push(inline_tag);
        }
    }

    let folder_collection = rel_path
        .split_once('/')
        .map(|(top, _)| top.trim().to_string())
        .filter(|s| !s.is_empty());

    let links = extract_obsidian_wikilinks(body);
    ObsidianNote {
        relative_path: rel_path.to_string(),
        source_path: source_path.to_path_buf(),
        title,
        aliases,
        authors,
        tags,
        folder_collection,
        links,
        backlinks: Vec::new(),
        word_count: body.split_whitespace().count(),
        file_bytes: raw.len() as u64,
        content_sha256: sha256_hex(raw.as_bytes()),
    }
}

fn parse_obsidian_canvas(rel_path: &str, source_path: &Path, raw: &str) -> ObsidianCanvas {
    let mut node_count = 0usize;
    let mut edge_count = 0usize;
    let mut referenced_files = Vec::new();

    if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw) {
        if let Some(nodes) = obj.get("nodes").and_then(Value::as_array) {
            node_count = nodes.len();
            for node in nodes {
                if let Some(file_ref) = node.get("file").and_then(Value::as_str)
                    && !file_ref.trim().is_empty()
                {
                    referenced_files.push(file_ref.trim().to_string());
                }
            }
        }
        if let Some(edges) = obj.get("edges").and_then(Value::as_array) {
            edge_count = edges.len();
        }
    }

    let title = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Canvas")
        .to_string();

    ObsidianCanvas {
        relative_path: rel_path.to_string(),
        source_path: source_path.to_path_buf(),
        title,
        node_count,
        edge_count,
        referenced_files,
        file_bytes: raw.len() as u64,
    }
}

fn extract_inline_obsidian_tags(body: &str) -> Vec<String> {
    let mut tags = Vec::new();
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
        let cleaned = strip_inline_code_spans(line);
        let chars: Vec<char> = cleaned.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            if chars[i] == '#' && (i == 0 || chars[i - 1].is_whitespace()) {
                let start = i + 1;
                let mut end = start;
                while end < chars.len()
                    && (chars[end].is_alphanumeric() || matches!(chars[end], '-' | '_' | '/'))
                {
                    end += 1;
                }
                if end > start {
                    let candidate: String = chars[start..end].iter().collect();
                    let has_letter = candidate.chars().any(char::is_alphabetic);
                    if has_letter
                        && !tags
                            .iter()
                            .any(|t: &String| t.eq_ignore_ascii_case(&candidate))
                    {
                        tags.push(candidate);
                    }
                }
                i = end;
            } else {
                i += 1;
            }
        }
    }
    tags
}

fn extract_obsidian_wikilinks(body: &str) -> Vec<ObsidianLink> {
    let mut out = Vec::new();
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
        let cleaned = strip_inline_code_spans(line);
        let mut cursor = 0usize;
        while let Some(rel) = cleaned[cursor..].find("[[") {
            let open = cursor + rel;
            let is_embed = open > 0 && cleaned.as_bytes()[open - 1] == b'!';
            let start = open + 2;
            let Some(end_rel) = cleaned[start..].find("]]") else {
                break;
            };
            let inside = &cleaned[start..start + end_rel];
            cursor = start + end_rel + 2;
            if inside.trim().is_empty() {
                continue;
            }
            let (target_and_heading, alias) = match inside.split_once('|') {
                Some((left, right)) => (
                    left,
                    Some(right.trim().to_string()).filter(|s| !s.is_empty()),
                ),
                None => (inside, None),
            };
            let (target, heading) = match target_and_heading.split_once('#') {
                Some((t, h)) => (
                    t.trim(),
                    Some(h.trim().to_string()).filter(|s| !s.is_empty()),
                ),
                None => (target_and_heading.trim(), None),
            };
            if !target.is_empty() {
                out.push(ObsidianLink {
                    target: target.to_string(),
                    heading,
                    alias,
                    is_embed,
                });
            }
        }
    }
    out
}

fn strip_inline_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    for ch in line.chars() {
        if ch == '`' {
            in_code = !in_code;
            out.push(' ');
        } else if in_code {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn walk_vault_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 || out.len() >= MAX_VAULT_NOTES * 2 {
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
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            walk_vault_files(&path, depth + 1, out);
        } else if meta.is_file() {
            out.push(path);
        }
    }
}

fn make_vault_relative_path(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
        .collect();
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsidian_vault_scan_resolves_properties_tags_wikilinks_backlinks_and_canvas()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let missing = tmp.path().join("does-not-exist");
        assert!(scan_obsidian_vault(&missing).is_err());
        let bad_store = LibraryStore::open(tmp.path().join("bad-lib"))?;
        assert!(sync_obsidian_vault_into_store(&bad_store, &missing, false).is_err());

        let file_not_dir = tmp.path().join("blocker");
        fs::write(&file_not_dir, b"x")?;
        assert!(export_store_to_obsidian_vault(&bad_store, &file_not_dir, "Bad").is_err());

        let vault = tmp.path().join("ResearchVault");
        fs::create_dir_all(vault.join(".obsidian"))?;
        fs::create_dir_all(vault.join("Systems"))?;
        fs::write(
            vault.join(".obsidian/app.json"),
            r#"{"attachmentFolderPath":"Assets"}"#,
        )?;
        fs::write(
            vault.join("Systems/Rust Notes.md"),
            "---\ntitle: \"Rust Notes\"\naliases: [RustLang]\nauthor: \"Tempext\"\ntags: [programming, rust/async]\nisbn: \"978-0-13-110362-7\"\n---\n# Rust Notes\n\nSee [[Overview#Summary|Overview]] and ![[Architecture.canvas]] with #systems/core.\n",
        )?;
        fs::write(
            vault.join("Overview.md"),
            "# Overview\n\nBack-references [[RustLang]] and missing [[GhostNote]].\n",
        )?;
        fs::write(
            vault.join("Architecture.canvas"),
            r#"{"nodes":[{"id":"n1","type":"file","file":"Overview.md"}],"edges":[]}"#,
        )?;

        assert!(is_obsidian_vault_dir(&vault));
        let scan = scan_obsidian_vault(&vault)?;
        assert_eq!(scan.info.attachment_folder.as_deref(), Some("Assets"));
        assert_eq!(scan.notes.len(), 2);
        assert_eq!(scan.canvases.len(), 1);
        assert_eq!(scan.canvases[0].node_count, 1);
        assert_eq!(scan.unresolved_links.len(), 1);

        let rust_note = scan.notes.iter().find(|n| n.title == "Rust Notes");
        assert!(rust_note.is_some());
        if let Some(rn) = rust_note {
            assert_eq!(rn.folder_collection.as_deref(), Some("Systems"));
            assert!(rn.tags.iter().any(|t| t == "systems/core"));
            assert!(rn.backlinks.iter().any(|b| b == "Overview.md"));
        }

        let store = LibraryStore::open(tmp.path().join("lib"))?;
        let synced = sync_obsidian_vault_into_store(&store, &vault, true)?;
        assert_eq!(synced.notes_indexed, 2);
        assert_eq!(synced.canvases_indexed, 1);
        assert!(synced.source_registered);

        let out_vault = tmp.path().join("ExportedVault");
        let exp = export_store_to_obsidian_vault(&store, &out_vault, "Exported Vault")?;
        assert_eq!(exp.notes_written, 3);
        assert!(is_obsidian_vault_dir(&out_vault));
        Ok(())
    }
}
