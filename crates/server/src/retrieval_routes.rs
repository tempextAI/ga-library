//! Agent-optimized retrieval HTTP route handlers for `ga-library-server`:
//! `POST /api/retrieve`, `GET /api/retrieval/stats`, `GET /api/pages/{id}`,
//! `GET /api/page`, `GET /api/cas/{hash}`, `GET /api/graph/{id}`, and `POST /api/embeddings`.
//!
//! All synchronous retrieval engine opens, incremental syncs, and index queries run on
//! Tokio's blocking thread pool (`spawn_blocking`) against a shared cached [`RetrievalEngine`]
//! whose on-disk `meta.json` and `vectors.json` stamps are checked before reusing the cache.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use ga_library_core::{LibraryStore, RetrievalEngine, RetrieveRequest, VectorMetric};
use serde::Deserialize;
use serde_json::json;

use crate::{AppState, json_resp};

type FileStamp = Option<(SystemTime, u64)>;

/// Cached [`RetrievalEngine`] guarded by on-disk stamp validation for external updates.
pub(crate) struct CachedRetrievalEngine {
    engine: RetrievalEngine,
    meta_stamp: FileStamp,
    vectors_stamp: FileStamp,
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn retrieval_stamps(store: &LibraryStore) -> (FileStamp, FileStamp) {
    let dir = store.root_dir().join("retrieval");
    (
        file_stamp(&dir.join("meta.json")),
        file_stamp(&dir.join("vectors.json")),
    )
}

async fn run_retrieval_blocking<F>(state: &AppState, op: F) -> Response
where
    F: FnOnce(&mut RetrievalEngine, &LibraryStore) -> Response + Send + 'static,
{
    let store = Arc::clone(&state.store);
    let cache = Arc::clone(&state.retrieval_cache);
    let join = tokio::task::spawn_blocking(move || {
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (meta_stamp, vectors_stamp) = retrieval_stamps(&store);
        let needs_reload = guard.as_ref().is_none_or(|cached| {
            cached.meta_stamp != meta_stamp || cached.vectors_stamp != vectors_stamp
        });
        if needs_reload {
            match RetrievalEngine::open_synced(&store) {
                Ok(engine) => {
                    let (new_meta, new_vectors) = retrieval_stamps(&store);
                    *guard = Some(CachedRetrievalEngine {
                        engine,
                        meta_stamp: new_meta,
                        vectors_stamp: new_vectors,
                    });
                }
                Err(err) => {
                    return json_resp(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &json!({ "error": err.to_string() }),
                    );
                }
            }
        } else if let Some(cached) = guard.as_mut()
            && let Err(err) = cached.engine.sync_incremental(&store)
        {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }

        let Some(cached) = guard.as_mut() else {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": "retrieval engine cache unavailable" }),
            );
        };
        let resp = op(&mut cached.engine, &store);
        let (post_meta, post_vectors) = retrieval_stamps(&store);
        cached.meta_stamp = post_meta;
        cached.vectors_stamp = post_vectors;
        resp
    })
    .await;

    match join {
        Ok(resp) => resp,
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": format!("retrieval worker failed: {err}") }),
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct PageUriQuery {
    uri: String,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GraphQuery {
    depth: Option<usize>,
    rel: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct EmbedRequestBody {
    item_id: String,
    #[serde(default)]
    page_uri: Option<String>,
    model: String,
    #[serde(default)]
    metric: Option<String>,
    #[serde(default)]
    model_sha256: Option<String>,
    vector: Vec<f32>,
}

pub(crate) async fn handle_retrieve(State(state): State<AppState>, body: String) -> Response {
    let req: RetrieveRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid retrieve payload: {err}") }),
            );
        }
    };
    run_retrieval_blocking(&state, move |engine, store| {
        match engine.retrieve(store, &req) {
            Ok(resp) => json_resp(StatusCode::OK, &json!(resp)),
            Err(err) => json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": err.to_string() }),
            ),
        }
    })
    .await
}

pub(crate) async fn handle_retrieval_stats(State(state): State<AppState>) -> Response {
    run_retrieval_blocking(&state, |engine, _| {
        json_resp(StatusCode::OK, &json!(engine.stats()))
    })
    .await
}

pub(crate) async fn handle_list_pages(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    run_retrieval_blocking(&state, move |engine, _| {
        let pages = engine.page_index.list_pages(&id);
        if pages.is_empty() {
            return json_resp(
                StatusCode::NOT_FOUND,
                &json!({ "error": "no indexed pages found for item", "id": id }),
            );
        }
        json_resp(
            StatusCode::OK,
            &json!({ "item_id": id, "count": pages.len(), "pages": pages }),
        )
    })
    .await
}

pub(crate) async fn handle_get_page(
    State(state): State<AppState>,
    Query(q): Query<PageUriQuery>,
) -> Response {
    run_retrieval_blocking(&state, move |engine, _| {
        match engine.page_index.get_page(&q.uri) {
            Ok(page) => json_resp(StatusCode::OK, &json!(page)),
            Err(err) => json_resp(StatusCode::NOT_FOUND, &json!({ "error": err.to_string() })),
        }
    })
    .await
}

pub(crate) async fn handle_cas_lookup(
    State(state): State<AppState>,
    AxumPath(hash): AxumPath<String>,
) -> Response {
    run_retrieval_blocking(&state, move |engine, _| {
        let Some(entry) = engine.cas.lookup(&hash) else {
            return json_resp(
                StatusCode::NOT_FOUND,
                &json!({ "error": "CAS entry not found", "hash": hash }),
            );
        };
        let verification = engine.cas.verify_item(&entry.blake3).ok();
        json_resp(
            StatusCode::OK,
            &json!({ "entry": entry, "verification": verification }),
        )
    })
    .await
}

pub(crate) async fn handle_graph_neighbors(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GraphQuery>,
) -> Response {
    run_retrieval_blocking(&state, move |engine, _| {
        let depth = q.depth.unwrap_or(2);
        let neighbors = match engine.graph.neighbors(&id, depth, q.rel.as_deref()) {
            Ok(ns) => ns,
            Err(err) => {
                return json_resp(StatusCode::NOT_FOUND, &json!({ "error": err.to_string() }));
            }
        };
        let backlinks = engine.graph.backlinks(&id).unwrap_or_default();
        json_resp(
            StatusCode::OK,
            &json!({
                "node_id": id,
                "depth": depth,
                "neighbors": neighbors,
                "backlinks": backlinks,
            }),
        )
    })
    .await
}

pub(crate) async fn handle_upsert_embedding(
    State(state): State<AppState>,
    body: String,
) -> Response {
    let req: EmbedRequestBody = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid embedding payload: {err}") }),
            );
        }
    };
    let metric = match req.metric.as_deref() {
        Some(raw) => match VectorMetric::parse_name(raw) {
            Some(m) => m,
            None => {
                return json_resp(
                    StatusCode::BAD_REQUEST,
                    &json!({ "error": format!("unknown vector metric '{raw}'") }),
                );
            }
        },
        None => VectorMetric::Cosine,
    };
    run_retrieval_blocking(&state, move |engine, _| {
        match engine.upsert_custom_embedding(
            &req.item_id,
            req.page_uri.as_deref(),
            &req.model,
            metric,
            req.model_sha256,
            req.vector,
        ) {
            Ok(rec) => json_resp(StatusCode::OK, &json!(rec)),
            Err(err) => json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": err.to_string() }),
            ),
        }
    })
    .await
}
