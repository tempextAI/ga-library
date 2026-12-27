//! Canonical JSON tool registry and dispatcher shared by `ga-library mcp`
//! (stdio JSON-RPC 2.0 MCP server) and `ga-library-server` (`POST /invoke`).
//!
//! Single source of truth for all 40 agent tools across catalog read/write/sync/edit/remove,
//! 5-pillar retrieval, `page://` indexing, CAS verification, knowledge graph,
//! persistent Reading Bags, reader Highlights/Annotations, OKF v0.2 / Obsidian /
//! Genesis OSM Edge (KO v6.0 + v4.4.0 Knowledge Pages, OKF import, sync, search, SPARQL, doctor),
//! and unified Genesis settings/themes/keybindings/openers.

mod adapter_ops;
mod catalog_ops;
mod descriptors;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::LibraryError;
use crate::store::LibraryStore;

/// Machine-readable descriptor for one canonical `ga-library` agent tool (MCP `tools/list` shape).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryToolDescriptor {
    /// Canonical dotted tool name (for example `"retrieval.search"`, `"pages.get"`).
    pub name: String,
    /// Concise plain-language description of what the tool does.
    pub description: String,
    /// JSON Schema (`type: "object"`) describing tool arguments.
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// Return the complete canonical 40-tool descriptor list for MCP `tools/list` and `/describe`.
#[must_use]
pub fn list_library_tools() -> Vec<LibraryToolDescriptor> {
    descriptors::list_library_tools()
}

/// Dispatch any canonical `ga-library` tool by name against `store`.
pub fn invoke_library_tool(
    store: &LibraryStore,
    tool: &str,
    args: &Value,
) -> Result<Value, LibraryError> {
    let name = tool.trim();
    if let Some(res) = catalog_ops::dispatch_catalog_retrieval_tool(store, name, args) {
        return res;
    }
    if let Some(res) = adapter_ops::dispatch_bag_export_tool(store, name, args) {
        return res;
    }
    if let Some(res) = adapter_ops::dispatch_settings_ui_tool(store, name, args) {
        return res;
    }
    Err(LibraryError::InvalidInput {
        context: "invoke_library_tool".to_string(),
        reason: format!("unknown invoke tool '{name}'"),
    })
}

pub(super) fn req_str<'a>(
    args: &'a Value,
    field: &str,
    ctx: &str,
) -> Result<&'a str, LibraryError> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LibraryError::InvalidInput {
            context: ctx.to_string(),
            reason: format!("{ctx} requires non-empty string args.{field}"),
        })
}

pub(super) fn opt_str<'a>(args: &'a Value, field: &str) -> Option<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests;
