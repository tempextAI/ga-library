//! `ga-library-server`: Embeddable loopback HTTP library catalog, OPDS 1.2
//! acquisition feed, and KOReader `kosync` progress sync server.
//!
//! Routes exposed:
//! - `GET /health`
//! - `GET /describe`
//! - `GET /opds` (OPDS 1.2 Atom XML acquisition catalog)
//! - `GET /api/entries` (filtered JSON catalog snapshot)
//! - `GET /api/summary` (storage & inventory summary)
//! - `GET /api/covers/{id}` (cached embedded EPUB/CBZ cover image)
//! - `POST /api/sync` (rescan configured folders & LC taxonomy)
//! - `PUT /syncs/progress` (KOReader `kosync` progress write)
//! - `GET /syncs/progress/{document}` (KOReader `kosync` progress read)

mod cover_routes;
mod retrieval_routes;
mod settings_routes;
mod watch_task;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use ga_library_core::{
    Api, BookshelfCategory, BookshelfFilter, BookshelfSort, BookshelfStatus, KosyncProgress,
    LibraryStore, LibrarySyncSource, PrimaryDocumentType, build_lc_catalog_card,
    build_opds_feed_with_covers, filter_bookshelf, get_kosync_progress, put_kosync_progress,
    sync_obsidian_vault_into_store, sync_okf_bundle_into_store,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Server error type for `ga-library-server`.
#[derive(Debug, Error)]
pub enum ServerError {
    /// Underlying catalog error.
    #[error("library core error: {0}")]
    Core(#[from] ga_library_core::LibraryError),
    /// Network or bind error.
    #[error("transport error: {0}")]
    Transport(String),
}

/// Configuration for [`RunningLibraryServer`].
#[derive(Debug, Clone)]
pub struct LibraryServerConfig {
    /// Local port (`0` = ephemeral loopback port).
    pub port: u16,
    /// Library storage directory.
    pub library_root: PathBuf,
    /// Feed title advertised in OPDS 1.2 XML.
    pub feed_title: String,
    /// Optional bounded polling auto-ingest interval in seconds (`None` disables watching).
    pub watch_interval_secs: Option<u64>,
}

impl Default for LibraryServerConfig {
    fn default() -> Self {
        Self {
            port: 0,
            library_root: LibraryStore::default_root_dir(),
            feed_title: "ga-library Catalog".to_string(),
            watch_interval_secs: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) store: Arc<LibraryStore>,
    pub(crate) retrieval_cache:
        Arc<std::sync::Mutex<Option<retrieval_routes::CachedRetrievalEngine>>>,
    pub(crate) auth_token_env: Option<String>,
    pub(crate) base_url: String,
    pub(crate) feed_title: String,
}

fn resolve_api_bind_ip(api: &Api) -> Result<(IpAddr, Option<String>), ServerError> {
    let token_env = Some(api.token_env.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_bind = api.bind.trim();
    let ip = if raw_bind.is_empty()
        || raw_bind.eq_ignore_ascii_case("localhost")
        || raw_bind == "127.0.0.1"
    {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else if raw_bind == "::1" || raw_bind == "[::1]" {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        raw_bind
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .map_err(|err| {
                ServerError::Transport(format!("invalid api.bind address '{raw_bind}': {err}"))
            })?
    };
    if !ip.is_loopback() {
        let has_token = token_env
            .as_deref()
            .and_then(|env_name| std::env::var(env_name).ok())
            .is_some_and(|v| !v.trim().is_empty());
        if !has_token {
            return Err(ServerError::Transport(format!(
                "refusing non-loopback api.bind '{ip}' without a non-empty api.token_env bearer token"
            )));
        }
    }
    Ok((ip, token_env))
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn bearer_matches(header_value: Option<&str>, expected: Option<&str>) -> bool {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(supplied) = header_value.and_then(|h| h.strip_prefix("Bearer ")) else {
        return false;
    };
    ct_eq_bytes(supplied.trim().as_bytes(), expected.as_bytes())
}

async fn enforce_api_auth(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(env_name) = state.auth_token_env.as_deref() else {
        return next.run(req).await;
    };
    if req.uri().path() == "/health" {
        return next.run(req).await;
    }
    let expected = std::env::var(env_name).ok();
    let supplied = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if !bearer_matches(supplied, expected.as_deref()) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            &json!({ "error": "missing or invalid Bearer token" }),
        );
    }
    next.run(req).await
}

/// Synchronous pre-bind setup extracted from [`RunningLibraryServer::start`] so the
/// async state machine captures minimal locals across `.await` (`MEM-FOOT-004`).
struct PreparedServerStart {
    store: LibraryStore,
    bind_addr: SocketAddr,
    auth_token_env: Option<String>,
    feed_title: String,
    watch_interval_secs: Option<u64>,
}

fn prepare_server_start(config: LibraryServerConfig) -> Result<PreparedServerStart, ServerError> {
    let store = LibraryStore::open(&config.library_root)?;
    let app_settings = store.load_app_settings()?;
    let (bind_ip, auth_token_env) = resolve_api_bind_ip(&app_settings.api)?;
    Ok(PreparedServerStart {
        store,
        bind_addr: SocketAddr::new(bind_ip, config.port),
        auth_token_env,
        feed_title: config.feed_title,
        watch_interval_secs: config.watch_interval_secs,
    })
}

fn finish_server_start(
    prepared: PreparedServerStart,
    listener: TcpListener,
    addr: SocketAddr,
) -> RunningLibraryServer {
    let base_url = match addr.ip() {
        IpAddr::V4(v4) => format!("http://{v4}:{}", addr.port()),
        IpAddr::V6(v6) => format!("http://[{v6}]:{}", addr.port()),
    };
    let state = AppState {
        store: Arc::new(prepared.store),
        retrieval_cache: Arc::new(std::sync::Mutex::new(None)),
        auth_token_env: prepared.auth_token_env,
        base_url: base_url.clone(),
        feed_title: prepared.feed_title,
    };
    let watch = prepared
        .watch_interval_secs
        .map(|secs| watch_task::spawn_watch_task(Arc::clone(&state.store), secs));
    let router = Router::new()
        .route("/health", get(handle_health))
        .route("/describe", get(handle_describe))
        .route("/opds", get(handle_opds))
        .route("/api/entries", get(handle_entries))
        .route(
            "/api/entries/{id}",
            axum::routing::patch(settings_routes::handle_patch_entry)
                .delete(settings_routes::handle_delete_entry),
        )
        .route("/api/card/{id}", get(handle_lc_card))
        .route("/api/summary", get(handle_summary))
        .route("/api/covers/{id}", get(cover_routes::handle_get_cover))
        .route(
            "/api/settings/openers",
            get(handle_get_openers).put(handle_put_openers),
        )
        .route(
            "/v1/settings",
            get(settings_routes::handle_v1_get_settings)
                .patch(settings_routes::handle_v1_patch_settings),
        )
        .route("/v1/themes", get(settings_routes::handle_v1_themes))
        .route(
            "/v1/keybindings",
            get(settings_routes::handle_v1_keybindings),
        )
        .route("/invoke", post(settings_routes::handle_invoke))
        .route(
            "/api/reading-bag",
            get(settings_routes::handle_get_reading_bag)
                .put(settings_routes::handle_put_reading_bag),
        )
        .route(
            "/api/annotations",
            get(settings_routes::handle_get_annotations)
                .post(settings_routes::handle_post_annotation),
        )
        .route(
            "/api/annotations/{id}",
            axum::routing::delete(settings_routes::handle_delete_annotation),
        )
        .route("/api/sync", post(handle_sync))
        .route("/api/retrieve", post(retrieval_routes::handle_retrieve))
        .route(
            "/api/retrieval/stats",
            get(retrieval_routes::handle_retrieval_stats),
        )
        .route("/api/pages/{id}", get(retrieval_routes::handle_list_pages))
        .route("/api/page", get(retrieval_routes::handle_get_page))
        .route("/api/cas/{hash}", get(retrieval_routes::handle_cas_lookup))
        .route(
            "/api/graph/{id}",
            get(retrieval_routes::handle_graph_neighbors),
        )
        .route(
            "/api/embeddings",
            post(retrieval_routes::handle_upsert_embedding),
        )
        .route("/syncs/progress", put(handle_kosync_put))
        .route("/syncs/progress/{document}", get(handle_kosync_get))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            enforce_api_auth,
        ))
        .with_state(state);

    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let outcome = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                if rx.await.is_err() {
                    // Shutdown sender dropped; terminate server loop.
                }
            })
            .await;
        if outcome.is_err() {
            // Server exited during shutdown.
        }
    });

    RunningLibraryServer {
        addr,
        base_url,
        shutdown_tx: Some(tx),
        task: Some(task),
        watch,
    }
}

