use std::fs;
use std::time::Duration;

use ga_library_core::parse_opds_catalog_xml;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;

struct TestError(String);

impl std::fmt::Debug for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::fmt::Display> From<E> for TestError {
    fn from(err: E) -> Self {
        Self(err.to_string())
    }
}

async fn http_req(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &[u8],
) -> Result<(u16, String), TestError> {
    let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)).await??;
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    s.write_all(req.as_bytes()).await?;
    if !body.is_empty() {
        s.write_all(body).await?;
    }
    s.flush().await?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await?;
    let text = String::from_utf8(raw)?;
    let (head, body_txt) = text
        .split_once("\r\n\r\n")
        .ok_or("missing HTTP header separator")?;
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .ok_or("missing status code")?
        .parse()?;
    Ok((status, body_txt.to_string()))
}

#[tokio::test]
async fn library_server_exposes_every_route_e2e() -> Result<(), TestError> {
    assert!(matches!(
        RunningLibraryServer::start(LibraryServerConfig {
            port: 0,
            library_root: PathBuf::new(),
            feed_title: "Bad".to_string(),
            watch_interval_secs: None,
        })
        .await,
        Err(ServerError::Core(_))
    ));

    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let doc = store.books_dir().join("spec.md");
    fs::write(&doc, "# Architecture\n\nShared ga-library catalog item.\n")?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Test Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    assert!(srv.base_url().starts_with("http://127.0.0.1:"));
    let addr = srv.addr();

    assert_eq!(http_req(addr, "GET", "/health", b"").await?.0, 200);
    let (desc_s, desc_b) = http_req(addr, "GET", "/describe", b"").await?;
    assert_eq!(desc_s, 200);
    let desc_val: Value = serde_json::from_str(&desc_b)?;
    let routes: Vec<&str> = desc_val["routes"]
        .as_array()
        .ok_or("missing routes array")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in [
        "GET /api/settings/openers",
        "PUT /api/settings/openers",
        "GET /v1/settings",
        "PATCH /v1/settings",
        "GET /v1/themes",
        "GET /v1/keybindings",
    ] {
        assert!(
            routes.contains(&expected),
            "/describe missing route {expected}: {routes:?}"
        );
    }
    let (sync_s, sync_b) = http_req(addr, "POST", "/api/sync", b"").await?;
    assert_eq!(sync_s, 200);
    assert!(sync_b.contains("\"registered_items\":1"));

    let (ent_s, ent_b) = http_req(addr, "GET", "/api/entries?q=Architecture", b"").await?;
    assert_eq!(ent_s, 200);
    assert!(ent_b.contains("\"matched\":1"));
    let ent_val: Value = serde_json::from_str(&ent_b)?;
    let item_id = ent_val["entries"][0]["book_id"]
        .as_str()
        .ok_or("missing book_id")?;
    let (card_s, card_b) = http_req(addr, "GET", &format!("/api/card/{item_id}"), b"").await?;
    assert_eq!(card_s, 200);
    assert!(card_b.contains("Architecture"));
    assert_eq!(
        http_req(addr, "GET", "/api/card/missing-id", b"").await?.0,
        404
    );
    assert_eq!(http_req(addr, "GET", "/api/summary", b"").await?.0, 200);

    // Per-document-type opener settings HTTP routes (`ga-reader` default + PUT update + 400 negative).
    let (op_get_s, op_get_b) = http_req(addr, "GET", "/api/settings/openers", b"").await?;
    assert_eq!(op_get_s, 200);
    assert!(op_get_b.contains("\"default_app\":\"ga-reader\""));
    let (op_put_s, op_put_b) = http_req(
        addr,
        "PUT",
        "/api/settings/openers",
        br#"{"primary_apps":{"pdf":"Preview","markdown":"Obsidian"}}"#,
    )
    .await?;
    assert_eq!(op_put_s, 200);
    assert!(op_put_b.contains("\"pdf\":\"Preview\""));
    assert!(op_put_b.contains("\"markdown\":\"Obsidian\""));
    assert_eq!(
        http_req(
            addr,
            "PUT",
            "/api/settings/openers",
            br#"{"primary_apps":{"unknown":"App"}}"#,
        )
        .await?
        .0,
        400
    );

    // Standard genesis-settings HTTP routes (/v1/settings, /v1/themes, /v1/keybindings, /invoke).
    let (v1s_s, v1s_b) = http_req(addr, "GET", "/v1/settings", b"").await?;
    assert_eq!(v1s_s, 200);
    assert!(v1s_b.contains("\"active_theme\":\"espresso-oak\""));

    let (v1p_s, v1p_b) = http_req(
        addr,
        "PATCH",
        "/v1/settings",
        br#"{"key":"appearance.dark_theme","value":"flexoki-dark"}"#,
    )
    .await?;
    assert_eq!(v1p_s, 200);
    assert!(v1p_b.contains("\"active_theme\":\"flexoki-dark\""));
    assert_eq!(
        http_req(
            addr,
            "PATCH",
            "/v1/settings",
            br#"{"key":"typography.serif_family","value":"Roboto"}"#,
        )
        .await?
        .0,
        400
    );

    let (th_s, th_b) = http_req(addr, "GET", "/v1/themes", b"").await?;
    assert_eq!(th_s, 200);
    assert!(th_b.contains("\"espresso-oak\"") && th_b.contains("\"paper-light\""));

    let (kb_s, kb_b) = http_req(addr, "GET", "/v1/keybindings", b"").await?;
    assert_eq!(kb_s, 200);
    assert!(kb_b.contains("\"palette.open\"") && kb_b.contains("\"Ctrl+K\""));

    let (inv_s, inv_b) = http_req(
        addr,
        "POST",
        "/invoke",
        br#"{"tool":"settings.set","args":{"key":"typography.font_size_pt","value":15}}"#,
    )
    .await?;
    assert_eq!(inv_s, 200);
    assert!(inv_b.contains("15.0"));
    let (inv_g_s, inv_g_b) = http_req(
        addr,
        "POST",
        "/invoke",
        br#"{"tool":"settings.get","args":{"key":"typography.font_size_pt"}}"#,
    )
    .await?;
    assert_eq!(inv_g_s, 200);
    assert!(inv_g_b.contains("15"));
    assert_eq!(
        http_req(addr, "POST", "/invoke", br#"{"tool":"themes.list"}"#)
            .await?
            .0,
        200
    );
    assert_eq!(
        http_req(addr, "POST", "/invoke", br#"{"tool":"keybindings.list"}"#)
            .await?
            .0,
        200
    );
    assert_eq!(
        http_req(addr, "POST", "/invoke", br#"{"tool":"unknown.tool"}"#)
            .await?
            .0,
        400
    );

    // Unified 40-tool /invoke parity + persistent /api/reading-bag routes.
    let bag_add_body = format!("{{\"action\":\"add\",\"item_id\":\"{item_id}\"}}");
    let (bag_put_s, bag_put_b) =
        http_req(addr, "PUT", "/api/reading-bag", bag_add_body.as_bytes()).await?;
    assert_eq!(bag_put_s, 200);
    assert!(bag_put_b.contains(item_id));
    let (bag_get_s, bag_get_b) = http_req(addr, "GET", "/api/reading-bag", b"").await?;
    assert_eq!(bag_get_s, 200);
    assert!(bag_get_b.contains("\"count\":1"));
    let (inv_ret_s, inv_ret_b) = http_req(
        addr,
        "POST",
        "/invoke",
        br#"{"tool":"retrieval.search","args":{"query":"Shared ga-library","reading_bag":"default"}}"#,
    )
    .await?;
    assert_eq!(inv_ret_s, 200);
    assert!(inv_ret_b.contains(item_id));
    let (inv_pack_s, inv_pack_b) = http_req(
        addr,
        "POST",
        "/invoke",
        br#"{"tool":"reading_bag.context_pack","args":{"query":"Shared","budget_chars":1000}}"#,
    )
    .await?;
    assert_eq!(inv_pack_s, 200);
    assert!(inv_pack_b.contains("markdown"));

    // Agent retrieval HTTP routes: stats, retrieve, pages, page, cas, graph, embeddings.
    let (st_s, st_b) = http_req(addr, "GET", "/api/retrieval/stats", b"").await?;
    assert_eq!(st_s, 200);
    assert!(st_b.contains("\"cas_documents\":1"));

    let (ret_s, ret_b) = http_req(
        addr,
        "POST",
        "/api/retrieve",
        br#"{"query":"Shared ga-library catalog","limit":5}"#,
    )
    .await?;
    assert_eq!(ret_s, 200);
    let ret_val: Value = serde_json::from_str(&ret_b)?;
    let page_uri = ret_val["hits"][0]["page_uri"]
        .as_str()
        .ok_or("missing page_uri")?;

    let (pages_s, pages_b) = http_req(addr, "GET", &format!("/api/pages/{item_id}"), b"").await?;
    assert_eq!(pages_s, 200);
    assert!(pages_b.contains("\"count\":1"));

    let (page_s, page_b) = http_req(addr, "GET", &format!("/api/page?uri={page_uri}"), b"").await?;
    assert_eq!(page_s, 200);
    assert!(page_b.contains("Shared ga-library catalog item."));

    let (cas_s, cas_b) = http_req(addr, "GET", &format!("/api/cas/{item_id}"), b"").await?;
    assert_eq!(cas_s, 200);
    assert!(cas_b.contains("\"state\":\"verified\""));

    let (gr_s, gr_b) = http_req(addr, "GET", &format!("/api/graph/{item_id}?depth=2"), b"").await?;
    assert_eq!(gr_s, 200);
    assert!(gr_b.contains("neighbors"));

    let emb_body = format!(
        "{{\"item_id\":\"{item_id}\",\"page_uri\":\"{page_uri}\",\"model\":\"http-3d\",\"vector\":[0.8,0.6,0.0]}}"
    );
    let (emb_s, emb_b) = http_req(addr, "POST", "/api/embeddings", emb_body.as_bytes()).await?;
    assert_eq!(emb_s, 200);
    assert!(emb_b.contains("source_cas_blake3"));

    let (vec_s, vec_b) = http_req(
        addr,
        "POST",
        "/api/retrieve",
        br#"{"mode":"vector","query_vector":[0.8,0.6,0.0],"limit":3}"#,
    )
    .await?;
    assert_eq!(vec_s, 200);
    assert!(vec_b.contains(item_id));

    // Negative HTTP retrieval witnesses (400 / 404).
    assert_eq!(
        http_req(addr, "POST", "/api/retrieve", b"{bad").await?.0,
        400
    );
    assert_eq!(
        http_req(addr, "GET", "/api/pages/missing", b"").await?.0,
        404
    );
    assert_eq!(http_req(addr, "GET", "/api/cas/missing", b"").await?.0, 404);
    assert_eq!(
        http_req(addr, "GET", "/api/graph/missing", b"").await?.0,
        404
    );
    assert_eq!(
        http_req(addr, "POST", "/api/embeddings", b"{bad").await?.0,
        400
    );

    let (ann_post_s, ann_post_b) = http_req(
        addr,
        "POST",
        "/api/annotations",
        format!(
            r#"{{"item_id":"{item_id}","kind":"highlight","quote":"HTTP highlight","note":"Server witness","tags":["http"]}}"#
        )
        .as_bytes(),
    )
    .await?;
    assert_eq!(ann_post_s, 200);
    let ann_json: Value = serde_json::from_str(&ann_post_b)?;
    let ann_id = ann_json["annotation"]["annotation_id"]
        .as_str()
        .ok_or("missing annotation_id")?;
    let (ann_get_s, ann_get_b) = http_req(addr, "GET", "/api/annotations?tag=http", b"").await?;
    assert_eq!(ann_get_s, 200);
    assert!(ann_get_b.contains(ann_id));
    let (ann_del_s, _) =
        http_req(addr, "DELETE", &format!("/api/annotations/{ann_id}"), b"").await?;
    assert_eq!(ann_del_s, 200);

    let (opds_s, opds_xml) = http_req(addr, "GET", "/opds", b"").await?;
    assert_eq!(opds_s, 200);
    assert_eq!(parse_opds_catalog_xml(&opds_xml)?.len(), 1);

    let ks_payload =
        br#"{"document":"d1","progress":"p1","percentage":0.25,"device":"mac","device_id":"m1"}"#;
    assert_eq!(
        http_req(addr, "PUT", "/syncs/progress", ks_payload)
            .await?
            .0,
        200
    );
    assert_eq!(
        http_req(addr, "GET", "/syncs/progress/d1", b"").await?.0,
        200
    );
    assert_eq!(
        http_req(addr, "GET", "/syncs/progress/missing", b"")
            .await?
            .0,
        404
    );

    // PATCH & DELETE /api/entries/{id} E2E + negative 400 / 404 witnesses.
    let (patch_s, patch_b) = http_req(
        addr,
        "PATCH",
        &format!("/api/entries/{item_id}"),
        br#"{"title":"Architecture v2","authors":["Tempext"],"lc_section":"T","favorite":true,"add_tags":["curated"]}"#,
    )
    .await?;
    assert_eq!(patch_s, 200);
    assert!(patch_b.contains("\"title\":\"Architecture v2\""));
    assert!(patch_b.contains("\"curated\""));
    assert_eq!(
        http_req(
            addr,
            "PATCH",
            "/api/entries/missing-id",
            br#"{"title":"x"}"#
        )
        .await?
        .0,
        404
    );
    assert_eq!(
        http_req(
            addr,
            "PATCH",
            &format!("/api/entries/{item_id}"),
            br#"{"title":"   "}"#,
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        http_req(addr, "PATCH", &format!("/api/entries/{item_id}"), b"{bad")
            .await?
            .0,
        400
    );

    let (del_s, del_b) = http_req(addr, "DELETE", &format!("/api/entries/{item_id}"), b"").await?;
    assert_eq!(del_s, 200);
    assert!(del_b.contains("\"removed\":true"));
    assert!(doc.is_file());
    assert_eq!(
        http_req(addr, "DELETE", &format!("/api/entries/{item_id}"), b"")
            .await?
            .0,
        404
    );

    srv.shutdown().await;
    Ok(())
}

async fn http_get_raw(addr: SocketAddr, path: &str) -> Result<(u16, String, Vec<u8>), TestError> {
    let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)).await??;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await?;
    s.flush().await?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("missing HTTP header separator")?;
    let head = String::from_utf8(raw[..split].to_vec())?;
    let body = raw[split + 4..].to_vec();
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .ok_or("missing status code")?
        .parse()?;
    Ok((status, head.to_ascii_lowercase(), body))
}

#[tokio::test]
async fn library_server_serves_cover_bytes_backfills_and_links_opds() -> Result<(), TestError> {
    use std::io::Write;

    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 7, 7,
    ];
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path().join("lib"))?;
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("ComicInfo.xml", opts)?;
        zw.write_all(b"<ComicInfo/>")?;
        zw.start_file("p001.png", opts)?;
        zw.write_all(PNG)?;
        zw.finish()?;
    }
    let cbz = dir.path().join("issue-1.cbz");
    fs::write(&cbz, cursor.into_inner())?;
    let md = dir.path().join("plain.md");
    fs::write(&md, "# Plain\n\nNo cover.\n")?;
    let cbz_id = store.register_file(&cbz, None, None)?.book_id;
    let md_id = store.register_file(&md, None, None)?.book_id;
    fs::remove_dir_all(store.covers_dir())?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().join("lib"),
        feed_title: "Cover Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    let addr = srv.addr();

    let (opds_before_s, opds_before) = http_req(addr, "GET", "/opds", b"").await?;
    assert_eq!(opds_before_s, 200);
    assert!(!opds_before.contains("opds-spec.org/image"));

    let (sync_s, sync_b) = http_req(addr, "POST", "/api/sync", b"").await?;
    assert_eq!(sync_s, 200);
    assert!(sync_b.contains("\"covers_cached\":1"));

    let (cov_s, cov_head, cov_body) =
        http_get_raw(addr, &format!("/api/covers/{}", cbz_id.as_str())).await?;
    assert_eq!(cov_s, 200);
    assert!(cov_head.contains("content-type: image/png"));
    assert!(cov_head.contains("immutable"));
    assert_eq!(cov_body, PNG);

    let (opds_s, opds_xml) = http_req(addr, "GET", "/opds", b"").await?;
    assert_eq!(opds_s, 200);
    assert!(opds_xml.contains("rel=\"http://opds-spec.org/image\""));
    assert!(opds_xml.contains(&format!("/api/covers/{}", cbz_id.as_str())));
    assert_eq!(parse_opds_catalog_xml(&opds_xml)?.len(), 2);

    let (md_s, _, md_body) = http_get_raw(addr, &format!("/api/covers/{}", md_id.as_str())).await?;
    assert_eq!(md_s, 404);
    assert!(String::from_utf8(md_body)?.contains("no embedded cover"));
    assert_eq!(http_get_raw(addr, "/api/covers/missing-id").await?.0, 404);

    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_watch_task_auto_ingests_new_documents() -> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Watch Library".to_string(),
        watch_interval_secs: Some(1),
    })
    .await?;
    let addr = srv.addr();
    let store = LibraryStore::open(dir.path())?;
    let (_, before) = http_req(addr, "GET", "/api/entries?q=Watched", b"").await?;
    assert!(before.contains("\"matched\":0"));

    fs::write(
        store.books_dir().join("watched-drop.md"),
        "# Watched Drop\n\nArrived while the server was running.\n",
    )?;
    let mut ingested = false;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body) = http_req(addr, "GET", "/api/entries?q=Watched", b"").await?;
        if status == 200 && body.contains("\"matched\":1") {
            ingested = true;
            break;
        }
    }
    assert!(
        ingested,
        "watch task did not ingest the dropped document within 10s"
    );
    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_serializes_concurrent_watch_and_http_mutations() -> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let seed_path = store.books_dir().join("seed-doc.md");
    fs::write(&seed_path, "# Seed Doc\n\nBaseline catalog item.\n")?;
    let seed = store.register_file(&seed_path, Some("Seed Doc"), Some("Tempext"))?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Concurrent Library".to_string(),
        watch_interval_secs: Some(1),
    })
    .await?;
    let addr = srv.addr();
    let seed_id = seed.book_id.as_str().to_string();

    // Drop additional files so the background watch task writes library.json while HTTP clients mutate it.
    let drop_count = 6usize;
    for idx in 0..drop_count {
        fs::write(
            store.books_dir().join(format!("watch-drop-{idx}.md")),
            format!("# Watch Drop {idx}\n\nArrived concurrently {idx}.\n"),
        )?;
    }

    let mut tasks = Vec::new();
    for idx in 0..8usize {
        let id = seed_id.clone();
        tasks.push(tokio::spawn(async move {
            let patch_body = format!(r#"{{"add_tags":["http-tag-{idx}"]}}"#);
            let (ps, pb) = http_req(
                addr,
                "PATCH",
                &format!("/api/entries/{id}"),
                patch_body.as_bytes(),
            )
            .await?;
            if ps != 200 {
                return Err(TestError(format!("PATCH {idx} failed ({ps}): {pb}")));
            }

            let ann_body =
                format!(r#"{{"item_id":"{id}","kind":"note","note":"http-note-{idx}"}}"#);
            let (as_, ab) = http_req(addr, "POST", "/api/annotations", ann_body.as_bytes()).await?;
            if as_ != 200 {
                return Err(TestError(format!(
                    "POST annotation {idx} failed ({as_}): {ab}"
                )));
            }

            let bag_body = format!(r#"{{"action":"add","name":"bag-{idx}","item_id":"{id}"}}"#);
            let (bs, bb) = http_req(addr, "PUT", "/api/reading-bag", bag_body.as_bytes()).await?;
            if bs != 200 {
                return Err(TestError(format!(
                    "PUT reading-bag {idx} failed ({bs}): {bb}"
                )));
            }
            Ok::<(), TestError>(())
        }));
    }

    for task in tasks {
        task.await.map_err(|e| TestError(e.to_string()))??;
    }

    // Wait for watch task to ingest all dropped files.
    let expected_entries = 1 + drop_count;
    let mut all_ingested = false;
    for _ in 0..40 {
        let entries = store.list_entries()?;
        if entries.len() >= expected_entries {
            all_ingested = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        all_ingested,
        "watch task did not finish ingesting dropped files"
    );

    let entries = store.list_entries()?;
    assert_eq!(entries.len(), expected_entries);
    let refreshed = entries
        .iter()
        .find(|e| e.book_id == seed.book_id)
        .ok_or("seed entry missing")?;
    for idx in 0..8usize {
        let tag = format!("http-tag-{idx}");
        assert!(
            refreshed.tags.contains(&tag),
            "lost tag {tag} during concurrent writes"
        );
    }
    let annotations = store.list_annotations(&Default::default())?;
    assert_eq!(annotations.len(), 8);
    for idx in 0..8usize {
        let bag = store.load_reading_bag(Some(&format!("bag-{idx}")))?;
        assert_eq!(bag.item_ids, vec![seed_id.clone()]);
    }

    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_sync_retires_stale_row_when_file_changes_between_syncs()
-> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let doc = store.books_dir().join("living-note.md");
    fs::write(&doc, "# Living Note\n\nInitial version one.\n")?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Sync Retire Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    let addr = srv.addr();

    let (s1, b1) = http_req(addr, "POST", "/api/sync", b"").await?;
    assert_eq!(s1, 200);
    assert!(b1.contains("\"registered_items\":1"));
    let first_entries = store.list_entries()?;
    assert_eq!(first_entries.len(), 1);
    let first_id = first_entries[0].book_id.clone();

    fs::write(
        &doc,
        "# Living Note\n\nUpdated version two with new hash.\n",
    )?;
    let (s2, b2) = http_req(addr, "POST", "/api/sync", b"").await?;
    assert_eq!(s2, 200);
    assert!(b2.contains("\"registered_items\":1"));
    assert!(b2.contains("\"entries_retired\":1"));

    let second_entries = store.list_entries()?;
    assert_eq!(second_entries.len(), 1);
    assert_ne!(second_entries[0].book_id, first_id);

    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_sync_reports_errors_instead_of_swallowing() -> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let bad_okf = dir.path().join("broken-okf");
    fs::create_dir_all(&bad_okf)?;
    fs::write(bad_okf.join("okf-base.yaml"), [0xFF_u8, 0xFE_u8, 0x00_u8])?;
    store.register_okf_bundle(&bad_okf, None)?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Sync Error Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    let addr = srv.addr();

    let (status, body) = http_req(addr, "POST", "/api/sync", b"").await?;
    assert_eq!(status, 200);
    let val: Value = serde_json::from_str(&body)?;
    assert!(
        val["error_count"].as_u64().unwrap_or(0) >= 1,
        "expected error_count >= 1, got {body}"
    );
    assert!(
        !val["errors"].as_array().is_none_or(Vec::is_empty),
        "expected non-empty errors array, got {body}"
    );

    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_retrieval_cache_offloads_and_reloads_external_updates()
-> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let first = store.books_dir().join("first.md");
    fs::write(&first, "# First Volume\n\nAlpha topology notes.\n")?;
    let first_entry = store.register_file(&first, None, None)?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Cached Retrieval Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    let addr = srv.addr();

    // 1. Cold open populates the server cache off the async worker pool.
    let (s1, b1) = http_req(addr, "GET", "/api/retrieval/stats", b"").await?;
    assert_eq!(s1, 200);
    let v1: Value = serde_json::from_str(&b1)?;
    assert_eq!(v1["cas_documents"].as_u64(), Some(1));
    assert_eq!(v1["vector_records"].as_u64(), Some(0));

    // 2. Adding a second document is picked up incrementally by the warm cached engine.
    let second = store.books_dir().join("second.md");
    fs::write(&second, "# Second Volume\n\nBeta harmonic analysis.\n")?;
    let _ = store.register_file(&second, None, None)?;
    let (s2, b2) = http_req(
        addr,
        "POST",
        "/api/retrieve",
        br#"{"query":"harmonic analysis","limit":5}"#,
    )
    .await?;
    assert_eq!(s2, 200);
    assert!(b2.contains("Second Volume"));

    // 3. Out-of-band embedding write on disk invalidates the vectors stamp and reloads cleanly.
    let mut external = ga_library_core::RetrievalEngine::open_synced(&store)?;
    let _ = external.upsert_custom_embedding(
        first_entry.book_id.as_str(),
        None,
        "external-embed-v1",
        ga_library_core::VectorMetric::Cosine,
        None,
        vec![0.25, 0.5, 0.75, 1.0],
    )?;
    let (s3, b3) = http_req(addr, "GET", "/api/retrieval/stats", b"").await?;
    assert_eq!(s3, 200);
    let v3: Value = serde_json::from_str(&b3)?;
    assert_eq!(v3["cas_documents"].as_u64(), Some(2));
    assert_eq!(v3["vector_records"].as_u64(), Some(1));

    srv.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn library_server_honors_api_bind_validation_and_bearer_token_env() -> Result<(), TestError> {
    assert_eq!(
        resolve_api_bind_ip(&Api::default())?.0,
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    );
    assert_eq!(
        resolve_api_bind_ip(&Api {
            bind: "::1".to_string(),
            port: 0,
            token_env: String::new(),
        })?
        .0,
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    );
    assert!(matches!(
        resolve_api_bind_ip(&Api {
            bind: "not-an-ip".to_string(),
            port: 0,
            token_env: String::new(),
        }),
        Err(ServerError::Transport(_))
    ));
    assert!(matches!(
        resolve_api_bind_ip(&Api {
            bind: "0.0.0.0".to_string(),
            port: 0,
            token_env: String::new(),
        }),
        Err(ServerError::Transport(_))
    ));
    assert!(!bearer_matches(None, Some("secret")));
    assert!(!bearer_matches(Some("Bearer wrong"), Some("secret")));
    assert!(bearer_matches(Some("Bearer secret"), Some("secret")));

    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path())?;
    let mut cfg = store.load_app_settings()?;
    // Use Cargo-injected CARGO_PKG_NAME env var so test runs safely with zero unsafe env mutation.
    cfg.api.token_env = "CARGO_PKG_NAME".to_string();
    store.save_app_settings(&cfg)?;
    let expected_token = std::env::var("CARGO_PKG_NAME")?;

    let srv = RunningLibraryServer::start(LibraryServerConfig {
        port: 0,
        library_root: dir.path().to_path_buf(),
        feed_title: "Auth Library".to_string(),
        watch_interval_secs: None,
    })
    .await?;
    let addr = srv.addr();

    // /health remains open; protected routes fail closed with 401 without matching Bearer token.
    assert_eq!(http_req(addr, "GET", "/health", b"").await?.0, 200);
    assert_eq!(http_req(addr, "GET", "/api/summary", b"").await?.0, 401);

    let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)).await??;
    let authed_req = format!(
        "GET /api/summary HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {expected_token}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(authed_req.as_bytes()).await?;
    s.flush().await?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await?;
    let resp = String::from_utf8(raw)?;
    assert!(
        resp.starts_with("HTTP/1.1 200"),
        "expected 200 with valid Bearer token, got {resp}"
    );

    srv.shutdown().await;

    // Direct negative-path witnesses for prepare_server_start.
    let bad_bind_dir = tempfile::tempdir()?;
    let bad_store = LibraryStore::open(bad_bind_dir.path())?;
    let mut bad_cfg = bad_store.load_app_settings()?;
    bad_cfg.api.bind = "0.0.0.0".to_string();
    bad_store.save_app_settings(&bad_cfg)?;
    assert!(matches!(
        prepare_server_start(LibraryServerConfig {
            port: 0,
            library_root: bad_bind_dir.path().to_path_buf(),
            feed_title: "Bad Bind".to_string(),
            watch_interval_secs: None,
        }),
        Err(ServerError::Transport(_))
    ));
    let blocker_file = bad_bind_dir.path().join("not-a-dir");
    fs::write(&blocker_file, b"file")?;
    assert!(matches!(
        prepare_server_start(LibraryServerConfig {
            port: 0,
            library_root: blocker_file,
            feed_title: "Bad Root".to_string(),
            watch_interval_secs: None,
        }),
        Err(ServerError::Core(_))
    ));
    Ok(())
}
