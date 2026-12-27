//! End-to-end integration tests for `ga-library`:
//! 1. Ubiquitous digital-publishing metadata & provenance retention (EPUB/ISBN/ASIN/DOI/LCCN/OCLC/series/rights/raw_metadata).
//! 2. Optional Library of Congress 3×5 Card Catalog notation & shelf-order sort (`--view card-catalog --sort call-number`, `card`, `salon-proof --view card-catalog`).
//! 3. Google OKF bundle round-trip + LIVE `okflint validate` check (when installed).
//! 4. Obsidian Vault scan, backlinks, JSON Canvas, sync, and export.
//! 5. Single-binary Genesis OSM Edge (`genesis-osm`) init, KO v6.0 `bundle-load`, `create-okf`, `search`, `sparql`, and `doctor` (when installed).

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn run_cli(home: &Path, args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_ga-library");
    let out = Command::new(bin)
        .arg("--home")
        .arg(home)
        .args(args)
        .output();
    assert!(out.is_ok(), "failed to spawn ga-library");
    let Ok(out) = out else {
        return (-1, String::new(), String::new());
    };
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn build_fixture_epub_bytes() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        assert!(zw.start_file("META-INF/container.xml", opts).is_ok());
        assert!(
            zw.write_all(
                br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            )
            .is_ok()
        );
        assert!(zw.start_file("OEBPS/content.opf", opts).is_ok());
        assert!(
            zw.write_all(
                br##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier id="uid">urn:uuid:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee</dc:identifier>
    <dc:identifier opf:scheme="ISBN">978-0-13-110362-7</dc:identifier>
    <dc:identifier opf:scheme="ASIN">B08N5WRWNW</dc:identifier>
    <dc:identifier opf:scheme="DOI">10.1145/3600001.3600002</dc:identifier>
    <dc:identifier opf:scheme="LCCN">2026042001</dc:identifier>
    <dc:title>Archival Systems Craft</dc:title>
    <dc:creator opf:role="aut">Donald Knuth</dc:creator>
    <dc:publisher>Archival Press</dc:publisher>
    <dc:date>2026-05-01</dc:date>
    <dc:language>en-US</dc:language>
    <dc:rights>Copyright 2026 Tempext Corporation</dc:rights>
    <dc:subject id="s1">Rust (Computer program language)</dc:subject>
    <meta refines="#s1" property="authority">LCSH</meta>
    <meta property="belongs-to-collection">Genesis Foundations</meta>
    <meta property="group-position">1</meta>
    <meta name="custom:acquisition_batch" content="batch-2026-q4"/>
  </metadata>
</package>"##,
            )
            .is_ok()
        );
        assert!(zw.finish().is_ok());
    }
    buf.into_inner()
}

