//! Dual-conformant Google OKF v0.2 bundle exporter (`okf-base.yaml`, `index.md`, `log.md`,
//! `concepts/*.md`) passing both `okf validate` (spec v0.2) and `okflint validate`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::annotations::{
    AnnotationFilter, AnnotationRecord, group_annotations_by_item,
    render_annotations_markdown_section,
};
use crate::error::LibraryError;
use crate::frontmatter::{sha256_hex, yaml_quote};
use crate::lc_taxonomy::lc_call_prefix;
use crate::store::{LibraryEntry, LibraryStore, now_epoch_secs};

use super::{OkfExportReport, epoch_to_iso_date, slugify_token};

/// Export all entries in [`LibraryStore`] to a dual-conformant Google OKF v0.2 bundle
/// (`okf-base.yaml`, `index.md`, `log.md`, and `concepts/*.md`) that passes both
/// `okf validate` (OKF spec v0.2, 0 errors / 0 warnings) and `okflint validate` cleanly
/// while retaining every item's digital-publishing and provenance metadata.
pub fn export_store_to_okf_bundle(
    store: &LibraryStore,
    out_dir: &Path,
    bundle_name: &str,
) -> Result<OkfExportReport, LibraryError> {
    let entries = store.list_entries()?;
    let annotations = store.list_annotations(&AnnotationFilter::default())?;
    export_entries_with_annotations_to_okf_bundle(&entries, &annotations, out_dir, bundle_name)
}

/// Export an explicit slice of [`LibraryEntry`] records (for example a persisted Reading Bag)
/// to a dual-conformant Google OKF v0.2 bundle (`okf-base.yaml`, `index.md`, `log.md`, `concepts/*.md`).
pub fn export_entries_to_okf_bundle(
    entries: &[LibraryEntry],
    out_dir: &Path,
    bundle_name: &str,
) -> Result<OkfExportReport, LibraryError> {
    export_entries_with_annotations_to_okf_bundle(entries, &[], out_dir, bundle_name)
}

