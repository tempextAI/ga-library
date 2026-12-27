//! Knowledge Graph index for `ga-library`: typed entities, directed provenance and
//! cross-reference edges, multi-hop BFS neighborhoods, backlinks, shortest path,
//! graph-proximity retrieval expansion, and RDF N-Triples export.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::LibraryError;
use crate::lc_catalog::resolve_entry_call_number;
use crate::store::LibraryEntry;

use super::page_index::PageIndex;

/// Relation URI for Obsidian `[[wikilinks]]`, OKF outbound links, and Canvas edges.
pub const REL_REFERENCES: &str = "urn:genesis:rel:references";
/// Relation URI linking pages to documents or items to collections/series.
pub const REL_PART_OF: &str = "urn:genesis:rel:partOf";
/// Relation URI linking documents to authors/contributors.
pub const REL_AUTHORED_BY: &str = "urn:genesis:rel:authoredBy";
/// Relation URI linking documents to subjects and tags.
pub const REL_HAS_SUBJECT: &str = "urn:genesis:rel:hasSubject";
/// Relation URI linking documents to Library of Congress main classes.
pub const REL_CLASSIFIED_AS: &str = "urn:genesis:rel:classifiedAs";
/// Relation URI linking documents to derivation lineage (`wasDerivedFrom`).
pub const REL_DERIVED_FROM: &str = "urn:genesis:rel:wasDerivedFrom";

/// Typed node category inside [`KnowledgeGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    /// Cataloged document (`blake3:...`).
    Document,
    /// Indexed document page (`page://<slug>/p<N>`).
    Page,
    /// Author or contributor (`author:<slug>`).
    Author,
    /// Subject heading or tag (`subject:<slug>`).
    Subject,
    /// Multi-volume series (`series:<slug>`).
    Series,
    /// User collection or shelf (`collection:<slug>`).
    Collection,
    /// Library of Congress main class (`lc:<letter>`).
    LcClass,
    /// External provenance URI or lineage target.
    Lineage,
}

/// One node in the library knowledge graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNode {
    /// Stable node identifier (`blake3:...`, `page://...`, `author:...`, `lc:...`).
    pub id: String,
    /// Node category.
    pub kind: GraphNodeKind,
    /// Human display label.
    pub label: String,
}

/// One directed typed relationship edge between two graph nodes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphEdge {
    /// Source node ID.
    pub from: String,
    /// Canonical relation URI (`urn:genesis:rel:*`).
    pub rel: String,
    /// Target node ID.
    pub to: String,
    /// Origin provenance (`"obsidian-wikilink"`, `"okf-link"`, `"metadata"`, `"page-index"`, ...).
    pub provenance: String,
}

/// One node returned by k-hop neighborhood exploration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNeighbor {
    /// Discovered node.
    pub node: GraphNode,
    /// Shortest hop distance from seed (`1..=depth`).
    pub distance: usize,
    /// Relation URI traversed on the incoming hop.
    pub via_rel: String,
    /// Direction relative to the traversal (`"outbound"` or `"inbound"`).
    pub direction: String,
}

/// Scored document hit produced by graph proximity expansion from seed documents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphProximityHit {
    /// Neighboring document `ItemId` wire string (`blake3:...`).
    pub item_id: String,
    /// Decaying proximity score combining hop distance and shared path multiplicity.
    pub score: f64,
    /// Shortest hop count from any seed document.
    pub min_hops: usize,
    /// Connecting relation URIs witnessed.
    pub relations: Vec<String>,
}

/// Persistent directed typed knowledge graph (`retrieval/graph.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeGraph {
    /// All nodes keyed by `id`.
    #[serde(default)]
    pub nodes: BTreeMap<String, GraphNode>,
    /// Deduplicated directed edges.
    #[serde(default)]
    pub edges: Vec<GraphEdge>,
}

