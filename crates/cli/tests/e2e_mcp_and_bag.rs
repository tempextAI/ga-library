//! End-to-end tests for native stdio MCP (`ga-library mcp`), persistent Reading Bags
//! (`ga-library bag`), PDF body page indexing, and L5 local embedding providers
//! (`ga-library embed run --endpoint` and `--command`).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ga_library_core::scan_okf_bundle;
use serde_json::{Value, json};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_ga-library")
}

fn run_json(home: &Path, args: &[&str]) -> Result<Value, Box<dyn std::error::Error>> {
    let out = Command::new(bin())
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args(args)
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(
            format!("ga-library {args:?} failed:\nstdout={stdout}\nstderr={stderr}").into(),
        );
    }
    Ok(serde_json::from_str(&stdout)?)
}

fn build_flatedecode_pdf(body_line: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let stream_plain = format!("BT /F1 12 Tf 72 720 Td ({body_line}) Tj ET");
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(stream_plain.as_bytes())?;
    let flate = enc.finish()?;
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.7\n1 0 obj\n<< /Filter /FlateDecode /Length ");
    pdf.extend_from_slice(flate.len().to_string().as_bytes());
    pdf.extend_from_slice(b" >>\nstream\n");
    pdf.extend_from_slice(&flate);
    pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    Ok(pdf)
}

#[test]
fn mcp_stdio_pdf_indexing_reading_bag_and_local_embedders_e2e()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");

    let pdf_path = tmp.path().join("architecture.pdf");
    fs::write(
        &pdf_path,
        build_flatedecode_pdf("Quantum Lattice Provenance Consensus")?,
    )?;
    let md_path = tmp.path().join("garden.md");
    fs::write(
        &md_path,
        "# Botanical Pruning\n\nLate winter apple tree pruning boosts spring bloom.\n",
    )?;

    let reg_pdf = run_json(
        &home,
        &[
            "register",
            &pdf_path.display().to_string(),
            "--title",
            "Blank Cover Specification",
            "--author",
            "Tempext Labs",
            "--lc",
            "T",
        ],
    )?;
    let pdf_id = reg_pdf["payload"]["book_id"]
        .as_str()
        .ok_or("missing pdf book_id")?
        .to_string();

    let _reg_md = run_json(
        &home,
        &[
            "register",
            &md_path.display().to_string(),
            "--title",
            "Orchard Manual",
            "--author",
            "Botanist",
            "--lc",
            "A",
        ],
    )?;

    // 1. Verify FlateDecode PDF body text (absent from title!) is indexed into page:// and retrieved.
    let pdf_hit = run_json(&home, &["retrieve", "Quantum Lattice Consensus"])?;
    assert_eq!(pdf_hit["payload"]["hits"].as_array().map(Vec::len), Some(1));
    assert_eq!(pdf_hit["payload"]["hits"][0]["item_id"], pdf_id);
    let pdf_page_uri = pdf_hit["payload"]["hits"][0]["page_uri"]
        .as_str()
        .ok_or("missing pdf page_uri")?
        .to_string();

    // 2. Verify CLI persistent Reading Bag + provenance-linked Highlights/Annotations workflow.
    verify_bag_cli_and_exports(&home, tmp.path(), &pdf_id, &pdf_page_uri)?;

    // 3. Spawn real `ga-library mcp` binary over stdio and exercise JSON-RPC 2.0 lifecycle.
    verify_mcp_stdio_session(&home, &pdf_id, &pdf_page_uri)?;

    // 4-6. Verify loopback HTTP + fail-closed remote guard + CommandEmbeddingProvider.
    verify_local_embedder_providers(&home, &pdf_id)?;
    Ok(())
}