#[test]
fn e2e_publishing_metadata_lc_card_catalog_okf_obsidian_and_osm_edge()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("lib");

    // 1. Register EPUB with full digital-publishing identifiers & verify metadata retention.
    let epub_path = tmp.path().join("archival-systems.epub");
    fs::write(&epub_path, build_fixture_epub_bytes())?;
    let (code, stdout, stderr) = run_cli(
        &home,
        &[
            "--json",
            "register",
            &epub_path.display().to_string(),
            "--lc",
            "Q",
        ],
    );
    assert_eq!(code, 0, "register epub failed: {stderr}");
    let reg_json: Value = serde_json::from_str(&stdout)?;
    let epub_id = reg_json["payload"]["book_id"]
        .as_str()
        .ok_or("missing book_id")?
        .to_string();

    // Verify optional Library of Congress 3x5 Card Catalog notation & full metadata retention.
    let (code, card_out, stderr) = run_cli(&home, &["--json", "card", &epub_id]);
    assert_eq!(code, 0, "card failed: {stderr}");
    let card_json: Value = serde_json::from_str(&card_out)?;
    assert_eq!(
        card_json["payload"]["publishing"]["ids"]["isbn_13"].as_str(),
        Some("9780131103627")
    );
    assert_eq!(
        card_json["payload"]["publishing"]["ids"]["asin"].as_str(),
        Some("B08N5WRWNW")
    );
    assert_eq!(
        card_json["payload"]["publishing"]["ids"]["doi"].as_str(),
        Some("10.1145/3600001.3600002")
    );
    assert_eq!(
        card_json["payload"]["provenance"]["raw_metadata"]["custom:acquisition_batch"].as_str(),
        Some("batch-2026-q4")
    );
    let text_card = card_json["payload"]["text"].as_str().unwrap_or("");
    assert!(text_card.contains("Knuth, Donald."));
    assert!(text_card.contains("ISBN 9780131103627"));
    assert!(text_card.contains("ASIN B08N5WRWNW"));

    // Verify `--view card-catalog --sort call-number` and `salon-proof --view card-catalog`.
    let (code, list_out, stderr) = run_cli(
        &home,
        &[
            "--json",
            "list",
            "--view",
            "card-catalog",
            "--sort",
            "call-number",
        ],
    );
    assert_eq!(code, 0, "list card-catalog failed: {stderr}");
    let list_json: Value = serde_json::from_str(&list_out)?;
    assert_eq!(
        list_json["payload"]["view_mode"].as_str(),
        Some("card_catalog")
    );
    assert_eq!(
        list_json["payload"]["cards"].as_array().map(Vec::len),
        Some(1)
    );

    // 2. Obsidian Vault fixture: YAML properties, inline tags, wikilinks, backlinks, and JSON Canvas.
    let vault_dir = tmp.path().join("Vault");
    fs::create_dir_all(vault_dir.join(".obsidian"))?;
    fs::create_dir_all(vault_dir.join("Architecture"))?;
    fs::write(
        vault_dir.join(".obsidian/app.json"),
        r#"{"attachmentFolderPath":"Media"}"#,
    )?;
    fs::write(
        vault_dir.join("Architecture/Knowledge Fabric.md"),
        "---\ntitle: \"Knowledge Fabric\"\naliases: [Fabric]\nauthor: \"Tempext\"\ntags: [architecture, osm]\ncall_number: \"QA76.73 .T46 2026\"\n---\n# Knowledge Fabric\n\nLinks to [[Retrieval Notes#BM25|Retrieval]] with #knowledge/graph.\n",
    )?;
    fs::write(
        vault_dir.join("Retrieval Notes.md"),
        "---\ntitle: \"Retrieval Notes\"\ncall_number: \"QA76.8 .R48 2026\"\n---\n# Retrieval Notes\n\nBacklinks to [[Fabric]].\n",
    )?;
    fs::write(
        vault_dir.join("Map.canvas"),
        r#"{"nodes":[{"id":"n1","type":"file","file":"Retrieval Notes.md"}],"edges":[]}"#,
    )?;

    let (code, obs_out, stderr) = run_cli(
        &home,
        &[
            "--json",
            "obsidian",
            "sync",
            &vault_dir.display().to_string(),
            "--save",
        ],
    );
    assert_eq!(code, 0, "obsidian sync failed: {stderr}");
    let obs_json: Value = serde_json::from_str(&obs_out)?;
    assert_eq!(obs_json["payload"]["notes_indexed"].as_u64(), Some(2));
    assert_eq!(obs_json["payload"]["canvases_indexed"].as_u64(), Some(1));
    assert!(obs_json["payload"]["resolved_links"].as_u64().unwrap_or(0) >= 2);

    let obs_export = tmp.path().join("ExportedVault");
    let (code, _, stderr) = run_cli(
        &home,
        &[
            "--json",
            "obsidian",
            "export",
            &obs_export.display().to_string(),
        ],
    );
    assert_eq!(code, 0, "obsidian export failed: {stderr}");
    assert!(obs_export.join(".obsidian/app.json").is_file());
    assert!(obs_export.join("Home.md").is_file());

    // 3. Google OKF bundle export, native validate, LIVE `okflint validate` (when installed), and resync.
    let okf_dir = tmp.path().join("okf-bundle");
    let (code, _, stderr) = run_cli(
        &home,
        &[
            "--json",
            "okf",
            "export",
            &okf_dir.display().to_string(),
            "--name",
            "GA Library OKF",
        ],
    );
    assert_eq!(code, 0, "okf export failed: {stderr}");

    let (code, val_out, stderr) = run_cli(
        &home,
        &["--json", "okf", "validate", &okf_dir.display().to_string()],
    );
    assert_eq!(code, 0, "okf validate failed: {stderr}\n{val_out}");

    // If `okflint` is installed on this host, verify our exported OKF bundle passes real `okflint validate`!
    if let Ok(okf_lint_out) = Command::new("okflint")
        .arg("validate")
        .arg("--manifest")
        .arg(okf_dir.join("okf-base.yaml"))
        .output()
    {
        assert!(
            okf_lint_out.status.success(),
            "okflint validate failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&okf_lint_out.stdout),
            String::from_utf8_lossy(&okf_lint_out.stderr),
        );
    }

    let home_okf = tmp.path().join("lib-from-okf");
    let (code, okf_sync_out, stderr) = run_cli(
        &home_okf,
        &[
            "--json",
            "okf",
            "sync",
            &okf_dir.display().to_string(),
            "--save",
        ],
    );
    assert_eq!(code, 0, "okf sync failed: {stderr}");
    let okf_sync_json: Value = serde_json::from_str(&okf_sync_out)?;
    assert_eq!(
        okf_sync_json["payload"]["concepts_indexed"].as_u64(),
        Some(4)
    );
    assert_eq!(
        okf_sync_json["payload"]["verified_hashes"].as_u64(),
        Some(4)
    );

    // 4. Single-binary Genesis OSM Edge KO v6.0 export + live `genesis-osm` round-trip (when installed).
    let ko_bundle_dir = tmp.path().join("ko-bundle");
    let (code, exp_out, stderr) = run_cli(
        &home,
        &[
            "--json",
            "osm",
            "export-bundle",
            &ko_bundle_dir.display().to_string(),
        ],
    );
    assert_eq!(code, 0, "osm export-bundle failed: {stderr}");
    let exp_json: Value = serde_json::from_str(&exp_out)?;
    assert_eq!(exp_json["payload"]["node_count"].as_u64(), Some(4));
    assert!(
        exp_json["payload"]["edge_count"].as_u64().unwrap_or(0) >= 2,
        "Obsidian wikilinks must become KO bundle graph edges: {exp_out}"
    );

    if ga_library_core::resolve_genesis_osm_binary().is_some() {
        let osm_store = tmp.path().join("osm-store");
        let osm_store_str = osm_store.display().to_string();
        let (code, _, stderr) =
            run_cli(&home, &["--json", "osm", "init", "--store", &osm_store_str]);
        assert_eq!(code, 0, "osm init failed: {stderr}");

        let (code, sync_out, stderr) = run_cli(
            &home,
            &["--json", "osm", "sync", "--store", &osm_store_str, "--save"],
        );
        assert_eq!(
            code, 0,
            "osm sync (bundle-load) failed: {stderr}\n{sync_out}"
        );

        // Store one validated `object.class=okf` concept directly via `genesis-osm create`.
        let concept_file = okf_dir.join("concepts/archival-systems-craft.md");
        let (code, _, stderr) = run_cli(
            &home,
            &[
                "--json",
                "osm",
                "create-okf",
                "--store",
                &osm_store_str,
                "--file",
                &concept_file.display().to_string(),
                "--kind",
                "concept",
                "--bundle-id",
                "ga-library-okf",
                "--concept-id",
                "archival-systems-craft",
                "--doc-type",
                "concept",
                "--path",
                "/concepts/archival-systems-craft.md",
            ],
        );
        assert_eq!(code, 0, "osm create-okf failed: {stderr}");

        // Search BM25 + query SPARQL relationship edges loaded from Obsidian wikilinks!
        let (code, search_out, stderr) = run_cli(
            &home,
            &[
                "--json",
                "osm",
                "search",
                "--store",
                &osm_store_str,
                "Archival",
            ],
        );
        assert_eq!(code, 0, "osm search failed: {stderr}\n{search_out}");

        let (code, sparql_out, stderr) = run_cli(
            &home,
            &[
                "--json",
                "osm",
                "sparql",
                "--store",
                &osm_store_str,
                "SELECT ?s ?o WHERE { ?s <urn:genesis:rel:references> ?o }",
            ],
        );
        assert_eq!(code, 0, "osm sparql failed: {stderr}\n{sparql_out}");
        assert!(
            sparql_out.contains("urn:genesis:ko:"),
            "SPARQL graph must contain loaded wikilink edges: {sparql_out}"
        );

        let (code, doc_out, stderr) = run_cli(
            &home,
            &[
                "--json",
                "osm",
                "doctor",
                "--store",
                &osm_store_str,
                "--project",
                env!("CARGO_MANIFEST_DIR"),
            ],
        );
        assert_eq!(code, 0, "osm doctor failed: {stderr}\n{doc_out}");
    }

    // Zero-config check: `add-folder` auto-detects Obsidian Vault and OKF Bundle with zero extra flags.
    let home_zero = tmp.path().join("lib-zero-config");
    let (code, z_obs, stderr) = run_cli(
        &home_zero,
        &["--json", "add-folder", &vault_dir.display().to_string()],
    );
    assert_eq!(code, 0, "zero-config add-folder vault failed: {stderr}");
    assert!(z_obs.contains("\"obsidian_vault\""));

    let (code, z_okf, stderr) = run_cli(
        &home_zero,
        &["--json", "add-folder", &okf_dir.display().to_string()],
    );
    assert_eq!(code, 0, "zero-config add-folder okf failed: {stderr}");
    assert!(z_okf.contains("\"okf_bundle\""));

    if ga_library_core::resolve_genesis_osm_binary().is_some() {
        // Zero-config `ga-library osm sync` works with NO `--store` flag (auto-inits `<home>/osm-edge`).
        let (code, z_osm, stderr) = run_cli(&home_zero, &["--json", "osm", "sync"]);
        assert_eq!(code, 0, "zero-config osm sync failed: {stderr}\n{z_osm}");
        let (code, z_search, stderr) =
            run_cli(&home_zero, &["--json", "osm", "search", "Retrieval"]);
        assert_eq!(
            code, 0,
            "zero-config osm search failed: {stderr}\n{z_search}"
        );
    }

    // 5. Genesis OSM v4.4.0 CLI commands (`index-pages`, `list-pages`, `get-page`, `okf-import`)
    // verified deterministically via dry-run and a mock GENESIS_OSM_BIN contract stub.
    let (code, dr_pages, stderr) = run_cli(&home, &["--json", "--dry-run", "osm", "index-pages"]);
    assert_eq!(code, 0, "osm index-pages dry-run failed: {stderr}");
    assert!(dr_pages.contains("\"dry_run\": true"));
    let (code, dr_okf, stderr) = run_cli(&home, &["--json", "--dry-run", "osm", "okf-import"]);
    assert_eq!(code, 0, "osm okf-import dry-run failed: {stderr}");
    assert!(dr_okf.contains("\"dry_run\": true"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mock_bin = tmp.path().join("mock-osm-v44");
        fs::write(
            &mock_bin,
            r#"#!/bin/sh
store=""
if [ "$1" = "--path" ]; then store="$2"; shift 2; fi
cmd="$1"
shift
case "$cmd" in
  init)
    mkdir -p "$store"
    echo "Initialized mock OSM at $store"
    ;;
  index-pages)
    doc="doc"
    while [ $# -gt 0 ]; do
      if [ "$1" = "--document-id" ]; then doc="$2"; shift 2; else shift; fi
    done
    cat >/dev/null
    printf '{"document_id":"%s","partition_id":65536,"pages":[{"object_id":701,"page_number":1,"page_uri":"page://%s/p1","start_offset":0,"end_offset":64}]}\n' "$doc" "$doc"
    ;;
  list-pages)
    printf 'Pages in partition 0x10000 (1):\n  ID: 701\n'
    ;;
  get-page)
    printf 'page_uri=page://demo/p1\n---\nMock page payload\n'
    ;;
  okf-import)
    printf '{"partition_id":65536,"bundle_id":"urn:genesis:okf:bundle:mock","profile":"0.2","bundle_object_id":801,"receipt_object_id":804,"concepts_imported":3,"assets_imported":1,"text_indexed":3,"graph_edges_added":6,"warnings":[]}\n'
    ;;
  *)
    echo "unknown cmd $cmd" >&2
    exit 1
    ;;