impl KnowledgeGraph {
    /// Build a complete knowledge graph automatically from catalog entries and indexed pages.
    #[must_use]
    pub fn build_from_catalog(entries: &[LibraryEntry], page_index: &PageIndex) -> Self {
        let mut graph = Self::default();
        let mut lookup: BTreeMap<String, String> = BTreeMap::new();
        let mut edge_set: BTreeSet<GraphEdge> = BTreeSet::new();

        for entry in entries {
            let doc_id = entry.book_id.as_str().to_string();
            graph.add_node(doc_id.clone(), GraphNodeKind::Document, entry.title.clone());
            register_doc_aliases(&mut lookup, entry, &doc_id);

            // Authors
            for author in &entry.authors {
                let clean = author.trim();
                if !clean.is_empty() {
                    let aid = format!("author:{}", slugify(clean));
                    graph.add_node(aid.clone(), GraphNodeKind::Author, clean.to_string());
                    edge_set.insert(GraphEdge {
                        from: doc_id.clone(),
                        rel: REL_AUTHORED_BY.to_string(),
                        to: aid,
                        provenance: "metadata".to_string(),
                    });
                }
            }
            // Tags & controlled subjects
            for tag in &entry.tags {
                insert_subject_edge(&mut graph, &mut edge_set, &doc_id, tag, "tag");
            }
            for subj in &entry.publishing.subjects {
                insert_subject_edge(&mut graph, &mut edge_set, &doc_id, &subj.heading, "subject");
            }
            // Series & Collections
            if let Some(series) = &entry.publishing.series {
                let sid = format!("series:{}", slugify(&series.name));
                graph.add_node(sid.clone(), GraphNodeKind::Series, series.name.clone());
                edge_set.insert(GraphEdge {
                    from: doc_id.clone(),
                    rel: REL_PART_OF.to_string(),
                    to: sid,
                    provenance: "series".to_string(),
                });
            }
            for col in &entry.collections {
                let clean = col.trim();
                if !clean.is_empty() {
                    let cid = format!("collection:{}", slugify(clean));
                    graph.add_node(cid.clone(), GraphNodeKind::Collection, clean.to_string());
                    edge_set.insert(GraphEdge {
                        from: doc_id.clone(),
                        rel: REL_PART_OF.to_string(),
                        to: cid,
                        provenance: "collection".to_string(),
                    });
                }
            }
            // Library of Congress main class
            let call = resolve_entry_call_number(entry);
            let main_letter = call.class_letters.chars().next().unwrap_or('A');
            let lcid = format!("lc:{main_letter}");
            graph.add_node(
                lcid.clone(),
                GraphNodeKind::LcClass,
                format!("LC Class {main_letter}"),
            );
            edge_set.insert(GraphEdge {
                from: doc_id.clone(),
                rel: REL_CLASSIFIED_AS.to_string(),
                to: lcid,
                provenance: "lc-catalog".to_string(),
            });
            // Provenance derivation lineage
            for parent_ref in &entry.provenance.lineage {
                let clean = parent_ref.trim();
                if !clean.is_empty() {
                    let lid = format!("lineage:{}", slugify(clean));
                    graph.add_node(lid.clone(), GraphNodeKind::Lineage, clean.to_string());
                    edge_set.insert(GraphEdge {
                        from: doc_id.clone(),
                        rel: REL_DERIVED_FROM.to_string(),
                        to: lid,
                        provenance: "provenance".to_string(),
                    });
                }
            }
            // Page -> Document partOf links
            if let Some(uris) = page_index.item_pages.get(&doc_id) {
                for uri in uris {
                    if let Some(page) = page_index.pages.get(uri) {
                        let label = page
                            .heading
                            .clone()
                            .unwrap_or_else(|| format!("Page {}", page.page_number));
                        graph.add_node(uri.clone(), GraphNodeKind::Page, label);
                        edge_set.insert(GraphEdge {
                            from: uri.clone(),
                            rel: REL_PART_OF.to_string(),
                            to: doc_id.clone(),
                            provenance: "page-index".to_string(),
                        });
                    }
                }
            }
        }

        // Second pass: resolve cross-document links (Obsidian wikilinks, OKF links, Canvas edges).
        for entry in entries {
            let doc_id = entry.book_id.as_str();
            collect_extension_links(entry, doc_id, &lookup, &mut edge_set);
        }

        graph.edges = edge_set.into_iter().collect();
        graph
    }