fn verify_bag_cli_and_exports(
    home: &Path,
    tmp_dir: &Path,
    pdf_id: &str,
    pdf_page_uri: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let bag_add = run_json(home, &["bag", "add", pdf_id])?;
    assert_eq!(
        bag_add["payload"]["bag"]["item_ids"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let note_add = run_json(
        home,
        &[
            "note",
            "add",
            pdf_id,
            "--kind",
            "highlight",
            "--color",
            "amber",
            "--page-uri",
            pdf_page_uri,
            "--quote",
            "Quantum Lattice Provenance Consensus",
            "--note",
            "Verify deterministic consensus anchor.",
            "--tag",
            "consensus",
        ],
    )?;
    let note_id = note_add["payload"]["annotation"]["annotation_id"]
        .as_str()
        .ok_or("missing annotation_id")?
        .to_string();
    let note_list = run_json(
        home,
        &["note", "list", "--bag", "default", "--tag", "consensus"],
    )?;
    assert_eq!(note_list["payload"]["count"], 1);
    assert_eq!(
        note_list["payload"]["annotations"][0]["annotation_id"],
        note_id
    );
    let bag_show = run_json(home, &["bag", "show"])?;
    assert_eq!(bag_show["payload"]["count"], 1);
    let bag_list = run_json(home, &["bag", "list"])?;
    assert!(bag_list["payload"]["count"].as_u64().unwrap_or(0) >= 1);

    let scoped_miss = run_json(
        home,
        &["retrieve", "apple tree pruning", "--bag", "default"],
    )?;
    assert_eq!(
        scoped_miss["payload"]["hits"].as_array().map(Vec::len),
        Some(0)
    );

    let pack_md = tmp_dir.join("pack.md");
    let bag_pack = run_json(
        home,
        &[
            "bag",
            "context-pack",
            "--query",
            "Quantum Lattice",
            "--budget-chars",
            "2000",
            "--out-md",
            &pack_md.display().to_string(),
        ],
    )?;
    assert_eq!(
        bag_pack["payload"]["pack"]["sources"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let pack_text = fs::read_to_string(&pack_md)?;
    assert!(pack_text.contains("Quantum Lattice Provenance Consensus"));
    assert!(pack_text.contains("Verify deterministic consensus anchor."));

    let okf_out = tmp_dir.join("bag-okf");
    let bag_okf = run_json(home, &["bag", "export-okf", &okf_out.display().to_string()])?;
    assert_eq!(bag_okf["payload"]["concepts_written"], 1);
    let okf_scan = scan_okf_bundle(&okf_out)?;
    assert_eq!(okf_scan.concepts.len(), 1);

    let obs_out = tmp_dir.join("bag-obs");
    let bag_obs = run_json(
        home,
        &["bag", "export-obsidian", &obs_out.display().to_string()],
    )?;
    assert_eq!(bag_obs["payload"]["notes_written"], 1);

    let osm_out = tmp_dir.join("bag-osm");
    let bag_osm = run_json(home, &["bag", "export-osm", &osm_out.display().to_string()])?;
    // 1 document KO + 1 annotation KO linked by urn:genesis:rel:annotates.
    assert_eq!(bag_osm["payload"]["node_count"], 2);
    assert_eq!(bag_osm["payload"]["edge_count"], 1);
    Ok(())
}

fn send_rpc(
    mcp_in: &mut std::process::ChildStdin,
    reader: &mut BufReader<std::process::ChildStdout>,
    req: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    writeln!(mcp_in, "{req}")?;
    mcp_in.flush()?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

#[cfg(unix)]
fn verify_mcp_osm_query_parity(
    mcp_in: &mut std::process::ChildStdin,
    reader: &mut BufReader<std::process::ChildStdout>,
    osm_store: &Path,
    mock_osm: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let sp = osm_store.display().to_string();
    let bin_path = mock_osm.display().to_string();
    let osm_sync = send_rpc(
        mcp_in,
        reader,
        json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "tools/call",
            "params": {
                "name": "osm.sync",
                "arguments": { "store_path": sp, "binary_path": bin_path }
            }
        }),
    )?;
    assert_eq!(osm_sync["result"]["isError"], false);
    assert!(
        osm_sync["result"]["structuredContent"]["report"]["stdout"]
            .as_str()
            .ok_or("missing osm.sync stdout")?
            .contains("loaded 2 KOs")
    );

    let osm_search = send_rpc(
        mcp_in,
        reader,
        json!({
            "jsonrpc": "2.0",
            "id": 18,
            "method": "tools/call",
            "params": {
                "name": "osm.search",
                "arguments": {
                    "store_path": sp,
                    "query": "MCP Added",
                    "limit": 5,
                    "binary_path": bin_path
                }
            }
        }),
    )?;
    assert_eq!(osm_search["result"]["isError"], false);
    assert!(
        osm_search["result"]["structuredContent"]["stdout"]
            .as_str()
            .ok_or("missing osm.search stdout")?
            .contains("MCP Added Essay")
    );

    let osm_sparql = send_rpc(
        mcp_in,
        reader,
        json!({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "tools/call",
            "params": {
                "name": "osm.sparql",
                "arguments": {
                    "store_path": sp,
                    "query": "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5",
                    "binary_path": bin_path
                }
            }
        }),
    )?;
    assert_eq!(osm_sparql["result"]["isError"], false);
    assert!(
        osm_sparql["result"]["structuredContent"]["stdout"]
            .as_str()
            .ok_or("missing osm.sparql stdout")?
            .contains("mcp-e2e")
    );

    let osm_doctor = send_rpc(
        mcp_in,
        reader,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "osm.doctor",
                "arguments": { "store_path": sp, "binary_path": bin_path }
            }
        }),
    )?;
    assert_eq!(osm_doctor["result"]["isError"], false);
    assert_eq!(
        osm_doctor["result"]["structuredContent"]["report"]["status"],
        "ok"
    );
    Ok(())
}

