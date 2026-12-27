//! Obsidian Vault exporter for `ga-library-core` (full store or filtered Reading Bag).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::json;

use crate::annotations::{
    AnnotationFilter, AnnotationRecord, group_annotations_by_item,
    render_annotations_obsidian_callouts,
};
use crate::error::LibraryError;
use crate::frontmatter::yaml_quote;
use crate::lc_taxonomy::CANONICAL_LOC_SECTIONS;
use crate::obsidian::ObsidianExportReport;
use crate::store::{LibraryEntry, LibraryStore};

/// Export all items in [`LibraryStore`] to a ready-to-open Obsidian Vault with `.obsidian/app.json`,
/// a Library-of-Congress organized `Home.md` MOC, and per-item Markdown notes retaining all metadata.
pub fn export_store_to_obsidian_vault(
    store: &LibraryStore,
    out_dir: &Path,
    vault_name: &str,
) -> Result<ObsidianExportReport, LibraryError> {
    let entries = store.list_entries()?;
    let annotations = store.list_annotations(&AnnotationFilter::default())?;
    export_entries_with_annotations_to_obsidian_vault(&entries, &annotations, out_dir, vault_name)
}

/// Export an explicit slice of [`LibraryEntry`] records (for example a persisted Reading Bag)
/// to a ready-to-open Obsidian Vault with `.obsidian/app.json`, `Home.md` MOC, and metadata notes.
pub fn export_entries_to_obsidian_vault(
    entries: &[LibraryEntry],
    out_dir: &Path,
    vault_name: &str,
) -> Result<ObsidianExportReport, LibraryError> {
    export_entries_with_annotations_to_obsidian_vault(entries, &[], out_dir, vault_name)
}

/// Export an explicit slice of [`LibraryEntry`] records plus provenance-linked [`AnnotationRecord`]s
/// to an Obsidian Vault with native `> [!quote]` / `> [!note]` callout blocks.
pub fn export_entries_with_annotations_to_obsidian_vault(
    entries: &[LibraryEntry],
    annotations: &[AnnotationRecord],
    out_dir: &Path,
    vault_name: &str,
) -> Result<ObsidianExportReport, LibraryError> {
    let obs_dir = out_dir.join(".obsidian");
    let catalog_dir = out_dir.join("Catalog");
    fs::create_dir_all(&obs_dir).map_err(|err| LibraryError::Storage {
        context: "export_store_to_obsidian_vault".to_string(),
        reason: format!("cannot create {}: {err}", obs_dir.display()),
    })?;
    fs::create_dir_all(&catalog_dir).map_err(|err| LibraryError::Storage {
        context: "export_store_to_obsidian_vault".to_string(),
        reason: format!("cannot create {}: {err}", catalog_dir.display()),
    })?;

    let app_cfg = json!({
        "attachmentFolderPath": "Attachments",
        "useMarkdownLinks": false,
        "newLinkFormat": "shortest",
        "gaLibraryVaultName": vault_name,
    });
    let app_json = serde_json::to_string_pretty(&app_cfg).map_err(|err| LibraryError::Format {
        context: "export_store_to_obsidian_vault".to_string(),
        reason: err.to_string(),
    })?;
    fs::write(obs_dir.join("app.json"), app_json.as_bytes()).map_err(|err| {
        LibraryError::Storage {
            context: "export_store_to_obsidian_vault".to_string(),
            reason: err.to_string(),
        }
    })?;

    let mut home_lines = vec![
        "---".to_string(),
        format!("title: {}", yaml_quote(vault_name)),
        "tags: [ga-library, moc]".to_string(),
        "---".to_string(),
        String::new(),
        format!("# {vault_name}"),
        String::new(),
    ];

    let ann_by_item = group_annotations_by_item(annotations);
    let mut used_names = BTreeSet::new();
    let mut section_buckets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut notes_written = 0usize;

    for (idx, entry) in entries.iter().enumerate() {
        let mut safe_stem = sanitize_obsidian_filename(&entry.title);
        if safe_stem.is_empty() {
            safe_stem = format!("Item {}", idx + 1);
        }
        if !used_names.insert(safe_stem.to_ascii_lowercase()) {
            safe_stem = format!("{safe_stem} ({})", idx + 1);
            used_names.insert(safe_stem.to_ascii_lowercase());
        }

        let item_anns = ann_by_item
            .get(entry.book_id.as_str())
            .map_or(&[][..], Vec::as_slice);
        let note_md = render_obsidian_entry_note(entry, item_anns);
        let note_path = catalog_dir.join(format!("{safe_stem}.md"));
        fs::write(&note_path, note_md.as_bytes()).map_err(|err| LibraryError::Storage {
            context: "export_store_to_obsidian_vault".to_string(),
            reason: format!("cannot write {}: {err}", note_path.display()),
        })?;
        let sec = entry
            .lc_section
            .as_deref()
            .unwrap_or("A")
            .to_ascii_uppercase();
        section_buckets.entry(sec).or_default().push(format!(
            "- [[{safe_stem}]] ({})",
            entry.source_format.label()
        ));
        notes_written += 1;
    }

    for sec in CANONICAL_LOC_SECTIONS {
        if let Some(items) = section_buckets.get(sec.code) {
            home_lines.push(format!("## {} — {}", sec.code, sec.name));
            home_lines.push(String::new());
            for line in items {
                home_lines.push(line.clone());
            }
            home_lines.push(String::new());
        }
    }

    let home_note_path = out_dir.join("Home.md");
    fs::write(
        &home_note_path,
        format!("{}\n", home_lines.join("\n")).as_bytes(),
    )
    .map_err(|err| LibraryError::Storage {
        context: "export_store_to_obsidian_vault".to_string(),
        reason: err.to_string(),
    })?;

    Ok(ObsidianExportReport {
        output_dir: out_dir.to_path_buf(),
        home_note_path,
        notes_written,
    })
}