    /// Explore up to `depth` hops (`1..=4`) around `node_id` (supporting exact ID or prefix match).
    pub fn neighbors(
        &self,
        node_id: &str,
        depth: usize,
        rel_filter: Option<&str>,
    ) -> Result<Vec<GraphNeighbor>, LibraryError> {
        let root_id = self.resolve_node_id(node_id)?;
        let max_depth = depth.clamp(1, 4);
        let mut visited: BTreeSet<String> = BTreeSet::new();
        visited.insert(root_id.clone());
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        queue.push_back((root_id, 0));
        let mut out = Vec::new();

        while let Some((cur, dist)) = queue.pop_front() {
            if dist >= max_depth {
                continue;
            }
            for edge in &self.edges {
                if let Some(rf) = rel_filter
                    && !edge.rel.contains(rf)
                {
                    continue;
                }
                let (next_id, dir) = if edge.from == cur {
                    (&edge.to, "outbound")
                } else if edge.to == cur {
                    (&edge.from, "inbound")
                } else {
                    continue;
                };
                if visited.insert(next_id.clone())
                    && let Some(node) = self.nodes.get(next_id)
                {
                    out.push(GraphNeighbor {
                        node: node.clone(),
                        distance: dist + 1,
                        via_rel: edge.rel.clone(),
                        direction: dir.to_string(),
                    });
                    queue.push_back((next_id.clone(), dist + 1));
                }
            }
        }
        out.sort_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then_with(|| a.node.id.cmp(&b.node.id))
        });
        Ok(out)
    }

    /// Return all incoming directed edges pointing to `node_id`.
    pub fn backlinks(&self, node_id: &str) -> Result<Vec<GraphEdge>, LibraryError> {
        let target = self.resolve_node_id(node_id)?;
        Ok(self
            .edges
            .iter()
            .filter(|e| e.to == target)
            .cloned()
            .collect())
    }

    /// Find the shortest undirected hop path between `from` and `to` (up to `max_depth`, max 6).
    pub fn shortest_path(
        &self,
        from: &str,
        to: &str,
        max_depth: usize,
    ) -> Result<Option<Vec<String>>, LibraryError> {
        let start = self.resolve_node_id(from)?;
        let goal = self.resolve_node_id(to)?;
        if start == goal {
            return Ok(Some(vec![start]));
        }
        let cap = max_depth.clamp(1, 6);
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut parent: BTreeMap<String, String> = BTreeMap::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        visited.insert(start.clone());
        queue.push_back((start.clone(), 0));

        while let Some((cur, d)) = queue.pop_front() {
            if d >= cap {
                continue;
            }
            for edge in &self.edges {
                let next = if edge.from == cur {
                    &edge.to
                } else if edge.to == cur {
                    &edge.from
                } else {
                    continue;
                };
                if visited.insert(next.clone()) {
                    parent.insert(next.clone(), cur.clone());
                    if next == &goal {
                        let mut path = vec![goal.clone()];
                        let mut walker = goal;
                        while let Some(prev) = parent.get(&walker) {
                            path.push(prev.clone());
                            walker = prev.clone();
                        }
                        path.reverse();
                        return Ok(Some(path));
                    }
                    queue.push_back((next.clone(), d + 1));
                }
            }
        }
        Ok(None)
    }

    /// Score related documents within 2 hops of `seed_item_ids` for graph-assisted hybrid retrieval.
    #[must_use]
    pub fn proximity_hits(
        &self,
        seed_item_ids: &[String],
        limit: usize,
        allowed_items: Option<&BTreeSet<String>>,
    ) -> Vec<GraphProximityHit> {
        if seed_item_ids.is_empty() || limit == 0 {
            return Vec::new();
        }
        let seed_set: BTreeSet<&str> = seed_item_ids.iter().map(String::as_str).collect();
        let mut acc: BTreeMap<String, (f64, usize, BTreeSet<String>)> = BTreeMap::new();

        for (seed_rank, seed) in seed_item_ids.iter().enumerate() {
            let seed_weight = 1.0 / (1.0 + seed_rank as f64 * 0.25);
            let Ok(neighs) = self.neighbors(seed, 2, None) else {
                continue;
            };
            for n in neighs {
                if n.node.kind != GraphNodeKind::Document {
                    continue;
                }
                if seed_set.contains(n.node.id.as_str()) {
                    continue;
                }
                if let Some(allowed) = allowed_items
                    && !allowed.contains(&n.node.id)
                {
                    continue;
                }
                let rel_bonus = if n.via_rel == REL_REFERENCES {
                    1.5
                } else if n.via_rel == REL_AUTHORED_BY || n.via_rel == REL_PART_OF {
                    1.0
                } else {
                    0.6
                };
                let delta = (seed_weight * rel_bonus) / (n.distance as f64);
                let slot = acc
                    .entry(n.node.id)
                    .or_insert_with(|| (0.0, n.distance, BTreeSet::new()));
                slot.0 += delta;
                slot.1 = slot.1.min(n.distance);
                slot.2.insert(n.via_rel);
            }
        }

        let mut hits: Vec<GraphProximityHit> = acc
            .into_iter()
            .map(|(item_id, (score, min_hops, rels))| GraphProximityHit {
                item_id,
                score,
                min_hops,
                relations: rels.into_iter().collect(),
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.item_id.cmp(&b.item_id))
        });
        hits.truncate(limit);
        hits
    }

    /// Export all graph edges as standard RDF N-Triples compatible with SPARQL engines.
    #[must_use]
    pub fn export_ntriples(&self) -> String {
        let mut lines = Vec::with_capacity(self.edges.len());
        for e in &self.edges {
            lines.push(format!(
                "<{}> <{}> <{}> .",
                to_urn(&e.from),
                e.rel,
                to_urn(&e.to)
            ));
        }
        let mut out = lines.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    fn add_node(&mut self, id: String, kind: GraphNodeKind, label: String) {
        self.nodes
            .entry(id.clone())
            .or_insert(GraphNode { id, kind, label });
    }

    fn resolve_node_id(&self, query: &str) -> Result<String, LibraryError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "KnowledgeGraph::resolve_node_id".to_string(),
                reason: "node_id must not be empty".to_string(),
            });
        }
        if self.nodes.contains_key(trimmed) {
            return Ok(trimmed.to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        let found = self
            .nodes
            .iter()
            .find(|(k, n)| k.starts_with(trimmed) || n.label.eq_ignore_ascii_case(&lower));
        found
            .map(|(k, _)| k.clone())
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "KnowledgeGraph::resolve_node_id".to_string(),
                reason: format!("graph node '{trimmed}' not found"),
            })
    }
}

