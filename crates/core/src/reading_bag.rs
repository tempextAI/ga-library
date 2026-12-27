//! Persistent named **Reading Table Bags** (`reading_bags.json`) and filtered
//! knowledge-backend exports (Google OKF v0.2, Obsidian Vault MOC, Genesis OSM Edge
//! KO v6.0 bundle, and budgeted citation-grade [`AgentContextPack`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::annotations::{AnnotationRecord, render_annotations_markdown_section};
use crate::error::LibraryError;
use crate::lc_catalog::resolve_entry_call_number;
use crate::metadata::BibliographicIds;
use crate::obsidian::{ObsidianExportReport, export_entries_with_annotations_to_obsidian_vault};
use crate::okf::{OkfExportReport, export_entries_with_annotations_to_okf_bundle};
use crate::osm_edge::{
    OSM_EDGE_DEFAULT_PARTITION, OsmBundleExportReport,
    export_entries_with_annotations_to_osm_bundle,
};
use crate::retrieval::{RetrievalEngine, RetrieveRequest};
use crate::store::{LibraryEntry, LibraryStore, now_epoch_secs};

/// Schema version for `<home>/reading_bags.json`.
pub const READING_BAG_SCHEMA_VERSION: u32 = 1;
/// Canonical default Reading Table Bag name.
pub const DEFAULT_READING_BAG_NAME: &str = "default";
/// Default character budget when generating an [`AgentContextPack`].
pub const DEFAULT_CONTEXT_PACK_BUDGET_CHARS: usize = 16_000;

/// One persisted named Reading Table Bag holding ordered catalog item IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingBag {
    /// Bag name (`"default"` or custom slug).
    pub name: String,
    /// Ordered deduplicated catalog `book_id` strings held on the reading table.
    #[serde(default)]
    pub item_ids: Vec<String>,
    /// Optional human/agent research note describing this bag's goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Unix epoch seconds when this bag was last mutated.
    #[serde(default)]
    pub updated_at_epoch_secs: u64,
}

impl ReadingBag {
    /// Construct an empty Reading Bag with `name`.
    #[must_use]
    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            item_ids: Vec::new(),
            note: None,
            updated_at_epoch_secs: 0,
        }
    }

    /// Return `true` when `item_id` is present in this bag.
    #[must_use]
    pub fn contains(&self, item_id: &str) -> bool {
        self.item_ids.iter().any(|id| id == item_id)
    }
}

/// On-disk multi-bag container persisted atomically at `<home>/reading_bags.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingBagStore {
    /// File schema version (`1`).
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Active bag name highlighted in desktop and agent tools.
    #[serde(default = "default_bag_name")]
    pub active_bag: String,
    /// Named bags keyed by normalized bag name.
    #[serde(default)]
    pub bags: BTreeMap<String, ReadingBag>,
}

const fn default_schema_version() -> u32 {
    READING_BAG_SCHEMA_VERSION
}

fn default_bag_name() -> String {
    DEFAULT_READING_BAG_NAME.to_string()
}

impl Default for ReadingBagStore {
    fn default() -> Self {
        let mut bags = BTreeMap::new();
        bags.insert(
            DEFAULT_READING_BAG_NAME.to_string(),
            ReadingBag::empty(DEFAULT_READING_BAG_NAME),
        );
        Self {
            schema_version: READING_BAG_SCHEMA_VERSION,
            active_bag: DEFAULT_READING_BAG_NAME.to_string(),
            bags,
        }
    }
}

/// Bibliographic provenance entry embedded inside an [`AgentContextPack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextPackSource {
    /// Canonical catalog item ID (`blake3:...`).
    pub item_id: String,
    /// Human title.
    pub title: String,
    /// Primary authors.
    pub authors: Vec<String>,
    /// Resolved Library of Congress call number.
    pub call_number: String,
    /// Bibliographic identifiers (ISBN, ASIN, DOI, LCCN, OCLC).
    pub ids: BibliographicIds,
    /// Source file path on disk.
    pub source_path: PathBuf,
    /// Lowercase 64-hex SHA-256 of source bytes.
    pub source_sha256: String,
    /// Lowercase 64-hex BLAKE3 of source bytes.
    pub source_blake3: String,
    /// 1-hop related document IDs from the knowledge graph.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_item_ids: Vec<String>,
}

