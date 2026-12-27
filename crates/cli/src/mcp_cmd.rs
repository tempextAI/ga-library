//! Native newline-delimited JSON-RPC 2.0 stdio MCP server (`ga-library mcp`).
//!
//! Exposes the canonical 40-tool `ga-library` catalog (`list_library_tools` /
//! `invoke_library_tool`) plus live MCP resources (`ga-library://catalog/summary`,
//! `ga-library://reading-bag/default`, `ga-library://annotations/all`,
//! `ga-library://retrieval/stats`, and direct `page://<doc>/p<N>` URIs) with zero
//! extra runtime dependencies.

use std::io::{self, BufRead, Write};
use std::path::Path;

use ga_library_core::{LibraryStore, RetrievalEngine, invoke_library_tool, list_library_tools};
use serde_json::{Value, json};

use crate::{Outcome, fail, ok};

/// Supported MCP protocol versions (newest first).
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Run the stdio JSON-RPC 2.0 MCP server loop until stdin EOF.
pub(crate) fn run_mcp_stdio(home: &Path) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("mcp", err.to_string()),
    };
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => return fail("mcp", format!("stdin read error: {err}")),
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = process_mcp_line(&store, &line)
            && let Err(err) = writeln!(out, "{reply}").and_then(|()| out.flush())
        {
            return fail("mcp", format!("stdout write error: {err}"));
        }
    }

    ok("mcp", json!({ "status": "eof" }), "MCP stdio session ended")
}

/// Process one newline-delimited JSON-RPC 2.0 MCP request and return the serialized
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpMethod {
    Initialize,
    Ping,
    ToolsList,
    ToolsCall,
    ResourcesList,
    ResourcesRead,
}

impl McpMethod {
    fn parse(raw: &str) -> Option<Self> {
        const TABLE: [(&str, McpMethod); 6] = [
            ("initialize", McpMethod::Initialize),
            ("ping", McpMethod::Ping),
            ("tools/list", McpMethod::ToolsList),
            ("tools/call", McpMethod::ToolsCall),
            ("resources/list", McpMethod::ResourcesList),
            ("resources/read", McpMethod::ResourcesRead),
        ];
        TABLE.iter().find_map(|&(k, v)| (raw == k).then_some(v))
    }
}

/// response line (or `None` for notifications that take no reply).
pub(crate) fn process_mcp_line(store: &LibraryStore, line: &str) -> Option<String> {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(json_rpc_error(
                Value::Null,
                -32700,
                &format!("parse error: {err}"),
            ));
        }
    };
    let method = parsed.get("method").and_then(Value::as_str).unwrap_or("");
    let id = parsed.get("id").cloned();
    let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications omit `id` and expect no reply.
    let req_id = id?;

    match McpMethod::parse(method) {
        Some(McpMethod::Initialize) => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0]);
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                SUPPORTED_PROTOCOL_VERSIONS[0]
            };
            Some(json_rpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "ga-library",
                        "version": ga_library_core::VERSION
                    }
                }),
            ))
        }
        Some(McpMethod::Ping) => Some(json_rpc_ok(req_id, json!({}))),
        Some(McpMethod::ToolsList) => {
            let tools = list_library_tools();
            Some(json_rpc_ok(req_id, json!({ "tools": tools })))
        }
        Some(McpMethod::ToolsCall) => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(json_rpc_error(
                    req_id,
                    -32602,
                    "tools/call requires params.name",
                ));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match invoke_library_tool(store, name, &args) {
                Ok(result) => {
                    let pretty = serde_json::to_string_pretty(&result)
                        .unwrap_or_else(|_| result.to_string());
                    Some(json_rpc_ok(
                        req_id,
                        json!({
                            "content": [{ "type": "text", "text": pretty }],
                            "structuredContent": result,
                            "isError": false
                        }),
                    ))
                }
                Err(err) => Some(json_rpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": err.to_string() }],
                        "isError": true
                    }),
                )),
            }
        }
        Some(McpMethod::ResourcesList) => Some(handle_resources_list(store, req_id)),
        Some(McpMethod::ResourcesRead) => Some(handle_resources_read(store, req_id, &params)),
        None => Some(json_rpc_error(
            req_id,
            -32601,
            &format!("method not found: '{method}'"),
        )),
    }
}

