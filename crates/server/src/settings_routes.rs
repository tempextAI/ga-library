//! Standard `genesis-settings`, catalog entry mutation, and unified 40-tool agent HTTP endpoints:
//! `GET /v1/settings`, `PATCH /v1/settings`, `GET /v1/themes`, `GET /v1/keybindings`,
//! `PATCH/DELETE /api/entries/{id}`, `GET/PUT /api/reading-bag`,
//! `GET/POST /api/annotations`, `DELETE /api/annotations/{id}`,
//! and `POST /invoke` (full parity with `ga-library mcp`).

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use ga_library_core::{
    LibraryError, LibraryMetadataPatch, MenuPlatform, available_themes, build_library_menu_spec,
    effective_keybindings, invoke_library_tool,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{AppState, json_resp};

#[derive(Debug, Deserialize)]
struct PatchSettingBody {
    key: String,
    value: Value,
}

#[derive(Debug, Deserialize)]
struct InvokeBody {
    tool: String,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ReadingBagQuery {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReadingBagUpdateBody {
    action: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct AnnotationsQuery {
    item_id: Option<String>,
    kind: Option<String>,
    tag: Option<String>,
    query: Option<String>,
    bag: Option<String>,
    limit: Option<usize>,
}

/// `GET /v1/settings` — return unified `genesis-settings` TOML state.
pub(crate) async fn handle_v1_get_settings(State(state): State<AppState>) -> Response {
    match state.store.load_app_settings() {
        Ok(settings) => json_resp(
            StatusCode::OK,
            &json!({
                "settings_path": state.store.app_settings_path(),
                "active_theme": settings.active_theme_name(true),
                "settings": settings,
            }),
        ),
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

/// `PATCH /v1/settings` — mutate one dotted key via `genesis-settings::edit`.
pub(crate) async fn handle_v1_patch_settings(
    State(state): State<AppState>,
    body: String,
) -> Response {
    let parsed: PatchSettingBody = match serde_json::from_str(&body) {
        Ok(req) => req,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid PATCH /v1/settings JSON: {err}") }),
            );
        }
    };
    apply_dotted_setting(&state, &parsed.key, &parsed.value)
}

/// `GET /v1/themes` — return all built-in + `genesis-settings` themes with hex swatches.
pub(crate) async fn handle_v1_themes(State(state): State<AppState>) -> Response {
    let active = state
        .store
        .load_app_settings()
        .map(|s| s.active_theme_name(true).to_string())
        .unwrap_or_else(|_| "espresso-oak".to_string());
    let themes = available_themes();
    json_resp(
        StatusCode::OK,
        &json!({
            "active_theme": active,
            "count": themes.len(),
            "themes": themes,
        }),
    )
}

/// `GET /v1/keybindings` — return effective declarative shortcuts and menu sections.
pub(crate) async fn handle_v1_keybindings(State(state): State<AppState>) -> Response {
    match state.store.load_app_settings() {
        Ok(settings) => {
            let bindings = effective_keybindings(&settings);
            let menu = build_library_menu_spec(MenuPlatform::current(), &settings);
            let sections: Vec<Value> = menu
                .sections
                .iter()
                .map(|sec| {
                    json!({
                        "title": sec.title,
                        "item_count": sec.items.len(),
                    })
                })
                .collect();
            json_resp(
                StatusCode::OK,
                &json!({
                    "command_palette": "Ctrl+K / Cmd+K",
                    "count": bindings.len(),
                    "keybindings": bindings,
                    "menu_sections": sections,
                }),
            )
        }
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

/// `POST /invoke` — unified 40-tool Genesis agent surface sharing `ga_library_core::invoke_library_tool`
/// with `ga-library mcp`.
pub(crate) async fn handle_invoke(State(state): State<AppState>, body: String) -> Response {
    let req: InvokeBody = match serde_json::from_str(&body) {
        Ok(req) => req,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid /invoke JSON: {err}") }),
            );
        }
    };
    match invoke_library_tool(&state.store, &req.tool, &req.args) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `GET /api/reading-bag` — inspect persisted default or named Reading Table Bag.
pub(crate) async fn handle_get_reading_bag(
    State(state): State<AppState>,
    Query(q): Query<ReadingBagQuery>,
) -> Response {
    match invoke_library_tool(&state.store, "reading_bag.get", &json!({ "name": q.name })) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `PUT /api/reading-bag` — add, remove, or clear items in a persisted Reading Table Bag.
pub(crate) async fn handle_put_reading_bag(
    State(state): State<AppState>,
    body: String,
) -> Response {
    let parsed: ReadingBagUpdateBody = match serde_json::from_str(&body) {
        Ok(req) => req,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid PUT /api/reading-bag JSON: {err}") }),
            );
        }
    };
    match invoke_library_tool(
        &state.store,
        "reading_bag.update",
        &json!({
            "action": parsed.action,
            "name": parsed.name,
            "item_id": parsed.item_id,
        }),
    ) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `GET /api/annotations` — list provenance-linked reader highlights, notes, quotes, and bookmarks.
pub(crate) async fn handle_get_annotations(
    State(state): State<AppState>,
    Query(q): Query<AnnotationsQuery>,
) -> Response {
    match invoke_library_tool(
        &state.store,
        "annotations.list",
        &json!({
            "item_id": q.item_id,
            "kind": q.kind,
            "tag": q.tag,
            "query": q.query,
            "reading_bag": q.bag,
            "limit": q.limit,
        }),
    ) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `POST /api/annotations` — create one provenance-linked reader annotation.
pub(crate) async fn handle_post_annotation(
    State(state): State<AppState>,
    body: String,
) -> Response {
    let parsed: Value = match serde_json::from_str(&body) {
        Ok(val) => val,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid POST /api/annotations JSON: {err}") }),
            );
        }
    };
    match invoke_library_tool(&state.store, "annotations.add", &parsed) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `DELETE /api/annotations/{id}` — delete one persisted annotation by exact ID.
pub(crate) async fn handle_delete_annotation(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match invoke_library_tool(
        &state.store,
        "annotations.delete",
        &json!({ "annotation_id": id }),
    ) {
        Ok(payload) => json_resp(StatusCode::OK, &payload),
        Err(err) => map_library_error(err),
    }
}

/// `PATCH /api/entries/{id}` — update bibliographic/curation metadata on one cataloged entry.
pub(crate) async fn handle_patch_entry(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: String,
) -> Response {
    let item_id = match state.store.resolve_entry_id(&id) {
        Ok(found) => found,
        Err(err) => return map_lookup_error(err),
    };
    let patch: LibraryMetadataPatch = match serde_json::from_str(&body) {
        Ok(val) => val,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid PATCH /api/entries/{{id}} JSON: {err}") }),
            );
        }
    };
    match state.store.update_metadata(&item_id, &patch) {
        Ok(entry) => json_resp(StatusCode::OK, &json!({ "entry": entry })),
        Err(err) => map_library_error(err),
    }
}

/// `DELETE /api/entries/{id}` — remove one item from the catalog, progress state, Reading Bags,
/// annotations, and active retrieval indices without deleting the source file on disk.
pub(crate) async fn handle_delete_entry(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let item_id = match state.store.resolve_entry_id(&id) {
        Ok(found) => found,
        Err(err) => return map_lookup_error(err),
    };
    match state.store.remove_entry(&item_id) {
        Ok(report) => json_resp(StatusCode::OK, &json!(report)),
        Err(err) => map_library_error(err),
    }
}

fn map_lookup_error(err: LibraryError) -> Response {
    let status = match &err {
        LibraryError::InvalidInput { reason, .. } if reason.contains("not found") => {
            StatusCode::NOT_FOUND
        }
        LibraryError::InvalidInput { .. } | LibraryError::Format { .. } => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    json_resp(status, &json!({ "error": err.to_string() }))
}

fn map_library_error(err: LibraryError) -> Response {
    let status = match err {
        LibraryError::InvalidInput { .. } | LibraryError::Format { .. } => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    json_resp(status, &json!({ "error": err.to_string() }))
}

fn apply_dotted_setting(state: &AppState, key: &str, value: &Value) -> Response {
    let raw = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let current = match state.store.load_app_settings() {
        Ok(s) => s,
        Err(err) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    let updated = match current.set_key(key, &raw) {
        Ok(u) => u,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    if let Err(err) = state.store.save_app_settings(&updated) {
        return json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        );
    }
    json_resp(
        StatusCode::OK,
        &json!({
            "key": key,
            "settings_path": state.store.app_settings_path(),
            "active_theme": updated.active_theme_name(true),
            "settings": updated,
        }),
    )
}
