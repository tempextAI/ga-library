//! JSON Schema descriptors for all 40 canonical `ga-library` agent tools.

use serde_json::{Value, json};

use super::LibraryToolDescriptor;

pub(super) fn list_library_tools() -> Vec<LibraryToolDescriptor> {
    let mut tools = Vec::with_capacity(40);
    tools.extend(catalog_and_retrieval_descriptors());
    tools.extend(bag_annotation_and_adapter_descriptors());
    tools.extend(settings_and_ui_descriptors());
    tools
}

fn tool_desc(name: &str, description: &str, input_schema: Value) -> LibraryToolDescriptor {
    LibraryToolDescriptor {
        name: name.to_string(),
        description: description.to_string(),
        input_schema,
    }
}

fn catalog_and_retrieval_descriptors() -> Vec<LibraryToolDescriptor> {
    vec![
        tool_desc(
            "catalog.list",
            "Filter, search, and paginate cataloged library entries with full bibliographic metadata.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "category": { "type": "string" },
                    "status": { "type": "string" },
                    "lc": { "type": "string" },
                    "tag": { "type": "string" },
                    "collection": { "type": "string" },
                    "sort": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }),
        ),
        tool_desc(
            "catalog.card",
            "Render Library of Congress 3x5 Card Catalog notation and structured metadata for one item.",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": { "item_id": { "type": "string" } }
            }),
        ),
        tool_desc(
            "catalog.cover",
            "Extract or read the cached embedded EPUB/CBZ cover image for one item and return its local path, media type, and size.",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": { "item_id": { "type": "string" } }
            }),
        ),
        tool_desc(
            "catalog.summary",
            "Return library inventory totals, storage paths, and Library of Congress section counts.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_desc(
            "catalog.add",
            "Register one local document file (EPUB, PDF, Markdown, HTML, CBZ, TXT) with cryptographic provenance and extracted page/word metrics.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "title": { "type": "string" },
                    "author": { "type": "string" },
                    "lc_section": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "collections": { "type": "array", "items": { "type": "string" } }
                }
            }),
        ),
        tool_desc(
            "catalog.add_folder",
            "Auto-detect and register a local folder, OKF v0.2 bundle, or Obsidian vault, indexing its documents immediately by default.",
            json!({
                "type": "object",
                "required": ["dir"],
                "properties": {
                    "dir": { "type": "string" },
                    "sync_now": { "type": "boolean", "default": true }
                }
            }),
        ),
        tool_desc(
            "catalog.sync",
            "Sync saved folders, OKF bundles, and Obsidian vaults, refresh missing PDF/EPUB metrics, and update retrieval indices incrementally.",
            json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "catalog.update",
            "Update title, authors, Library of Congress section/call number, favorite flag, tags, or collections on a cataloged item.",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": {
                    "item_id": { "type": "string" },
                    "title": { "type": "string" },
                    "authors": { "type": "array", "items": { "type": "string" } },
                    "lc_section": { "type": "string" },
                    "call_number": { "type": "string" },
                    "favorite": { "type": "boolean" },
                    "add_tags": { "type": "array", "items": { "type": "string" } },
                    "remove_tags": { "type": "array", "items": { "type": "string" } },
                    "add_collections": { "type": "array", "items": { "type": "string" } },
                    "remove_collections": { "type": "array", "items": { "type": "string" } }
                }
            }),
        ),
        tool_desc(
            "catalog.remove",
            "Remove one item from the catalog, progress state, Reading Bags, annotations, and active retrieval indices without deleting the source file on disk.",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": {
                    "item_id": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "retrieval.search",
            "Run zero-config multi-modal retrieval (hybrid RRF, BM25, vector, graph, CAS, or page://) with optional Reading Bag scoping and character budget.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "mode": { "type": "string", "enum": ["auto", "bm25", "vector", "graph", "hybrid", "cas", "page_index"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "budget_chars": { "type": "integer", "minimum": 100 },
                    "lc_section": { "type": "string" },
                    "tag": { "type": "string" },
                    "collection": { "type": "string" },
                    "reading_bag": { "type": "string" },
                    "item_ids": { "type": "array", "items": { "type": "string" } },
                    "embedding_model": { "type": "string" },
                    "query_vector": { "type": "array", "items": { "type": "number" } }
                }
            }),
        ),
        tool_desc(
            "retrieval.stats",
            "Inspect live retrieval index statistics across CAS, page:// passages, BM25, Knowledge Graph, and custom vectors.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_desc(
            "pages.list",
            "List lightweight page://<doc>/p<N> outlines and previews for a cataloged item (list-then-open workflow).",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": { "item_id": { "type": "string" } }
            }),
        ),
        tool_desc(
            "pages.get",
            "Read the full text, heading breadcrumb, KO ID, and BLAKE3 digest for one exact page:// URI.",
            json!({
                "type": "object",
                "required": ["page_uri"],
                "properties": { "page_uri": { "type": "string" } }
            }),
        ),
        tool_desc(
            "cas.lookup",
            "Look up one cataloged artifact in O(1) by blake3:, sha256:, 64-hex digest, or unambiguous prefix.",
            json!({
                "type": "object",
                "required": ["hash"],
                "properties": { "hash": { "type": "string" } }
            }),
        ),
        tool_desc(
            "cas.verify",
            "Cryptographically verify on-disk source file bytes against recorded BLAKE3 provenance digests.",
            json!({
                "type": "object",
                "properties": { "item_id": { "type": "string" } }
            }),
        ),
        tool_desc(
            "graph.neighbors",
            "Traverse k-hop typed knowledge graph neighbors and incoming backlinks for a document, author, subject, or LC node.",
            json!({
                "type": "object",
                "required": ["node_id"],
                "properties": {
                    "node_id": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1, "maximum": 6 },
                    "rel": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "graph.path",
            "Find the shortest typed knowledge graph path connecting two nodes.",
            json!({
                "type": "object",
                "required": ["from", "to"],
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 8 }
                }
            }),
        ),
    ]
}