fn handle_resources_list(store: &LibraryStore, req_id: Value) -> String {
    let mut resources = vec![
        json!({
            "uri": "ga-library://catalog/summary",
            "name": "Catalog Summary",
            "description": "Library inventory totals and LC department counts",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "ga-library://reading-bag/default",
            "name": "Active Reading Table Bag",
            "description": "Persisted Reading Table Bag with resolved bibliographic entries",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "ga-library://annotations/all",
            "name": "Reader Highlights & Annotations",
            "description": "All provenance-linked highlights, marginalia notes, quotes, and bookmarks",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "ga-library://retrieval/stats",
            "name": "Retrieval Index Stats",
            "description": "Live counts across CAS, page://, BM25, Knowledge Graph, and vectors",
            "mimeType": "application/json"
        }),
    ];

    if let Ok(engine) = RetrievalEngine::open_synced(store) {
        for page in engine.page_index.pages.values().take(50) {
            let label = page.heading.as_deref().map_or_else(
                || format!("Page {}", page.page_number),
                |h| format!("Page {} — {h}", page.page_number),
            );
            resources.push(json!({
                "uri": page.page_uri,
                "name": label,
                "description": format!("ko={} blake3={}", page.page_ko_id, page.content_blake3),
                "mimeType": "text/plain"
            }));
        }
    }

    json_rpc_ok(req_id, json!({ "resources": resources }))
}

fn handle_resources_read(store: &LibraryStore, req_id: Value, params: &Value) -> String {
    let Some(uri) = params.get("uri").and_then(Value::as_str).map(str::trim) else {
        return json_rpc_error(req_id, -32602, "resources/read requires params.uri");
    };
    if uri == "ga-library://catalog/summary" {
        return match store.summary() {
            Ok(summary) => resource_json_ok(req_id, uri, &json!(summary)),
            Err(err) => json_rpc_error(req_id, -32000, &err.to_string()),
        };
    }
    if let Some(bag_name) = uri.strip_prefix("ga-library://reading-bag/") {
        return match store.resolve_reading_bag_entries(Some(bag_name)) {
            Ok((bag, entries)) => {
                resource_json_ok(req_id, uri, &json!({ "bag": bag, "entries": entries }))
            }
            Err(err) => json_rpc_error(req_id, -32000, &err.to_string()),
        };
    }
    if uri == "ga-library://annotations/all" {
        return match store.list_annotations(&ga_library_core::AnnotationFilter::default()) {
            Ok(rows) => resource_json_ok(
                req_id,
                uri,
                &json!({ "count": rows.len(), "annotations": rows }),
            ),
            Err(err) => json_rpc_error(req_id, -32000, &err.to_string()),
        };
    }
    if uri == "ga-library://retrieval/stats" {
        return match RetrievalEngine::open_synced(store) {
            Ok(engine) => resource_json_ok(req_id, uri, &json!(engine.stats())),
            Err(err) => json_rpc_error(req_id, -32000, &err.to_string()),
        };
    }
    if uri.starts_with("page://") {
        let engine = match RetrievalEngine::open_synced(store) {
            Ok(e) => e,
            Err(err) => return json_rpc_error(req_id, -32000, &err.to_string()),
        };
        return match engine.page_index.get_page(uri) {
            Ok(page) => json_rpc_ok(
                req_id,
                json!({
                    "contents": [{
                        "uri": page.page_uri,
                        "mimeType": "text/plain",
                        "text": page.text
                    }]
                }),
            ),
            Err(err) => json_rpc_error(req_id, -32002, &err.to_string()),
        };
    }
    json_rpc_error(req_id, -32002, &format!("unknown resource URI '{uri}'"))
}

fn resource_json_ok(req_id: Value, uri: &str, payload: &Value) -> String {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
    json_rpc_ok(
        req_id,
        json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": text
            }]
        }),
    )
}

fn json_rpc_ok(id: Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn json_rpc_error(id: Value, code: i32, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
    .to_string()
}