fn register_doc_aliases(lookup: &mut BTreeMap<String, String>, entry: &LibraryEntry, doc_id: &str) {
    lookup.insert(entry.title.to_ascii_lowercase(), doc_id.to_string());
    if let Some(stem) = entry.source_path.file_stem().and_then(|s| s.to_str()) {
        lookup.insert(stem.to_ascii_lowercase(), doc_id.to_string());
    }
    if let Some(obs) = entry.extensions.get("obsidian") {
        if let Some(rel) = obs.get("relative_path").and_then(Value::as_str) {
            let lower = rel.to_ascii_lowercase();
            lookup.insert(lower.clone(), doc_id.to_string());
            if let Some(stripped) = lower.strip_suffix(".md") {
                lookup.insert(stripped.to_string(), doc_id.to_string());
            }
        }
        if let Some(aliases) = obs.get("aliases").and_then(Value::as_array) {
            for a in aliases.iter().filter_map(Value::as_str) {
                lookup.insert(a.to_ascii_lowercase(), doc_id.to_string());
            }
        }
    }
    if let Some(okf) = entry.extensions.get("okf")
        && let Some(cid) = okf.get("concept_id").and_then(Value::as_str)
    {
        lookup.insert(cid.to_ascii_lowercase(), doc_id.to_string());
    }
}

fn collect_extension_links(
    entry: &LibraryEntry,
    doc_id: &str,
    lookup: &BTreeMap<String, String>,
    edge_set: &mut BTreeSet<GraphEdge>,
) {
    if let Some(links) = entry
        .extensions
        .get("obsidian")
        .and_then(|o| o.get("links"))
        .and_then(Value::as_array)
    {
        for raw in links.iter().filter_map(Value::as_str) {
            if let Some(target) = lookup.get(&raw.to_ascii_lowercase())
                && target != doc_id
            {
                edge_set.insert(GraphEdge {
                    from: doc_id.to_string(),
                    rel: REL_REFERENCES.to_string(),
                    to: target.clone(),
                    provenance: "obsidian-wikilink".to_string(),
                });
            }
        }
    }
    if let Some(links) = entry
        .extensions
        .get("okf")
        .and_then(|o| o.get("outbound_links"))
        .and_then(Value::as_array)
    {
        for raw in links.iter().filter_map(Value::as_str) {
            let clean = raw
                .trim_start_matches("./")
                .trim_end_matches(".md")
                .to_ascii_lowercase();
            if let Some(target) = lookup.get(&clean)
                && target != doc_id
            {
                edge_set.insert(GraphEdge {
                    from: doc_id.to_string(),
                    rel: REL_REFERENCES.to_string(),
                    to: target.clone(),
                    provenance: "okf-link".to_string(),
                });
            }
        }
    }
}