fn verify_mcp_stdio_session(
    home: &Path,
    pdf_id: &str,
    pdf_page_uri: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut mcp = Command::new(bin())
        .arg("--home")
        .arg(home)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut mcp_in = mcp.stdin.take().ok_or("missing mcp stdin")?;
    let mcp_out = mcp.stdout.take().ok_or("missing mcp stdout")?;
    let mut reader = BufReader::new(mcp_out);

    let init = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        }),
    )?;
    assert_eq!(init["result"]["serverInfo"]["name"], "ga-library");
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");

    writeln!(
        mcp_in,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )?;
    mcp_in.flush()?;

    let ping = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    )?;
    assert!(ping["result"].is_object());

    let tools_list = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )?;
    assert_eq!(
        tools_list["result"]["tools"].as_array().map(Vec::len),
        Some(40)
    );

    // Exercise catalog.add and catalog.sync over live stdio JSON-RPC MCP.
    let scratch = tempfile::tempdir()?;
    let mcp_doc = home.join("mcp_added.md");
    fs::write(
        &mcp_doc,
        "# MCP Added Essay\n\nDirect agent catalog ingestion via JSON-RPC.\n",
    )?;
    let mcp_add = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "catalog.add",
                "arguments": {
                    "path": mcp_doc.display().to_string(),
                    "title": "MCP Added Essay",
                    "author": "Tempext",
                    "tags": ["mcp-e2e"]
                }
            }
        }),
    )?;
    assert_eq!(mcp_add["result"]["isError"], false);
    let added_id = mcp_add["result"]["structuredContent"]["entry"]["book_id"]
        .as_str()
        .ok_or("missing added book_id")?
        .to_string();

    let mcp_sync = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "catalog.sync", "arguments": {} }
        }),
    )?;
    assert_eq!(mcp_sync["result"]["isError"], false);

    // Exercise catalog.update and catalog.remove over live stdio JSON-RPC MCP.
    let mcp_upd = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "catalog.update",
                "arguments": {
                    "item_id": added_id,
                    "title": "MCP Added Essay v2",
                    "favorite": true,
                    "add_tags": ["mcp-updated"]
                }
            }
        }),
    )?;
    assert_eq!(mcp_upd["result"]["isError"], false);
    assert_eq!(
        mcp_upd["result"]["structuredContent"]["entry"]["title"],
        "MCP Added Essay v2"
    );

    let ephemeral_doc = scratch.path().join("mcp_ephemeral.md");
    fs::write(
        &ephemeral_doc,
        "# Ephemeral\n\nTemporary MCP catalog item.\n",
    )?;
    let eph_add = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "catalog.add",
                "arguments": { "path": ephemeral_doc.display().to_string() }
            }
        }),
    )?;
    assert_eq!(eph_add["result"]["isError"], false);
    let eph_id = eph_add["result"]["structuredContent"]["entry"]["book_id"]
        .as_str()
        .ok_or("missing ephemeral book_id")?
        .to_string();
    let eph_rm = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "catalog.remove",
                "arguments": { "item_id": eph_id }
            }
        }),
    )?;
    assert_eq!(eph_rm["result"]["isError"], false);
    assert_eq!(
        eph_rm["result"]["structuredContent"]["report"]["removed"],
        true
    );
    assert!(ephemeral_doc.is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mock_osm = scratch.path().join("mock-mcp-osm");
        fs::write(
            &mock_osm,
            r#"#!/bin/sh
store=""
if [ "$1" = "--path" ]; then store="$2"; shift 2; fi
cmd="$1"; shift
case "$cmd" in
  init) mkdir -p "$store"; printf 'ok\n' ;;
  index-pages)
    doc="doc"
    while [ $# -gt 0 ]; do
      if [ "$1" = "--document-id" ]; then doc="$2"; shift 2; else shift; fi
    done
    cat >/dev/null
    printf '{"document_id":"%s","partition_id":65536,"pages":[{"object_id":65537,"page_number":1,"page_uri":"page://%s/p1","start_offset":0,"end_offset":40}]}\n' "$doc" "$doc"
    ;;
  list-pages) printf 'Pages in partition 0x10000 (1):\n  ID: 65537\n' ;;
  get-page) printf 'page_uri=%s\n---\nDirect agent catalog ingestion\n' "$1" ;;
  okf-import) printf '{"partition_id":65536,"bundle_id":"urn:genesis:okf:bundle:mcp-e2e","profile":"0.2","bundle_object_id":65538,"receipt_object_id":65539,"concepts_imported":2,"assets_imported":1,"text_indexed":2,"graph_edges_added":3,"warnings":[]}\n' ;;
  bundle-load) printf 'loaded 2 KOs into partition 0x10000\n' ;;
  search) printf 'hit object=65537 score=3.7 title=MCP Added Essay\n' ;;
  sparql) printf '[{"s":"urn:genesis:ko:book:1","p":"urn:genesis:rel:tagged","o":"mcp-e2e"}]\n' ;;
  doctor) printf '{"status":"ok","summary":{"finding_count":0,"ready_for_normal_use":true},"findings":[]}\n' ;;
  *) exit 1 ;;