fn render_obsidian_entry_note(entry: &LibraryEntry, annotations: &[AnnotationRecord]) -> String {
    let mut fm = Vec::new();
    fm.push(format!("title: {}", yaml_quote(&entry.title)));
    fm.push(format!("item_id: {}", yaml_quote(entry.book_id.as_str())));
    fm.push(format!(
        "format: {}",
        yaml_quote(entry.source_format.label())
    ));
    if !entry.authors.is_empty() {
        let joined: Vec<String> = entry.authors.iter().map(|a| yaml_quote(a)).collect();
        fm.push(format!("authors: [{}]", joined.join(", ")));
    }
    if !entry.tags.is_empty() {
        let joined: Vec<String> = entry.tags.iter().map(|t| yaml_quote(t)).collect();
        fm.push(format!("tags: [{}]", joined.join(", ")));
    }
    if let Some(v) = entry.lc_section.as_deref() {
        fm.push(format!("lc_section: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.call_number.as_deref() {
        fm.push(format!("call_number: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.isbn_13.as_deref() {
        fm.push(format!("isbn_13: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.isbn_10.as_deref() {
        fm.push(format!("isbn_10: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.asin.as_deref() {
        fm.push(format!("asin: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.doi.as_deref() {
        fm.push(format!("doi: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.lccn.as_deref() {
        fm.push(format!("lccn: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.publisher.as_deref() {
        fm.push(format!("publisher: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.published_date.as_deref() {
        fm.push(format!("published_date: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.rights.as_deref() {
        fm.push(format!("rights: {}", yaml_quote(v)));
    }
    if !entry.provenance.source_sha256.is_empty() {
        fm.push(format!(
            "source_sha256: {}",
            yaml_quote(&entry.provenance.source_sha256)
        ));
    }
    if let Some(uri) = entry.provenance.source_uri.as_deref() {
        fm.push(format!("source_uri: {}", yaml_quote(uri)));
    }
    let mut out = format!(
        "---\n{}\n---\n\n# {}\n\nCataloged from `{}`.\n",
        fm.join("\n"),
        entry.title,
        entry.source_path.display()
    );
    let callouts = render_annotations_obsidian_callouts(annotations);
    if !callouts.is_empty() {
        out.push('\n');
        out.push_str(&callouts);
    }
    out
}

fn sanitize_obsidian_filename(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_entries_to_obsidian_vault_reports_storage_error_on_file_target()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let blocker = tmp.path().join("blocker");
        fs::write(&blocker, b"not a directory")?;
        assert!(matches!(
            export_entries_to_obsidian_vault(&[], &blocker, "vault"),
            Err(LibraryError::Storage { .. })
        ));
        assert!(matches!(
            export_entries_with_annotations_to_obsidian_vault(&[], &[], &blocker, "vault"),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