/// Live handle to a running loopback `ga-library-server` instance.
pub struct RunningLibraryServer {
    addr: SocketAddr,
    base_url: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    watch: Option<JoinHandle<()>>,
}

impl RunningLibraryServer {
    /// Start the HTTP library server honoring `[api]` (`bind`, `token_env`) from `settings.toml`.
    pub async fn start(config: LibraryServerConfig) -> Result<Self, ServerError> {
        let prepared = prepare_server_start(config)?;
        let listener = TcpListener::bind(prepared.bind_addr)
            .await
            .map_err(|err| ServerError::Transport(err.to_string()))?;
        let addr = listener
            .local_addr()
            .map_err(|err| ServerError::Transport(err.to_string()))?;
        Ok(finish_server_start(prepared, listener, addr))
    }

    /// Bound local socket address.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Base HTTP URL (`http://127.0.0.1:<port>`).
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Gracefully stop the HTTP server.
    pub async fn shutdown(mut self) {
        if let Some(watch) = self.watch.take() {
            watch.abort();
        }
        if let Some(tx) = self.shutdown_tx.take()
            && tx.send(()).is_err()
        {
            // Server already stopped.
        }
        if let Some(handle) = self.task.take()
            && handle.await.is_err()
        {
            // Task join ended cleanly on shutdown.
        }
    }
}