esac
"#,
        )?;
        let mut perms = fs::metadata(&mock_osm)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_osm, perms)?;
        let osm_store = scratch.path().join("mcp-osm-store");
        let osm_idx = send_rpc(
            &mut mcp_in,
            &mut reader,
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "osm.index_pages",
                    "arguments": {
                        "store_path": osm_store.display().to_string(),
                        "item_id": added_id,
                        "binary_path": mock_osm.display().to_string()
                    }
                }
            }),
        )?;
        assert_eq!(osm_idx["result"]["isError"], false);
        assert_eq!(
            osm_idx["result"]["structuredContent"]["report"]["pages_indexed"],
            1
        );

        let osm_imp = send_rpc(
            &mut mcp_in,
            &mut reader,
            json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": {
                    "name": "osm.okf_import",
                    "arguments": {
                        "store_path": osm_store.display().to_string(),
                        "binary_path": mock_osm.display().to_string()
                    }
                }
            }),
        )?;
        assert_eq!(osm_imp["result"]["isError"], false);
        assert_eq!(
            osm_imp["result"]["structuredContent"]["report"]["profile"],
            "0.2"
        );
        verify_mcp_osm_query_parity(&mut mcp_in, &mut reader, &osm_store, &mock_osm)?;
    }

    let mcp_search = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "retrieval.search",
                "arguments": { "query": "Quantum Lattice", "reading_bag": "default" }
            }
        }),
    )?;
    assert_eq!(mcp_search["result"]["isError"], false);
    assert_eq!(
        mcp_search["result"]["structuredContent"]["response"]["hits"][0]["item_id"],
        pdf_id
    );

    let res_list = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/list" }),
    )?;
    let resources = res_list["result"]["resources"]
        .as_array()
        .ok_or("missing resources array")?;
    assert!(
        resources
            .iter()
            .any(|r| r["uri"] == "ga-library://reading-bag/default")
    );
    assert!(
        resources
            .iter()
            .any(|r| r["uri"] == "ga-library://annotations/all")
    );
    assert!(resources.iter().any(|r| r["uri"] == pdf_page_uri));

    let res_ann = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "resources/read",
            "params": { "uri": "ga-library://annotations/all" }
        }),
    )?;
    assert!(
        res_ann["result"]["contents"][0]["text"]
            .as_str()
            .ok_or("missing annotations resource text")?
            .contains("Verify deterministic consensus anchor.")
    );

    let res_page = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "resources/read",
            "params": { "uri": pdf_page_uri }
        }),
    )?;
    assert!(
        res_page["result"]["contents"][0]["text"]
            .as_str()
            .ok_or("missing resource text")?
            .contains("Quantum Lattice Provenance Consensus")
    );

    let unknown_method = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "nope/method" }),
    )?;
    assert_eq!(unknown_method["error"]["code"], -32601);

    let unknown_tool = send_rpc(
        &mut mcp_in,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "nonexistent.tool", "arguments": {} }
        }),
    )?;
    assert_eq!(unknown_tool["result"]["isError"], true);

    drop(mcp_in);
    let status = mcp.wait()?;
    assert!(status.success());
    Ok(())
}