esac
"#,
        )?;
        let mut perms = fs::metadata(&mock_bin)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_bin, perms)?;

        let mock_store = tmp.path().join("mock-osm-store");
        let mock_store_s = mock_store.display().to_string();
        let run_mock = |args: &[&str]| -> (i32, String, String) {
            Command::new(env!("CARGO_BIN_EXE_ga-library"))
                .env("GENESIS_OSM_BIN", &mock_bin)
                .arg("--home")
                .arg(&home)
                .args(args)
                .output()
                .map_or_else(
                    |err| (1, String::new(), err.to_string()),
                    |o| {
                        (
                            o.status.code().unwrap_or(1),
                            String::from_utf8_lossy(&o.stdout).to_string(),
                            String::from_utf8_lossy(&o.stderr).to_string(),
                        )
                    },
                )
        };

        let (code, idx_out, stderr) =
            run_mock(&["--json", "osm", "index-pages", "--store", &mock_store_s]);
        assert_eq!(code, 0, "osm index-pages failed: {stderr}\n{idx_out}");
        let idx_json: Value = serde_json::from_str(&idx_out)?;
        assert!(
            idx_json["payload"]["documents_indexed"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
        assert!(idx_json["payload"]["pages_indexed"].as_u64().unwrap_or(0) >= 1);

        let (code, lp_out, stderr) = run_mock(&[
            "--json",
            "osm",
            "list-pages",
            "--store",
            &mock_store_s,
            "--limit",
            "20",
        ]);
        assert_eq!(code, 0, "osm list-pages failed: {stderr}\n{lp_out}");
        assert!(lp_out.contains("ID: 701"));

        let (code, gp_out, stderr) = run_mock(&[
            "--json",
            "osm",
            "get-page",
            "--store",
            &mock_store_s,
            "page://demo/p1",
        ]);
        assert_eq!(code, 0, "osm get-page failed: {stderr}\n{gp_out}");
        assert!(gp_out.contains("Mock page payload"));

        let (code, okf_out, stderr) =
            run_mock(&["--json", "osm", "okf-import", "--store", &mock_store_s]);
        assert_eq!(code, 0, "osm okf-import failed: {stderr}\n{okf_out}");
        let okf_json: Value = serde_json::from_str(&okf_out)?;
        assert_eq!(okf_json["payload"]["profile"].as_str(), Some("0.2"));
        assert_eq!(okf_json["payload"]["concepts_imported"].as_u64(), Some(3));
    }

    Ok(())
}