fn bag_annotation_and_adapter_descriptors() -> Vec<LibraryToolDescriptor> {
    vec![
        tool_desc(
            "reading_bag.get",
            "Read a persisted Reading Table Bag (default or named) with resolved bibliographic entries.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string" } }
            }),
        ),
        tool_desc(
            "reading_bag.update",
            "Add, remove, or clear catalog items in a persisted Reading Table Bag.",
            json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["add", "remove", "clear"] },
                    "name": { "type": "string" },
                    "item_id": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "reading_bag.context_pack",
            "Build a provenance-verified, budget-packed Agent Context Pack (JSON plus Markdown) from a persisted Reading Bag.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "query": { "type": "string" },
                    "budget_chars": { "type": "integer", "minimum": 200 }
                }
            }),
        ),
        tool_desc(
            "okf.export",
            "Export the full library or a named Reading Bag to a dual-conformant Google OKF v0.2 bundle.",
            json!({
                "type": "object",
                "required": ["output_dir"],
                "properties": {
                    "output_dir": { "type": "string" },
                    "reading_bag": { "type": "string" },
                    "bundle_name": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "obsidian.export",
            "Export the full library or a named Reading Bag to an Obsidian Vault with Home.md MOC.",
            json!({
                "type": "object",
                "required": ["output_dir"],
                "properties": {
                    "output_dir": { "type": "string" },
                    "reading_bag": { "type": "string" },
                    "vault_name": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.export_bundle",
            "Export the full library or a named Reading Bag to a Genesis OSM Edge KO v6.0 bundle.",
            json!({
                "type": "object",
                "required": ["output_dir"],
                "properties": {
                    "output_dir": { "type": "string" },
                    "reading_bag": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 }
                }
            }),
        ),
        tool_desc(
            "osm.index_pages",
            "Index catalog documents (Markdown, HTML, EPUB, PDF) into a single-binary genesis-osm 4.4.0+ Knowledge Page store.",
            json!({
                "type": "object",
                "properties": {
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "item_id": { "type": "string" },
                    "page_size": { "type": "integer", "minimum": 64 },
                    "overlap": { "type": "integer", "minimum": 0 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.list_pages",
            "List Knowledge Pages stored in a single-binary genesis-osm 4.4.0+ partition.",
            json!({
                "type": "object",
                "properties": {
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.get_page",
            "Fetch one Knowledge Page by exact page://<doc>/p<N> URI from a single-binary genesis-osm 4.4.0+ store.",
            json!({
                "type": "object",
                "required": ["page_uri"],
                "properties": {
                    "page_uri": { "type": "string" },
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.okf_import",
            "Import an OKF v0.2 directory (or export and import the active catalog) into a single-binary genesis-osm 4.4.0+ store.",
            json!({
                "type": "object",
                "properties": {
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "okf_dir": { "type": "string" },
                    "bundle_name": { "type": "string" },
                    "profile": { "type": "string" },
                    "index_text": { "type": "boolean", "default": true },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.sync",
            "Export the active catalog as a KO v6.0 bundle and durably ingest KOs and graph edges via single-binary genesis-osm bundle-load.",
            json!({
                "type": "object",
                "properties": {
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.search",
            "Run Tantivy BM25 full-text search against a single-binary genesis-osm 4.4.0+ partition.",
            json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.sparql",
            "Execute a SPARQL SELECT query against persisted graph facts in a single-binary genesis-osm 4.4.0+ store.",
            json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "store_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "osm.doctor",
            "Run single-binary genesis-osm doctor --context downstream --json diagnostics against the Edge store and optional project path.",
            json!({
                "type": "object",
                "properties": {
                    "store_path": { "type": "string" },
                    "project_path": { "type": "string" },
                    "partition": { "type": "integer", "minimum": 65536 },
                    "binary_path": { "type": "string" }
                }
            }),
        ),
        tool_desc(
            "annotations.list",
            "List provenance-linked reader highlights, notes, quotes, and bookmarks.",
            json!({
                "type": "object",
                "properties": {
                    "item_id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["highlight", "note", "bookmark", "quote"] },
                    "tag": { "type": "string" },
                    "query": { "type": "string" },
                    "reading_bag": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }),
        ),
        tool_desc(
            "annotations.add",
            "Create and persist a provenance-linked highlight, marginalia note, quote, or bookmark.",
            json!({
                "type": "object",
                "required": ["item_id"],
                "properties": {
                    "item_id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["highlight", "note", "bookmark", "quote"] },
                    "color": { "type": "string", "enum": ["amber", "brass", "sage", "terracotta", "slate"] },
                    "page_uri": { "type": "string" },
                    "page_number": { "type": "integer", "minimum": 1 },
                    "cfi": { "type": "string" },
                    "char_start": { "type": "integer", "minimum": 0 },
                    "char_end": { "type": "integer", "minimum": 0 },
                    "quote": { "type": "string" },
                    "note": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }
            }),
        ),
        tool_desc(
            "annotations.delete",
            "Delete one persisted annotation by its exact annotation_id.",
            json!({
                "type": "object",
                "required": ["annotation_id"],
                "properties": { "annotation_id": { "type": "string" } }
            }),
        ),
    ]
}

fn settings_and_ui_descriptors() -> Vec<LibraryToolDescriptor> {
    vec![
        tool_desc(
            "settings.get",
            "Read unified genesis-settings TOML state or one dotted key.",
            json!({
                "type": "object",
                "properties": { "key": { "type": "string" } }
            }),
        ),
        tool_desc(
            "settings.set",
            "Validate and persist one dotted setting key in settings.toml.",
            json!({
                "type": "object",
                "required": ["key", "value"],
                "properties": {
                    "key": { "type": "string" },
                    "value": {}
                }
            }),
        ),
        tool_desc(
            "themes.list",
            "List all Evening Bookshop, Pine-Slate, Genesis, Flexoki, and GenTerm themes.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_desc(
            "keybindings.list",
            "List effective keyboard shortcuts and Ctrl+K / Cmd+K Command Palette sections.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_desc(
            "openers.get",
            "Read per-primary-document-type external app opener mappings (default ga-reader).",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_desc(
            "openers.set",
            "Update the configured external opener app for one primary document type.",
            json!({
                "type": "object",
                "required": ["doc_type", "app"],
                "properties": {
                    "doc_type": { "type": "string" },
                    "app": { "type": "string" }
                }
            }),
        ),
    ]
}