fn read_mock_http_json(stream: &mut std::net::TcpStream) -> Value {
    const MAX_HTTP_READ_CHUNKS: usize = 64;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    for _ in 0..MAX_HTTP_READ_CHUNKS {
        let Ok(n) = stream.read(&mut chunk) else {
            break;
        };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&raw[..pos]);
            for line in head.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && raw.len() >= end + content_len
        {
            break;
        }
    }
    let body_slice = header_end.map_or(&[][..], |end| &raw[end..raw.len().min(end + content_len)]);
    serde_json::from_slice(body_slice).unwrap_or_else(|_| json!({}))
}

fn verify_local_embedder_providers(
    home: &Path,
    pdf_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let srv = thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let parsed = read_mock_http_json(&mut stream);
            let inputs = parsed["input"].as_array().cloned().unwrap_or_default();
            let embeddings: Vec<Vec<f32>> = inputs
                .iter()
                .map(|item| {
                    let s = item.as_str().unwrap_or("").to_ascii_lowercase();
                    if s.contains("quantum") || s.contains("lattice") {
                        vec![1.0, 0.0, 0.0]
                    } else if s.contains("apple") || s.contains("pruning") {
                        vec![0.0, 1.0, 0.0]
                    } else {
                        vec![0.5, 0.5, 0.0]
                    }
                })
                .collect();
            let resp_body = json!({ "embeddings": embeddings }).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let endpoint = format!("http://127.0.0.1:{}/api/embed", addr.port());
    let emb_run = run_json(
        home,
        &[
            "embed",
            "run",
            "--model",
            "local-mini-3d",
            "--endpoint",
            &endpoint,
        ],
    )?;
    assert_eq!(emb_run["payload"]["dims"], 3);
    assert_eq!(emb_run["payload"]["pages_embedded"], 3);

    let sem_hit = run_json(
        home,
        &[
            "retrieve",
            "quantum lattice",
            "--mode",
            "hybrid",
            "--model",
            "local-mini-3d",
            "--embed-endpoint",
            &endpoint,
        ],
    )?;
    let mods = sem_hit["payload"]["modalities_used"]
        .as_array()
        .ok_or("missing modalities_used")?;
    assert!(mods.iter().any(|m| m == "vector"));
    assert_eq!(sem_hit["payload"]["hits"][0]["item_id"], pdf_id);

    let _ = srv.join();

    let remote_fail = Command::new(bin())
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args([
            "embed",
            "run",
            "--model",
            "bad",
            "--endpoint",
            "http://example.com/api/embed",
        ])
        .output()?;
    assert!(!remote_fail.status.success());

    let cmd_script = "python3 -c 'import json,sys; req=json.load(sys.stdin); print(json.dumps({\"vectors\":[[0.2,0.8,0.0] for _ in req[\"texts\"]]}))'";
    let cmd_run = run_json(
        home,
        &["embed", "run", "--model", "cmd-3d", "--command", cmd_script],
    )?;
    assert_eq!(cmd_run["payload"]["pages_embedded"], 3);
    Ok(())
}
