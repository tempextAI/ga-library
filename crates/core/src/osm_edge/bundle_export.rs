//! Genesis OSM KO v6.0 bundle exporter (`manifest.json` + `kos.jsonl`) for `genesis-osm bundle-load`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::annotations::{AnnotationFilter, AnnotationRecord};
use crate::error::LibraryError;
use crate::item::MediaFormat;
use crate::lc_catalog::build_lc_catalog_card;
use crate::store::{LibraryEntry, LibraryStore, now_epoch_secs};

use super::{
    KO_V6_SCHEMA_VERSION, KoV6Envelope, OSM_EDGE_DEFAULT_PARTITION, build_ko_v6_envelope,
    derive_ko_id,
};

/// Summary of an exported `genesis-osm-ko-bundle` (`manifest.json` + `kos.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsmBundleExportReport {
    /// Directory containing `manifest.json` and `kos.jsonl`.
    pub bundle_dir: PathBuf,
    /// Number of KO records written to `kos.jsonl`.
    pub node_count: usize,
    /// Number of graph relationships embedded across records.
    pub edge_count: usize,
}

/// Export all catalog items in [`LibraryStore`] into a `genesis-osm-ko-bundle` directory
/// (`manifest.json` + `kos.jsonl`) ready for `genesis-osm bundle-load`.
///
/// Retains every item's validated KO v6.0 envelope, LC catalog card, digital-publishing
/// metadata, provenance hashes, and resolved Obsidian/OKF cross-document graph edges.
pub fn export_store_to_osm_bundle(
    store: &LibraryStore,
    out_dir: &Path,
    partition_id: u64,
) -> Result<OsmBundleExportReport, LibraryError> {
    let entries = store.list_entries()?;
    let annotations = store.list_annotations(&AnnotationFilter::default())?;
    export_entries_with_annotations_to_osm_bundle(&entries, &annotations, out_dir, partition_id)
}

/// Export an explicit slice of [`LibraryEntry`] records (for example a persisted Reading Bag)
/// into a `genesis-osm-ko-bundle` directory (`manifest.json` + `kos.jsonl`).
pub fn export_entries_to_osm_bundle(
    entries: &[LibraryEntry],
    out_dir: &Path,
    partition_id: u64,
) -> Result<OsmBundleExportReport, LibraryError> {
    export_entries_with_annotations_to_osm_bundle(entries, &[], out_dir, partition_id)
}