/// Export an explicit slice of [`LibraryEntry`] records plus provenance-linked [`AnnotationRecord`]s
/// to a dual-conformant Google OKF v0.2 bundle (`okf-base.yaml`, `index.md`, `log.md`, `concepts/*.md`).
pub fn export_entries_with_annotations_to_okf_bundle(
    entries: &[LibraryEntry],
    annotations: &[AnnotationRecord],
    out_dir: &Path,
    bundle_name: &str,
) -> Result<OkfExportReport, LibraryError> {
    let concepts_dir = out_dir.join("concepts");
    fs::create_dir_all(&concepts_dir).map_err(|err| LibraryError::Storage {
        context: "export_store_to_okf_bundle".to_string(),
        reason: format!("cannot create {}: {err}", concepts_dir.display()),
    })?;

    let quoted_name = yaml_quote(bundle_name);
    let manifest_yaml = format!(
        r#"okf_version: "0.2"
base:
  name: {quoted_name}
  roots:
    - path: "."
  reserved_files:
    index: "index.md"
    log: "log.md"
profile:
  types:
    concept:
      required:
        - id
        - title
        - type
      optional:
        - description
        - generated
        - authors
        - tags
        - format
        - lc_section
        - call_number
        - isbn_13
        - isbn_10
        - asin
        - doi
        - lccn
        - oclc
        - publisher
        - published_date
        - rights
        - source_sha256
        - source_blake3
        - source_uri
        - class.okf.concept_id
        - class.okf.content_hash
"#
    );
    let manifest_path = out_dir.join("okf-base.yaml");
    fs::write(&manifest_path, manifest_yaml.as_bytes()).map_err(|err| LibraryError::Storage {
        context: "export_store_to_okf_bundle".to_string(),
        reason: format!("cannot write {}: {err}", manifest_path.display()),
    })?;

    let mut index_lines = vec![
        "---".to_string(),
        "okf_version: \"0.2\"".to_string(),
        "---".to_string(),
        String::new(),
        format!("# {bundle_name}"),
        String::new(),
        "Catalog index exported by `ga-library` with full bibliographic and provenance metadata."
            .to_string(),
        String::new(),
    ];

    let ann_by_item = group_annotations_by_item(annotations);
    let mut used_slugs = BTreeSet::new();
    let mut concepts_written = 0usize;

    for (idx, entry) in entries.iter().enumerate() {
        let base_slug = slugify_token(&entry.title);
        let mut slug = if base_slug.is_empty() {
            format!("item-{}", idx + 1)
        } else {
            base_slug
        };
        if !used_slugs.insert(slug.clone()) {
            slug = format!("{slug}-{}", idx + 1);
            used_slugs.insert(slug.clone());
        }
        let concept_id = format!("concept-{slug}");
        let item_anns = ann_by_item
            .get(entry.book_id.as_str())
            .map_or(&[][..], Vec::as_slice);
        let body = build_exported_concept_body(entry, item_anns);
        let body_sha = sha256_hex(body.as_bytes());
        let frontmatter = build_exported_concept_frontmatter(entry, &concept_id, &body_sha);
        let full_doc = format!("---\n{frontmatter}---\n{body}");
        let rel_file = format!("concepts/{slug}.md");
        let dest = out_dir.join(&rel_file);
        fs::write(&dest, full_doc.as_bytes()).map_err(|err| LibraryError::Storage {
            context: "export_store_to_okf_bundle".to_string(),
            reason: format!("cannot write {}: {err}", dest.display()),
        })?;
        let call = entry
            .call_number
            .as_deref()
            .unwrap_or_else(|| lc_call_prefix(entry.lc_section.as_deref().unwrap_or("A")));
        index_lines.push(format!(
            "- [{}]({rel_file}) — `{}` ({})",
            entry.title,
            call,
            entry.source_format.label()
        ));
        concepts_written += 1;
    }

    let index_path = out_dir.join("index.md");
    fs::write(
        &index_path,
        format!("{}\n", index_lines.join("\n")).as_bytes(),
    )
    .map_err(|err| LibraryError::Storage {
        context: "export_store_to_okf_bundle".to_string(),
        reason: format!("cannot write {}: {err}", index_path.display()),
    })?;

    let iso_day = epoch_to_iso_date(now_epoch_secs());
    let log_md = format!(
        "# Log\n\n## {iso_day}\n\n- Exported {concepts_written} catalog entries from `ga-library`.\n"
    );
    let log_path = out_dir.join("log.md");
    fs::write(&log_path, log_md.as_bytes()).map_err(|err| LibraryError::Storage {
        context: "export_store_to_okf_bundle".to_string(),
        reason: format!("cannot write {}: {err}", log_path.display()),
    })?;

    Ok(OkfExportReport {
        output_dir: out_dir.to_path_buf(),
        manifest_path,
        index_path,
        log_path,
        concepts_written,
    })
}