fn insert_subject_edge(
    graph: &mut KnowledgeGraph,
    edge_set: &mut BTreeSet<GraphEdge>,
    doc_id: &str,
    raw: &str,
    provenance: &str,
) {
    let clean = raw.trim();
    if clean.is_empty() {
        return;
    }
    let sid = format!("subject:{}", slugify(clean));
    graph.add_node(sid.clone(), GraphNodeKind::Subject, clean.to_string());
    edge_set.insert(GraphEdge {
        from: doc_id.to_string(),
        rel: REL_HAS_SUBJECT.to_string(),
        to: sid,
        provenance: provenance.to_string(),
    });
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

fn to_urn(node_id: &str) -> std::borrow::Cow<'_, str> {
    if node_id.contains("://") || node_id.starts_with("urn:") {
        std::borrow::Cow::Borrowed(node_id)
    } else {
        std::borrow::Cow::Owned(format!("urn:ga-library:{node_id}"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{LibraryStore, sync_obsidian_vault_into_store};

    #[test]
    fn knowledge_graph_traverses_wikilinks_backlinks_shortest_path_and_proximity()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = dir.path().join("vault");
        fs::create_dir_all(vault.join(".obsidian"))?;
        fs::write(vault.join(".obsidian/app.json"), "{}")?;
        fs::write(
            vault.join("Alpha.md"),
            "---\ntitle: Alpha Concept\nauthor: Ada Lovelace\ntags: [graphs]\n---\nLinks to [[Beta]].\n",
        )?;
        fs::write(
            vault.join("Beta.md"),
            "---\ntitle: Beta Concept\nauthor: Grace Hopper\n---\nLinks to [[Gamma]].\n",
        )?;
        fs::write(
            vault.join("Gamma.md"),
            "---\ntitle: Gamma Concept\nauthor: Grace Hopper\n---\nLeaf note.\n",
        )?;

        let store = LibraryStore::open(dir.path().join("lib"))?;
        sync_obsidian_vault_into_store(&store, &vault, false)?;
        let entries = store.list_entries()?;
        let mut pages = PageIndex::default();
        for e in &entries {
            let bytes =
                crate::io_util::read_bytes_bounded(&e.source_path, 1_048_576, "graph_test")?;
            pages.index_entry(e, &bytes)?;
        }

        let graph = KnowledgeGraph::build_from_catalog(&entries, &pages);
        let alpha = entries
            .iter()
            .find(|e| e.title == "Alpha Concept")
            .ok_or("missing Alpha")?;
        let beta = entries
            .iter()
            .find(|e| e.title == "Beta Concept")
            .ok_or("missing Beta")?;
        let gamma = entries
            .iter()
            .find(|e| e.title == "Gamma Concept")
            .ok_or("missing Gamma")?;

        let neighs = graph.neighbors(alpha.book_id.as_str(), 2, Some("references"))?;
        assert!(neighs.iter().any(|n| n.node.id == beta.book_id.as_str()));
        assert!(neighs.iter().any(|n| n.node.id == gamma.book_id.as_str()));

        let back = graph.backlinks(beta.book_id.as_str())?;
        assert!(back.iter().any(|e| e.from == alpha.book_id.as_str()));

        let path = graph.shortest_path(alpha.book_id.as_str(), gamma.book_id.as_str(), 4)?;
        assert_eq!(path.as_ref().map(Vec::len), Some(3));

        let prox = graph.proximity_hits(&[alpha.book_id.as_str().to_string()], 5, None);
        assert!(prox.iter().any(|h| h.item_id == beta.book_id.as_str()));

        let ntriples = graph.export_ntriples();
        assert!(ntriples.contains(REL_REFERENCES));

        // Negative witnesses.
        assert!(matches!(
            graph.resolve_node_id(""),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            graph.resolve_node_id("no-such-node"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            graph.neighbors("", 2, None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            graph.neighbors("no-such-node", 2, None),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            graph.backlinks("no-such-node"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            graph.shortest_path("no-such-node", beta.book_id.as_str(), 3),
            Err(LibraryError::InvalidInput { .. })
        ));
        Ok(())
    }
}