/// Export an explicit slice of [`LibraryEntry`] records plus provenance-linked [`AnnotationRecord`]s
/// into a `genesis-osm-ko-bundle` directory (`manifest.json` + `kos.jsonl`) with `urn:genesis:rel:annotates` edges.
pub fn export_entries_with_annotations_to_osm_bundle(
    entries: &[LibraryEntry],
    annotations: &[AnnotationRecord],
    out_dir: &Path,
    partition_id: u64,
) -> Result<OsmBundleExportReport, LibraryError> {
    if partition_id < OSM_EDGE_DEFAULT_PARTITION {
        return Err(LibraryError::InvalidInput {
            context: "export_store_to_osm_bundle".to_string(),
            reason: format!(
                "partition_id {partition_id} must be >= {OSM_EDGE_DEFAULT_PARTITION} (0x10000)"
            ),
        });
    }
    fs::create_dir_all(out_dir).map_err(|err| LibraryError::Storage {
        context: "export_store_to_osm_bundle".to_string(),
        reason: format!("cannot create {}: {err}", out_dir.display()),
    })?;

    // Build target index (title/stem/relative_path -> ko_id) so wikilinks/OKF links become SPARQL edges.
    let mut ko_ids: Vec<String> = Vec::with_capacity(entries.len());
    let mut envelopes: Vec<KoV6Envelope> = Vec::with_capacity(entries.len());
    let mut target_lookup: BTreeMap<String, String> = BTreeMap::new();

    for entry in entries {
        let payload = crate::io_util::read_optional_bytes_bounded(
            &entry.source_path,
            crate::io_util::MAX_DOCUMENT_READ_BYTES,
            "export_store_to_osm_bundle",
        )?
        .unwrap_or_else(|| entry.title.as_bytes().to_vec());
        let env = build_ko_v6_envelope(entry, &payload, partition_id)?;
        let ko_id = env.id.clone();
        register_target_aliases(entry, &ko_id, &mut target_lookup);
        ko_ids.push(ko_id);
        envelopes.push(env);
    }

    let mut jsonl_lines = Vec::with_capacity(entries.len() + annotations.len());
    let mut edge_count = 0usize;

    for ((entry, ko_id), env) in entries.iter().zip(ko_ids.iter()).zip(envelopes.iter()) {
        let relationships = collect_entry_relationships(entry, ko_id, &target_lookup);
        edge_count += relationships.len();
        let line_val = build_entry_ko_json(entry, ko_id, env, relationships);
        let encoded = serde_json::to_string(&line_val).map_err(|err| LibraryError::Format {
            context: "export_store_to_osm_bundle".to_string(),
            reason: err.to_string(),
        })?;
        jsonl_lines.push(encoded);
    }

    let item_to_ko: BTreeMap<String, String> = entries
        .iter()
        .zip(ko_ids.iter())
        .map(|(entry, ko_id)| (entry.book_id.as_str().to_string(), ko_id.clone()))
        .collect();
    for ann in annotations {
        let Some(target_ko) = item_to_ko.get(ann.item_id.as_str()) else {
            continue;
        };
        let ann_payload = serde_json::to_vec(ann).map_err(|err| LibraryError::Format {
            context: "export_entries_with_annotations_to_osm_bundle".to_string(),
            reason: err.to_string(),
        })?;
        let ann_ko_id = derive_ko_id("finding", &ann_payload)?;
        let line_val = build_annotation_ko_json(ann, &ann_ko_id, target_ko);
        let encoded = serde_json::to_string(&line_val).map_err(|err| LibraryError::Format {
            context: "export_entries_with_annotations_to_osm_bundle".to_string(),
            reason: err.to_string(),
        })?;
        jsonl_lines.push(encoded);
        edge_count += 1;
    }

    let node_count = jsonl_lines.len();
    let manifest_val = json!({
        "format": "genesis-osm-ko-bundle",
        "version": "1.0",
        "ko_version": KO_V6_SCHEMA_VERSION,
        "source": "ga-library",
        "node_count": node_count,
        "edge_count": edge_count,
        "created_at": now_epoch_secs().to_string(),
    });
    let manifest_str =
        serde_json::to_string_pretty(&manifest_val).map_err(|err| LibraryError::Format {
            context: "export_store_to_osm_bundle".to_string(),
            reason: err.to_string(),
        })?;
    fs::write(out_dir.join("manifest.json"), manifest_str.as_bytes()).map_err(|err| {
        LibraryError::Storage {
            context: "export_store_to_osm_bundle".to_string(),
            reason: err.to_string(),
        }
    })?;
    let mut kos_body = jsonl_lines.join("\n");
    if !kos_body.is_empty() {
        kos_body.push('\n');
    }
    fs::write(out_dir.join("kos.jsonl"), kos_body.as_bytes()).map_err(|err| {
        LibraryError::Storage {
            context: "export_store_to_osm_bundle".to_string(),
            reason: err.to_string(),
        }
    })?;

    Ok(OsmBundleExportReport {
        bundle_dir: out_dir.to_path_buf(),
        node_count,
        edge_count,
    })
}

fn register_target_aliases(
    entry: &LibraryEntry,
    ko_id: &str,
    target_lookup: &mut BTreeMap<String, String>,
) {
    target_lookup.insert(entry.title.to_ascii_lowercase(), ko_id.to_string());
    if let Some(stem) = entry.source_path.file_stem().and_then(|s| s.to_str()) {
        target_lookup.insert(stem.to_ascii_lowercase(), ko_id.to_string());
    }
    if let Some(obs) = entry.extensions.get("obsidian") {
        if let Some(rel) = obs.get("relative_path").and_then(Value::as_str) {
            let lower = rel.to_ascii_lowercase();
            target_lookup.insert(lower.clone(), ko_id.to_string());
            if let Some(stripped) = lower.strip_suffix(".md") {
                target_lookup.insert(stripped.to_string(), ko_id.to_string());
            }
        }
        if let Some(aliases) = obs.get("aliases").and_then(Value::as_array) {
            for a in aliases.iter().filter_map(Value::as_str) {
                target_lookup.insert(a.to_ascii_lowercase(), ko_id.to_string());
            }
        }
    }
    if let Some(okf) = entry.extensions.get("okf")
        && let Some(cid) = okf.get("concept_id").and_then(Value::as_str)
    {
        target_lookup.insert(cid.to_ascii_lowercase(), ko_id.to_string());
    }
}