/// Citation-grade passage included inside an [`AgentContextPack`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPackPassage {
    /// Owning catalog item ID.
    pub item_id: String,
    /// Owning item title.
    pub title: String,
    /// Exact `page://<doc>/p<N>` URI.
    pub page_uri: String,
    /// Deterministic `ko:chunk:*` identifier.
    pub ko_id: String,
    /// 1-based page number.
    pub page_number: usize,
    /// Optional section heading breadcrumb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// BLAKE3 digest of passage text.
    pub content_blake3: String,
    /// Relevance score (`1.0` for full-outline inclusion, or RRF/BM25 score for query-focused packs).
    pub score: f64,
    /// Passage text packed within `budget_chars`.
    pub text: String,
}

/// Deterministic, provenance-verified Agent Context Pack generated from a Reading Bag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentContextPack {
    /// Reading Bag name that sourced this pack.
    pub bag_name: String,
    /// Optional focus query used to rank passages via hybrid RRF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Character budget requested across passages.
    pub budget_chars: usize,
    /// Total passage characters actually packed.
    pub budget_chars_used: usize,
    /// True when one or more passages were omitted to honor `budget_chars`.
    pub truncated: bool,
    /// Full bibliographic and cryptographic provenance for every item in the bag.
    pub sources: Vec<ContextPackSource>,
    /// Prioritized reader highlights, marginalia notes, quotes, and bookmarks for bag items.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<AnnotationRecord>,
    /// Budget-packed `page://` passages with hashes and citations.
    pub passages: Vec<ContextPackPassage>,
}

impl AgentContextPack {
    /// Render this context pack into clean, citation-ready Markdown for agent prompts or disk export.
    #[must_use]
    pub fn render_markdown(&self) -> String {
        let mut lines = Vec::with_capacity(12 + self.sources.len() * 2 + self.passages.len() * 4);
        lines.push(format!("# ga-library Context Pack — `{}`", self.bag_name));
        lines.push(String::new());
        if let Some(q) = &self.query {
            lines.push(format!("- **Query:** `{q}`"));
        }
        lines.push(format!(
            "- **Sources:** {} | **Passages:** {} | **Budget:** {}/{} chars (truncated: {})",
            self.sources.len(),
            self.passages.len(),
            self.budget_chars_used,
            self.budget_chars,
            self.truncated
        ));
        lines.push(String::new());
        lines.push("## Bibliographic Provenance".to_string());
        lines.push(String::new());
        for src in &self.sources {
            let author = if src.authors.is_empty() {
                "Unknown Author".to_string()
            } else {
                src.authors.join(", ")
            };
            let id_part = src
                .ids
                .preferred_display()
                .map(|id| format!(" | {id}"))
                .unwrap_or_default();
            lines.push(format!(
                "- **{}** — {} (`LC {}`{id_part}) | `{}` | `blake3:{}`",
                src.title, src.call_number, author, src.item_id, src.source_blake3
            ));
        }
        lines.push(String::new());
        let ann_md = render_annotations_markdown_section(&self.annotations);
        if !ann_md.is_empty() {
            lines.push(ann_md.trim_end().to_string());
            lines.push(String::new());
        }
        lines.push("## Cited Passages".to_string());
        lines.push(String::new());
        for p in &self.passages {
            let heading = p
                .heading
                .as_deref()
                .map(|h| format!(" — {h}"))
                .unwrap_or_default();
            lines.push(format!(
                "### `{}` ({}, p.{}{heading})",
                p.page_uri, p.title, p.page_number
            ));
            lines.push(format!(
                "> `ko: {}` | `blake3: {}` | `score: {:.4}`",
                p.ko_id, p.content_blake3, p.score
            ));
            lines.push(String::new());
            lines.push(p.text.clone());
            lines.push(String::new());
        }
        lines.join("\n")
    }
}