impl Drop for RunningLibraryServer {
    fn drop(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.abort();
        }
        if let Some(tx) = self.shutdown_tx.take()
            && tx.send(()).is_err()
        {
            // Server already stopped.
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct EntryQuery {
    category: Option<String>,
    status: Option<String>,
    lc: Option<String>,
    tag: Option<String>,
    collection: Option<String>,
    q: Option<String>,
    sort: Option<String>,
}

const MAX_SYNC_ERRORS: usize = 16;

#[derive(Debug, Serialize)]
struct SyncSummary {
    scanned_roots: usize,
    discovered_files: usize,
    registered_items: usize,
    entries_retired: usize,
    covers_cached: usize,
    error_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
}

fn record_sync_error(
    error_count: &mut usize,
    errors: &mut Vec<String>,
    context: &str,
    err: impl std::fmt::Display,
) {
    *error_count += 1;
    if errors.len() < MAX_SYNC_ERRORS {
        errors.push(format!("{context}: {err}"));
    }
}

async fn handle_health() -> Response {
    json_resp(
        StatusCode::OK,
        &json!({ "status": "ok", "service": "ga-library-server", "version": ga_library_core::VERSION }),
    )
}

async fn handle_describe(State(state): State<AppState>) -> Response {
    let tool_names: Vec<String> = ga_library_core::list_library_tools()
        .into_iter()
        .map(|t| t.name)
        .collect();
    json_resp(
        StatusCode::OK,
        &json!({
            "service": "ga-library-server",
            "version": ga_library_core::VERSION,
            "base_url": state.base_url,
            "adapters": ["lc_card_catalog", "digital_publishing_metadata", "google_okf", "obsidian_vault", "osm_edge_ko_v6"],
            "retrieval_modalities": ["cas", "page_index", "bm25", "custom_embeddings", "knowledge_graph", "hybrid_rrf"],
            "invoke_tools": tool_names,
            "routes": [
                "GET /health",
                "GET /describe",
                "GET /opds",
                "GET /api/entries",
                "PATCH /api/entries/{id}",
                "DELETE /api/entries/{id}",
                "GET /api/card/{id}",
                "GET /api/summary",
                "GET /api/covers/{id}",
                "GET /api/reading-bag",
                "PUT /api/reading-bag",
                "GET /api/annotations",
                "POST /api/annotations",
                "DELETE /api/annotations/{id}",
                "GET /api/settings/openers",
                "PUT /api/settings/openers",
                "GET /v1/settings",
                "PATCH /v1/settings",
                "GET /v1/themes",
                "GET /v1/keybindings",
                "POST /invoke",
                "POST /api/sync",
                "POST /api/retrieve",
                "GET /api/retrieval/stats",
                "GET /api/pages/{id}",
                "GET /api/page",
                "GET /api/cas/{hash}",
                "GET /api/graph/{id}",
                "POST /api/embeddings",
                "PUT /syncs/progress",
                "GET /syncs/progress/{document}"
            ]
        }),
    )
}

async fn handle_opds(State(state): State<AppState>) -> Response {
    match state.store.list_entries() {
        Ok(entries) => {
            let covers = cover_routes::cached_cover_types(&state.store, &entries);
            let xml = build_opds_feed_with_covers(
                &state.feed_title,
                &entries,
                &state.base_url,
                "",
                &covers,
            );
            (
                StatusCode::OK,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(
                        "application/atom+xml;profile=opds-catalog;kind=acquisition; charset=utf-8",
                    ),
                )],
                xml,
            )
                .into_response()
        }
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

async fn handle_entries(State(state): State<AppState>, Query(q): Query<EntryQuery>) -> Response {
    let entries = match state.store.list_entries() {
        Ok(e) => e,
        Err(err) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    let mut filter = BookshelfFilter::default();
    if let Some(cat) = q
        .category
        .as_deref()
        .and_then(BookshelfCategory::parse_name)
    {
        filter.category = cat;
    }
    if let Some(st) = q.status.as_deref().and_then(BookshelfStatus::parse_name) {
        filter.status = st;
    }
    if let Some(sort) = q.sort.as_deref().and_then(BookshelfSort::parse_name) {
        filter.sort = sort;
    }
    filter.lc_section = q.lc;
    filter.tag = q.tag;
    filter.collection = q.collection;
    filter.query = q.q.unwrap_or_default();

    let snapshot = filter_bookshelf(&entries, &filter);
    json_resp(
        StatusCode::OK,
        &json!({
            "total": entries.len(),
            "matched": snapshot.entries.len(),
            "lc_counts": snapshot.lc_counts,
            "entries": snapshot.entries,
        }),
    )
}

async fn handle_lc_card(State(state): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let entries = match state.store.list_entries() {
        Ok(e) => e,
        Err(err) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    let needle = id.trim();
    match entries
        .iter()
        .find(|e| e.book_id.as_str() == needle || e.book_id.as_str().starts_with(needle))
    {
        Some(entry) => {
            let card = build_lc_catalog_card(entry);
            json_resp(
                StatusCode::OK,
                &json!({
                    "card": card,
                    "text": card.render_text_card(),
                    "publishing": entry.publishing,
                    "provenance": entry.provenance,
                }),
            )
        }
        None => json_resp(
            StatusCode::NOT_FOUND,
            &json!({ "error": "catalog entry not found", "id": id }),
        ),
    }
}

async fn handle_summary(State(state): State<AppState>) -> Response {
    match state.store.summary() {
        Ok(summary) => json_resp(StatusCode::OK, &json!(summary)),
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

async fn handle_sync(State(state): State<AppState>) -> Response {
    let sources = match state.store.list_sync_sources() {
        Ok(s) => s,
        Err(err) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    let mut scanned_roots = 0usize;
    let mut discovered_files = 0usize;
    let mut registered_items = 0usize;
    let mut entries_retired = 0usize;
    let mut error_count = 0usize;
    let mut errors = Vec::new();
    for src in sources {
        match src {
            LibrarySyncSource::LocalFolder { path, .. }
            | LibrarySyncSource::CalibreLibrary { path, .. }
                if path.is_dir() =>
            {
                scanned_roots += 1;
                match state.store.scan_directory(&path, 5) {
                    Ok(files) => {
                        discovered_files += files.len();
                        for file in files {
                            match state.store.register_file(&file, None, None) {
                                Ok(entry) => {
                                    registered_items += 1;
                                    match state.store.retire_superseded_entries(
                                        &entry.source_path,
                                        &entry.book_id,
                                    ) {
                                        Ok(retired) => entries_retired += retired,
                                        Err(err) => record_sync_error(
                                            &mut error_count,
                                            &mut errors,
                                            &format!("retire {}", entry.source_path.display()),
                                            err,
                                        ),
                                    }
                                }
                                Err(err) => record_sync_error(
                                    &mut error_count,
                                    &mut errors,
                                    &format!("register {}", file.display()),
                                    err,
                                ),
                            }
                        }
                    }
                    Err(err) => record_sync_error(
                        &mut error_count,
                        &mut errors,
                        &format!("scan {}", path.display()),
                        err,
                    ),
                }
            }
            LibrarySyncSource::OkfBundle { path, .. } if path.is_dir() => {
                scanned_roots += 1;
                match sync_okf_bundle_into_store(&state.store, &path, false) {
                    Ok(rep) => {
                        discovered_files += rep.concepts_indexed + rep.assets_indexed;
                        registered_items += rep.concepts_indexed + rep.assets_indexed;
                    }
                    Err(err) => record_sync_error(
                        &mut error_count,
                        &mut errors,
                        &format!("okf {}", path.display()),
                        err,
                    ),
                }
            }
            LibrarySyncSource::ObsidianVault { path, .. } if path.is_dir() => {
                scanned_roots += 1;
                match sync_obsidian_vault_into_store(&state.store, &path, false) {
                    Ok(rep) => {
                        let count = rep.notes_indexed + rep.canvases_indexed + rep.assets_indexed;
                        discovered_files += count;
                        registered_items += count;
                    }
                    Err(err) => record_sync_error(
                        &mut error_count,
                        &mut errors,
                        &format!("obsidian {}", path.display()),
                        err,
                    ),
                }
            }
            _ => {}
        }
    }
    let covers_cached = match state.store.refresh_missing_covers() {
        Ok(n) => n,
        Err(err) => {
            record_sync_error(&mut error_count, &mut errors, "refresh_missing_covers", err);
            0
        }
    };
    json_resp(
        StatusCode::OK,
        &json!(SyncSummary {
            scanned_roots,
            discovered_files,
            registered_items,
            entries_retired,
            covers_cached,
            error_count,
            errors,
        }),
    )
}

async fn handle_kosync_put(State(state): State<AppState>, body: String) -> Response {
    let record: KosyncProgress = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid kosync payload: {err}") }),
            );
        }
    };
    match put_kosync_progress(state.store.root_dir(), record) {
        Ok(ack) => json_resp(StatusCode::OK, &json!(ack)),
        Err(err) => json_resp(
            StatusCode::BAD_REQUEST,
            &json!({ "error": err.to_string() }),
        ),
    }
}

async fn handle_get_openers(State(state): State<AppState>) -> Response {
    match state.store.load_opener_settings() {
        Ok(settings) => json_resp(StatusCode::OK, &json!(settings)),
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct OpenerUpdateRequest {
    #[serde(default)]
    default_app: Option<String>,
    #[serde(default)]
    primary_apps: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    reset_all: bool,
}

async fn handle_put_openers(State(state): State<AppState>, body: String) -> Response {
    let req: OpenerUpdateRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(err) => {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("invalid opener settings payload: {err}") }),
            );
        }
    };
    let mut settings = match state.store.load_opener_settings() {
        Ok(s) => s,
        Err(err) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                &json!({ "error": err.to_string() }),
            );
        }
    };
    if req.reset_all {
        settings.reset_all();
    }
    if let Some(default_app) = req.default_app
        && let Err(err) = settings.set_default_app(default_app)
    {
        return json_resp(
            StatusCode::BAD_REQUEST,
            &json!({ "error": err.to_string() }),
        );
    }
    for (raw_type, app) in req.primary_apps {
        let Some(doc_type) = PrimaryDocumentType::parse_name(&raw_type) else {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": format!("unknown document type '{raw_type}'") }),
            );
        };
        if let Err(err) = settings.set_app_for_type(doc_type, app) {
            return json_resp(
                StatusCode::BAD_REQUEST,
                &json!({ "error": err.to_string() }),
            );
        }
    }
    match state.store.save_opener_settings(&settings) {
        Ok(()) => json_resp(StatusCode::OK, &json!(settings)),
        Err(err) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "error": err.to_string() }),
        ),
    }
}

async fn handle_kosync_get(
    State(state): State<AppState>,
    AxumPath(document): AxumPath<String>,
) -> Response {
    match get_kosync_progress(state.store.root_dir(), &document) {
        Ok(Some(progress)) => json_resp(StatusCode::OK, &json!(progress)),
        Ok(None) => json_resp(
            StatusCode::NOT_FOUND,
            &json!({ "error": "no progress recorded", "document": document }),
        ),
        Err(err) => json_resp(
            StatusCode::BAD_REQUEST,
            &json!({ "error": err.to_string() }),
        ),
    }
}

pub(crate) fn json_resp(status: StatusCode, val: &Value) -> Response {
    match serde_json::to_string(val) {
        Ok(body) => (
            status,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            )],
            body,
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            )],
            format!("json serialization failed: {err}"),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests;