fn collect_entry_relationships(
    entry: &LibraryEntry,
    ko_id: &str,
    target_lookup: &BTreeMap<String, String>,
) -> Vec<Value> {
    let mut relationships = Vec::new();
    if let Some(links) = entry
        .extensions
        .get("obsidian")
        .and_then(|o| o.get("links"))
        .and_then(Value::as_array)
    {
        for target_str in links.iter().filter_map(Value::as_str) {
            if let Some(target_ko) = target_lookup.get(&target_str.to_ascii_lowercase())
                && target_ko != ko_id
            {
                relationships.push(json!({
                    "rel": "urn:genesis:rel:references",
                    "target": target_ko,
                    "confidence": 1.0,
                    "provenance": "ga-library:obsidian-wikilink"
                }));
            }
        }
    }
    if let Some(links) = entry
        .extensions
        .get("okf")
        .and_then(|o| o.get("outbound_links"))
        .and_then(Value::as_array)
    {
        for target_str in links.iter().filter_map(Value::as_str) {
            let clean = target_str
                .trim_start_matches("./")
                .trim_end_matches(".md")
                .to_ascii_lowercase();
            if let Some(target_ko) = target_lookup.get(&clean)
                && target_ko != ko_id
            {
                relationships.push(json!({
                    "rel": "urn:genesis:rel:references",
                    "target": target_ko,
                    "confidence": 1.0,
                    "provenance": "ga-library:okf-link"
                }));
            }
        }
    }
    relationships
}

fn build_entry_ko_json(
    entry: &LibraryEntry,
    ko_id: &str,
    env: &KoV6Envelope,
    relationships: Vec<Value>,
) -> Value {
    let card = build_lc_catalog_card(entry);
    let object_class = if entry.source_format == MediaFormat::Okf {
        "okf"
    } else {
        "knowledge"
    };
    json!({
        "ko_id": ko_id,
        "object_class": object_class,
        "lifecycle_state": "active",
        "content": {
            "label": entry.title,
            "kind": entry.source_format.label(),
            "source_file": entry.source_path.display().to_string(),
            "source_location": Value::Null,
            "community": 0,
            "title": entry.title,
            "authors": entry.authors,
            "format": entry.source_format.label(),
            "call_number": card.call_number.format_single_line(),
            "lc_class": card.lc_class_heading,
            "publishing": entry.publishing,
            "provenance": entry.provenance,
            "ko_v6": env,
        },
        "relationships": relationships,
        "metadata": {
            "extractor": "ga-library",
            "version": crate::VERSION,
            "item_id": entry.book_id.as_str(),
            "source_format": entry.source_format.label(),
            "source_origin": entry.source_origin,
            "isbn_13": entry.publishing.ids.isbn_13,
            "asin": entry.publishing.ids.asin,
            "doi": entry.publishing.ids.doi,
            "call_number": card.call_number.format_single_line(),
        }
    })
}

fn build_annotation_ko_json(ann: &AnnotationRecord, ann_ko_id: &str, target_ko: &str) -> Value {
    let label = ann
        .note
        .as_deref()
        .or(ann.quote.as_deref())
        .unwrap_or(ann.annotation_id.as_str());
    json!({
        "ko_id": ann_ko_id,
        "object_class": "knowledge",
        "lifecycle_state": "active",
        "content": {
            "label": label,
            "kind": ann.kind.wire_name(),
            "annotation_id": ann.annotation_id,
            "item_id": ann.item_id.as_str(),
            "page_uri": ann.page_uri,
            "page_number": ann.page_number,
            "cfi": ann.cfi,
            "quote": ann.quote,
            "note": ann.note,
            "tags": ann.tags,
            "source_cas_blake3": ann.source_cas_blake3,
        },
        "relationships": [{
            "rel": "urn:genesis:rel:annotates",
            "target": target_ko,
            "confidence": 1.0,
            "provenance": "ga-library:annotation"
        }],
        "metadata": {
            "extractor": "ga-library",
            "version": crate::VERSION,
            "annotation_id": ann.annotation_id,
            "item_id": ann.item_id.as_str(),
            "kind": ann.kind.wire_name(),
        }
    })
}