/// Normalize and validate a Reading Bag name (`[A-Za-z0-9._-]`, non-empty, <= 64 chars).
pub fn normalize_reading_bag_name(raw: Option<&str>) -> Result<String, LibraryError> {
    let trimmed = raw.map(str::trim).unwrap_or(DEFAULT_READING_BAG_NAME);
    let candidate = if trimmed.is_empty() {
        DEFAULT_READING_BAG_NAME
    } else {
        trimmed
    };
    if candidate.len() > 64
        || !candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(LibraryError::InvalidInput {
            context: "normalize_reading_bag_name".to_string(),
            reason: format!(
                "invalid reading bag name '{candidate}' (use 1..=64 ASCII alphanumeric, '-', '_', or '.' chars)"
            ),
        });
    }
    Ok(candidate.to_ascii_lowercase())
}

impl LibraryStore {
    /// Path to persisted Reading Bags (`<home>/reading_bags.json`).
    #[must_use]
    pub fn reading_bags_path(&self) -> PathBuf {
        self.root_dir().join("reading_bags.json")
    }

    /// Load the full multi-bag store, returning a clean default when no file exists yet.
    pub fn load_reading_bags(&self) -> Result<ReadingBagStore, LibraryError> {
        let path = self.reading_bags_path();
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(ReadingBagStore::default());
            }
            Err(err) => {
                return Err(LibraryError::Storage {
                    context: path.display().to_string(),
                    reason: err.to_string(),
                });
            }
        };
        let mut parsed: ReadingBagStore =
            serde_json::from_str(&raw).map_err(|err| LibraryError::Format {
                context: path.display().to_string(),
                reason: err.to_string(),
            })?;
        parsed
            .bags
            .entry(DEFAULT_READING_BAG_NAME.to_string())
            .or_insert_with(|| ReadingBag::empty(DEFAULT_READING_BAG_NAME));
        Ok(parsed)
    }

    /// Atomically persist `bags` to `<home>/reading_bags.json`.
    pub fn save_reading_bags(&self, bags: &ReadingBagStore) -> Result<(), LibraryError> {
        let _guard = self.lock_write("LibraryStore::save_reading_bags")?;
        self.save_reading_bags_unlocked(bags)
    }

    pub(crate) fn save_reading_bags_unlocked(
        &self,
        bags: &ReadingBagStore,
    ) -> Result<(), LibraryError> {
        crate::store::write_json_atomic(&self.reading_bags_path(), bags)
    }

    /// Load one named Reading Bag (`None` -> `"default"`).
    pub fn load_reading_bag(&self, name: Option<&str>) -> Result<ReadingBag, LibraryError> {
        let key = normalize_reading_bag_name(name)?;
        let store = self.load_reading_bags()?;
        Ok(store
            .bags
            .get(&key)
            .cloned()
            .unwrap_or_else(|| ReadingBag::empty(key)))
    }

    /// Replace one named Reading Bag atomically (deduplicating item IDs while preserving order).
    pub fn save_reading_bag(&self, bag: &ReadingBag) -> Result<ReadingBag, LibraryError> {
        let key = normalize_reading_bag_name(Some(&bag.name))?;
        let _guard = self.lock_write("LibraryStore::save_reading_bag")?;
        self.save_reading_bag_unlocked(&key, bag)
    }

    fn save_reading_bag_unlocked(
        &self,
        key: &str,
        bag: &ReadingBag,
    ) -> Result<ReadingBag, LibraryError> {
        let mut store = self.load_reading_bags()?;
        let mut seen = BTreeSet::new();
        let mut deduped = Vec::new();
        for id in &bag.item_ids {
            let trimmed = id.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                deduped.push(trimmed.to_string());
            }
        }
        let saved = ReadingBag {
            name: key.to_string(),
            item_ids: deduped,
            note: bag.note.clone(),
            updated_at_epoch_secs: now_epoch_secs(),
        };
        store.bags.insert(key.to_string(), saved.clone());
        self.save_reading_bags_unlocked(&store)?;
        Ok(saved)
    }

    /// Add one catalog item ID (exact or unambiguous prefix) to a named Reading Bag.
    pub fn add_to_reading_bag(
        &self,
        name: Option<&str>,
        item_id_or_prefix: &str,
    ) -> Result<ReadingBag, LibraryError> {
        let key = normalize_reading_bag_name(name)?;
        let _guard = self.lock_write("LibraryStore::add_to_reading_bag")?;
        let resolved_id = self.resolve_catalog_item_id(item_id_or_prefix)?;
        let mut bag = self.load_reading_bag(Some(&key))?;
        if !bag.contains(&resolved_id) {
            bag.item_ids.push(resolved_id);
        }
        self.save_reading_bag_unlocked(&key, &bag)
    }

    /// Remove one item ID (exact or prefix) from a named Reading Bag.
    pub fn remove_from_reading_bag(
        &self,
        name: Option<&str>,
        item_id_or_prefix: &str,
    ) -> Result<ReadingBag, LibraryError> {
        let needle = item_id_or_prefix.trim();
        let key = normalize_reading_bag_name(name)?;
        let _guard = self.lock_write("LibraryStore::remove_from_reading_bag")?;
        let mut bag = self.load_reading_bag(Some(&key))?;
        bag.item_ids
            .retain(|id| id != needle && !id.starts_with(needle));
        self.save_reading_bag_unlocked(&key, &bag)
    }

    /// Clear all items from a named Reading Bag.
    pub fn clear_reading_bag(&self, name: Option<&str>) -> Result<ReadingBag, LibraryError> {
        let key = normalize_reading_bag_name(name)?;
        let _guard = self.lock_write("LibraryStore::clear_reading_bag")?;
        let mut bag = self.load_reading_bag(Some(&key))?;
        bag.item_ids.clear();
        self.save_reading_bag_unlocked(&key, &bag)
    }

    /// List all persisted Reading Bags in deterministic name order.
    pub fn list_reading_bags(&self) -> Result<Vec<ReadingBag>, LibraryError> {
        let store = self.load_reading_bags()?;
        Ok(store.bags.into_values().collect())
    }

    /// Resolve catalog [`LibraryEntry`] records currently referenced by a Reading Bag.
    pub fn resolve_reading_bag_entries(
        &self,
        name: Option<&str>,
    ) -> Result<(ReadingBag, Vec<LibraryEntry>), LibraryError> {
        let bag = self.load_reading_bag(name)?;
        let all = self.list_entries()?;
        let by_id: BTreeMap<&str, &LibraryEntry> =
            all.iter().map(|e| (e.book_id.as_str(), e)).collect();
        let resolved: Vec<LibraryEntry> = bag
            .item_ids
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
            .collect();
        Ok((bag, resolved))
    }

    /// Export a Reading Bag to a dual-conformant Google OKF v0.2 bundle (`okf validate` + `okflint`).
    pub fn export_reading_bag_to_okf(
        &self,
        name: Option<&str>,
        out_dir: &Path,
        bundle_name: Option<&str>,
    ) -> Result<OkfExportReport, LibraryError> {
        let (bag, entries) = self.resolve_reading_bag_entries(name)?;
        if entries.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "export_reading_bag_to_okf".to_string(),
                reason: format!("reading bag '{}' contains no cataloged items", bag.name),
            });
        }
        let label = bundle_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ga-library-bag-{}", bag.name));
        let annotations = self.annotations_for_items(&bag.item_ids)?;
        export_entries_with_annotations_to_okf_bundle(&entries, &annotations, out_dir, &label)
    }

    /// Export a Reading Bag to an Obsidian Vault with `Home.md` MOC and provenance notes.
    pub fn export_reading_bag_to_obsidian(
        &self,
        name: Option<&str>,
        out_dir: &Path,
        vault_name: Option<&str>,
    ) -> Result<ObsidianExportReport, LibraryError> {
        let (bag, entries) = self.resolve_reading_bag_entries(name)?;
        if entries.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "export_reading_bag_to_obsidian".to_string(),
                reason: format!("reading bag '{}' contains no cataloged items", bag.name),
            });
        }
        let label = vault_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ga-library Reading Bag ({})", bag.name));
        let annotations = self.annotations_for_items(&bag.item_ids)?;
        export_entries_with_annotations_to_obsidian_vault(&entries, &annotations, out_dir, &label)
    }

    /// Export a Reading Bag to a KO v6.0 `genesis-osm` bundle (`manifest.json` + `kos.jsonl`).
    pub fn export_reading_bag_to_osm_bundle(
        &self,
        name: Option<&str>,
        out_dir: &Path,
        partition_id: Option<u64>,
    ) -> Result<OsmBundleExportReport, LibraryError> {
        let (bag, entries) = self.resolve_reading_bag_entries(name)?;
        if entries.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "export_reading_bag_to_osm_bundle".to_string(),
                reason: format!("reading bag '{}' contains no cataloged items", bag.name),
            });
        }
        let annotations = self.annotations_for_items(&bag.item_ids)?;
        export_entries_with_annotations_to_osm_bundle(
            &entries,
            &annotations,
            out_dir,
            partition_id.unwrap_or(OSM_EDGE_DEFAULT_PARTITION),
        )
    }

    /// Build a provenance-verified, budget-packed [`AgentContextPack`] for a Reading Bag.
    pub fn build_reading_bag_context_pack(
        &self,
        engine: &mut RetrievalEngine,
        name: Option<&str>,
        query: Option<&str>,
        budget_chars: Option<usize>,
    ) -> Result<AgentContextPack, LibraryError> {
        engine.ensure_synced(self)?;
        let (bag, entries) = self.resolve_reading_bag_entries(name)?;
        if entries.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "build_reading_bag_context_pack".to_string(),
                reason: format!("reading bag '{}' contains no cataloged items", bag.name),
            });
        }
        let cap = budget_chars
            .unwrap_or(DEFAULT_CONTEXT_PACK_BUDGET_CHARS)
            .max(200);
        let entry_titles: BTreeMap<String, String> = entries
            .iter()
            .map(|e| (e.book_id.as_str().to_string(), e.title.clone()))
            .collect();

        let sources: Vec<ContextPackSource> = entries
            .iter()
            .map(|e| {
                let related = engine
                    .graph
                    .neighbors(e.book_id.as_str(), 1, None)
                    .map(|ns| {
                        ns.into_iter()
                            .filter(|n| {
                                n.node.kind == crate::retrieval::GraphNodeKind::Document
                                    && n.node.id != e.book_id.as_str()
                            })
                            .map(|n| n.node.id)
                            .take(5)
                            .collect()
                    })
                    .unwrap_or_default();
                ContextPackSource {
                    item_id: e.book_id.as_str().to_string(),
                    title: e.title.clone(),
                    authors: e.authors.clone(),
                    call_number: resolve_entry_call_number(e).format_single_line(),
                    ids: e.publishing.ids.clone(),
                    source_path: e.source_path.clone(),
                    source_sha256: e.provenance.source_sha256.clone(),
                    source_blake3: e.provenance.source_blake3.clone(),
                    related_item_ids: related,
                }
            })
            .collect();

        let clean_query = query.map(str::trim).filter(|s| !s.is_empty());
        let mut passages = Vec::new();
        let mut used = 0usize;
        let mut truncated = false;

        if let Some(q) = clean_query {
            let resp = engine.retrieve(
                self,
                &RetrieveRequest {
                    query: q.to_string(),
                    item_ids: Some(bag.item_ids.clone()),
                    limit: 50,
                    budget_chars: Some(cap),
                    ..RetrieveRequest::default()
                },
            )?;
            truncated = resp.truncated_by_budget;
            used = resp.budget_chars_used;
            for hit in resp.hits {
                passages.push(ContextPackPassage {
                    item_id: hit.item_id.as_str().to_string(),
                    title: hit.title,
                    page_uri: hit
                        .page_uri
                        .unwrap_or_else(|| hit.item_id.as_str().to_string()),
                    ko_id: hit.ko_id,
                    page_number: hit.page_number.unwrap_or(1),
                    heading: hit.heading,
                    content_blake3: hit.cas_blake3,
                    score: hit.score,
                    text: hit.snippet,
                });
            }
        } else {
            'outer: for entry in &entries {
                let outlines = engine.page_index.list_pages(entry.book_id.as_str());
                for outline in outlines {
                    let Ok(page) = engine.page_index.get_page(&outline.page_uri) else {
                        continue;
                    };
                    let len = page.text.chars().count();
                    let text = if passages.is_empty() && len > cap {
                        truncated = true;
                        page.text.chars().take(cap).collect::<String>()
                    } else if used + len > cap {
                        truncated = true;
                        break 'outer;
                    } else {
                        page.text.clone()
                    };
                    used += text.chars().count();
                    let title = entry_titles
                        .get(page.item_id.as_str())
                        .cloned()
                        .unwrap_or_else(|| entry.title.clone());
                    passages.push(ContextPackPassage {
                        item_id: page.item_id.as_str().to_string(),
                        title,
                        page_uri: page.page_uri.clone(),
                        ko_id: page.page_ko_id.clone(),
                        page_number: page.page_number,
                        heading: page.heading.clone(),
                        content_blake3: page.content_blake3.clone(),
                        score: 1.0,
                        text,
                    });
                }
            }
        }

        let annotations = self.annotations_for_items(&bag.item_ids)?;
        Ok(AgentContextPack {
            bag_name: bag.name,
            query: clean_query.map(str::to_owned),
            budget_chars: cap,
            budget_chars_used: used,
            truncated,
            sources,
            annotations,
            passages,
        })
    }

    fn resolve_catalog_item_id(&self, item_id_or_prefix: &str) -> Result<String, LibraryError> {
        let needle = item_id_or_prefix.trim();
        if needle.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "resolve_catalog_item_id".to_string(),
                reason: "item_id must not be empty".to_string(),
            });
        }
        let entries = self.list_entries()?;
        if let Some(exact) = entries.iter().find(|e| e.book_id.as_str() == needle) {
            return Ok(exact.book_id.as_str().to_string());
        }
        let matches: Vec<&LibraryEntry> = entries
            .iter()
            .filter(|e| {
                e.book_id.as_str().starts_with(needle)
                    || e.provenance.source_blake3.starts_with(needle)
            })
            .collect();
        match matches.as_slice() {
            [only] => Ok(only.book_id.as_str().to_string()),
            [] => Err(LibraryError::InvalidInput {
                context: "resolve_catalog_item_id".to_string(),
                reason: format!("catalog item '{needle}' not found"),
            }),
            _ => Err(LibraryError::InvalidInput {
                context: "resolve_catalog_item_id".to_string(),
                reason: format!(
                    "item prefix '{needle}' is ambiguous ({} matches)",
                    matches.len()
                ),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_bag_persists_scopes_retrieval_and_exports_all_backends()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let store = LibraryStore::open(tmp.path().join("lib"))?;
        let doc_a = tmp.path().join("systems.md");
        let doc_b = tmp.path().join("cooking.md");
        fs::write(
            &doc_a,
            "# Ownership\n\nDeterministic memory safety in Rust.\n",
        )?;
        fs::write(
            &doc_b,
            "# Sourdough\n\nHydration and fermentation schedules.\n",
        )?;
        let entry_a = store.register_file(&doc_a, Some("Systems Handbook"), Some("Ada"))?;
        let _entry_b = store.register_file(&doc_b, Some("Bread Craft"), Some("Chef"))?;

        assert!(normalize_reading_bag_name(Some("bad/name")).is_err());
        assert!(store.add_to_reading_bag(None, "nonexistent").is_err());
        assert!(
            store
                .export_reading_bag_to_okf(None, &tmp.path().join("empty-okf"), None)
                .is_err()
        );

        let bag = store.add_to_reading_bag(None, entry_a.book_id.as_str())?;
        assert_eq!(bag.item_ids, vec![entry_a.book_id.as_str().to_string()]);
        let reloaded = store.load_reading_bag(None)?;
        assert_eq!(reloaded.item_ids, bag.item_ids);
        assert!(store.reading_bags_path().ends_with("reading_bags.json"));
        let all_bags = store.list_reading_bags()?;
        assert!(!all_bags.is_empty());
        let (resolved_bag, resolved_entries) = store.resolve_reading_bag_entries(None)?;
        assert_eq!(resolved_bag.name, DEFAULT_READING_BAG_NAME);
        assert_eq!(resolved_entries.len(), 1);
        let custom_saved = store.save_reading_bag(&ReadingBag::empty("scratch"))?;
        assert_eq!(custom_saved.name, "scratch");
        let after_rm = store.remove_from_reading_bag(Some("scratch"), "none")?;
        assert!(after_rm.item_ids.is_empty());

        let mut engine = RetrievalEngine::open_synced(&store)?;
        let scoped = engine.retrieve(
            &store,
            &RetrieveRequest {
                query: "fermentation".to_string(),
                reading_bag: Some("default".to_string()),
                ..RetrieveRequest::default()
            },
        )?;
        assert!(scoped.hits.is_empty());

        let hit_in_bag = engine.retrieve(
            &store,
            &RetrieveRequest {
                query: "memory safety".to_string(),
                reading_bag: Some("default".to_string()),
                ..RetrieveRequest::default()
            },
        )?;
        assert_eq!(hit_in_bag.hits.len(), 1);
        assert_eq!(hit_in_bag.hits[0].item_id, entry_a.book_id);

        let pack = store.build_reading_bag_context_pack(
            &mut engine,
            None,
            Some("memory safety"),
            Some(2000),
        )?;
        assert_eq!(pack.sources.len(), 1);
        assert_eq!(pack.passages.len(), 1);
        assert!(pack.render_markdown().contains("Systems Handbook"));

        let okf_rep =
            store.export_reading_bag_to_okf(None, &tmp.path().join("bag-okf"), Some("bag"))?;
        assert_eq!(okf_rep.concepts_written, 1);

        let obs_rep =
            store.export_reading_bag_to_obsidian(None, &tmp.path().join("bag-obs"), None)?;
        assert_eq!(obs_rep.notes_written, 1);

        let osm_rep =
            store.export_reading_bag_to_osm_bundle(None, &tmp.path().join("bag-osm"), None)?;
        assert_eq!(osm_rep.node_count, 1);

        let cleared = store.clear_reading_bag(None)?;
        assert!(cleared.item_ids.is_empty());

        // Direct typed negative-path witnesses for every fallible ReadingBag method.
        assert!(matches!(
            store.export_reading_bag_to_okf(None, &tmp.path().join("empty-okf2"), None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.export_reading_bag_to_obsidian(None, &tmp.path().join("empty-obs"), None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.export_reading_bag_to_osm_bundle(None, &tmp.path().join("empty-osm"), None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.build_reading_bag_context_pack(&mut engine, None, None, Some(1000)),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.resolve_catalog_item_id(""),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            store.resolve_catalog_item_id("missing-id"),
            Err(LibraryError::InvalidInput { .. })
        ));

        // Corrupt reading_bags.json -> Format error; unwritable root -> Storage error.
        fs::write(store.reading_bags_path(), "{corrupt")?;
        assert!(matches!(
            store.load_reading_bags(),
            Err(LibraryError::Format { .. })
        ));
        let blocker = tmp.path().join("file-as-dir");
        fs::write(&blocker, b"x")?;
        let broken_bags_dir = tmp.path().join("bad-bag-root");
        let broken_store = LibraryStore::open(&broken_bags_dir)?;
        fs::create_dir(broken_store.reading_bags_path())?;
        assert!(matches!(
            broken_store.save_reading_bags(&ReadingBagStore::default()),
            Err(LibraryError::Storage { .. })
        ));
        assert!(matches!(
            broken_store.save_reading_bags_unlocked(&ReadingBagStore::default()),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