fn build_exported_concept_frontmatter(
    entry: &LibraryEntry,
    concept_id: &str,
    body_sha: &str,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("id: {}", yaml_quote(entry.book_id.as_str())));
    lines.push(format!("title: {}", yaml_quote(&entry.title)));
    lines.push("type: concept".to_string());
    let description = entry
        .publishing
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "{} catalog entry exported by ga-library ({})",
                entry.title,
                entry.source_format.label()
            )
        });
    lines.push(format!("description: {}", yaml_quote(&description)));
    // Omit `generated.at` to preserve deterministic byte-reproducible OKF v0.2 exports.
    lines.push("generated:".to_string());
    lines.push("  by: \"ga-library\"".to_string());
    if !entry.authors.is_empty() {
        let joined: Vec<String> = entry.authors.iter().map(|a| yaml_quote(a)).collect();
        lines.push(format!("authors: [{}]", joined.join(", ")));
    }
    if !entry.tags.is_empty() {
        let joined: Vec<String> = entry.tags.iter().map(|t| yaml_quote(t)).collect();
        lines.push(format!("tags: [{}]", joined.join(", ")));
    }
    lines.push(format!(
        "format: {}",
        yaml_quote(entry.source_format.label())
    ));
    if let Some(sec) = entry.lc_section.as_deref() {
        lines.push(format!("lc_section: {}", yaml_quote(sec)));
    }
    if let Some(call) = entry.call_number.as_deref() {
        lines.push(format!("call_number: {}", yaml_quote(call)));
    }
    if let Some(v) = entry.publishing.ids.isbn_13.as_deref() {
        lines.push(format!("isbn_13: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.isbn_10.as_deref() {
        lines.push(format!("isbn_10: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.asin.as_deref() {
        lines.push(format!("asin: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.doi.as_deref() {
        lines.push(format!("doi: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.lccn.as_deref() {
        lines.push(format!("lccn: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.ids.oclc.as_deref() {
        lines.push(format!("oclc: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.publisher.as_deref() {
        lines.push(format!("publisher: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.published_date.as_deref() {
        lines.push(format!("published_date: {}", yaml_quote(v)));
    }
    if let Some(v) = entry.publishing.rights.as_deref() {
        lines.push(format!("rights: {}", yaml_quote(v)));
    }
    if !entry.provenance.source_sha256.is_empty() {
        lines.push(format!(
            "source_sha256: {}",
            yaml_quote(&entry.provenance.source_sha256)
        ));
    }
    if !entry.provenance.source_blake3.is_empty() {
        lines.push(format!(
            "source_blake3: {}",
            yaml_quote(&entry.provenance.source_blake3)
        ));
    }
    if let Some(uri) = entry.provenance.source_uri.as_deref() {
        lines.push(format!("source_uri: {}", yaml_quote(uri)));
    }
    lines.push(format!("class.okf.concept_id: {}", yaml_quote(concept_id)));
    lines.push(format!("class.okf.content_hash: {}", yaml_quote(body_sha)));
    format!("{}\n", lines.join("\n"))
}

fn append_fmt(out: &mut String, args: std::fmt::Arguments<'_>) {
    if std::fmt::Write::write_fmt(out, args).is_err() {
        debug_assert!(false, "writing to String cannot fail");
    }
}

fn build_exported_concept_body(entry: &LibraryEntry, annotations: &[AnnotationRecord]) -> String {
    let mut out = String::with_capacity(256 + entry.title.len());
    append_fmt(&mut out, format_args!("# {}\n\n", entry.title));
    if let Some(desc) = entry.publishing.description.as_deref() {
        out.push_str(desc.trim());
        out.push_str("\n\n");
    }
    out.push_str("## Bibliographic Summary\n\n");
    append_fmt(
        &mut out,
        format_args!("- **Format:** {}\n", entry.source_format.label()),
    );
    if !entry.authors.is_empty() {
        append_fmt(
            &mut out,
            format_args!("- **Authors:** {}\n", entry.authors.join(", ")),
        );
    }
    if let Some(call) = entry.call_number.as_deref() {
        append_fmt(&mut out, format_args!("- **LC Call Number:** `{call}`\n"));
    }
    if let Some(id_disp) = entry.publishing.ids.preferred_display() {
        append_fmt(&mut out, format_args!("- **Identifier:** {id_disp}\n"));
    }
    if let Some(pub_name) = entry.publishing.publisher.as_deref() {
        append_fmt(&mut out, format_args!("- **Publisher:** {pub_name}\n"));
    }
    append_fmt(
        &mut out,
        format_args!("- **Source:** `{}`\n", entry.source_path.display()),
    );
    let ann_section = render_annotations_markdown_section(annotations);
    if !ann_section.is_empty() {
        out.push('\n');
        out.push_str(&ann_section);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_entries_to_okf_bundle_reports_storage_error_on_file_target()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let blocker = tmp.path().join("blocker");
        fs::write(&blocker, b"not a directory")?;
        assert!(matches!(
            export_entries_to_okf_bundle(&[], &blocker, "bundle"),
            Err(LibraryError::Storage { .. })
        ));
        assert!(matches!(
            export_entries_with_annotations_to_okf_bundle(&[], &[], &blocker, "bundle"),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
