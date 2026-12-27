//! Cover artwork HTTP route for `ga-library-server`: `GET /api/covers/{id}`.
//!
//! Serves the cached (or lazily extracted) embedded EPUB/CBZ cover image with its
//! detected media type. Item IDs are BLAKE3 content addresses, so responses are
//! marked immutable for client caching.

use std::collections::BTreeMap;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ga_library_core::{LibraryEntry, LibraryError, LibraryStore};
use serde_json::json;

use crate::{AppState, json_resp};

pub(crate) async fn handle_get_cover(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.store.read_cover_bytes(&id) {
        Ok(Some((media_type, bytes))) => {
            let content_type = HeaderValue::from_str(&media_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, content_type),
                    (
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("public, max-age=31536000, immutable"),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(None) => json_resp(
            StatusCode::NOT_FOUND,
            &json!({ "error": "item has no embedded cover", "id": id }),
        ),
        Err(LibraryError::InvalidInput { reason, .. }) => {
            json_resp(StatusCode::NOT_FOUND, &json!({ "error": reason, "id": id }))
        }
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

/// Map item IDs to cached cover media types without reading source documents.
pub(crate) fn cached_cover_types(
    store: &LibraryStore,
    entries: &[LibraryEntry],
) -> BTreeMap<String, String> {
    entries
        .iter()
        .filter_map(|entry| {
            store
                .cached_cover(&entry.book_id)
                .ok()
                .flatten()
                .map(|cover| (entry.book_id.as_str().to_string(), cover.media_type))
        })
        .collect()
}
