use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::adapter_ops::{
    build_tool_osm_bridge, invoke_annotations_add, invoke_annotations_delete,
    invoke_annotations_list, invoke_keybindings_list, invoke_obsidian_export, invoke_okf_export,
    invoke_openers_set, invoke_osm_doctor, invoke_osm_export, invoke_osm_get_page,
    invoke_osm_index_pages, invoke_osm_list_pages, invoke_osm_okf_import, invoke_osm_search,
    invoke_osm_sparql, invoke_osm_sync, invoke_reading_bag_context_pack, invoke_reading_bag_get,
    invoke_reading_bag_update, invoke_settings_get, invoke_settings_set,
};
use super::catalog_ops::{
    invoke_cas_lookup, invoke_cas_verify, invoke_catalog_add, invoke_catalog_add_folder,
    invoke_catalog_card, invoke_catalog_cover, invoke_catalog_list, invoke_catalog_remove,
    invoke_catalog_sync, invoke_catalog_update, invoke_graph_neighbors, invoke_graph_path,
    invoke_pages_get, invoke_pages_list, invoke_retrieval_search,
};
use super::*;

#[cfg(unix)]
fn write_mock_osm_script(dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("mock-genesis-osm");
    fs::write(
        &path,
        r#"#!/bin/sh
store=""
if [ "$1" = "--path" ]; then store="$2"; shift 2; fi
cmd="$1"
shift
case "$cmd" in
  init)
    mkdir -p "$store"
    printf 'initialized %s\n' "$store"
    ;;
  index-pages)
    doc="doc-default"
    while [ $# -gt 0 ]; do
      if [ "$1" = "--document-id" ]; then doc="$2"; shift 2; else shift; fi
    done
    cat >/dev/null
    printf '{"document_id":"%s","partition_id":65536,"pages":[{"object_id":65537,"page_number":1,"page_uri":"page://%s/p1","start_offset":0,"end_offset":32}]}\n' "$doc" "$doc"
    ;;
  list-pages)
    printf 'Pages in partition 0x10000 (1):\n  ID: 65537\n'
    ;;
  get-page)
    printf 'page_uri=%s\n---\nMCP OSM page body\n' "$1"
    ;;
  okf-import)
    printf '{"partition_id":65536,"bundle_id":"urn:genesis:okf:bundle:mcp","profile":"0.2","bundle_object_id":65538,"receipt_object_id":65539,"concepts_imported":1,"assets_imported":0,"text_indexed":1,"graph_edges_added":2,"warnings":[]}\n'
    ;;
  bundle-load)
    printf 'loaded 2 KOs and 3 edges into partition 0x10000\n'
    ;;
  search)
    printf 'hit object=65537 score=4.2 title=Agent Manual\n'
    ;;
  sparql)
    printf '[{"s":"urn:genesis:ko:book:1","p":"urn:genesis:rel:authored_by","o":"Tempext"}]\n'
    ;;
  doctor)
    printf '{"status":"ok","summary":{"finding_count":0,"ready_for_normal_use":true},"findings":[]}\n'
    ;;
  *)
    echo "unexpected cmd $cmd" >&2
    exit 1
    ;;
esac
"#,
    )?;
    let mut perms = fs::metadata(&path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms)?;
    Ok(path)
}

#[test]
fn canonical_tool_dispatcher_covers_all_40_tools_and_negative_paths()
-> Result<(), Box<dyn std::error::Error>> {
    let tools = list_library_tools();
    assert_eq!(tools.len(), 40);

    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let doc = tmp.path().join("notes.md");
    fs::write(&doc, "# Agents\n\nMCP tools expose page:// citations.\n")?;

    // Positive catalog.add, catalog.add_folder, and catalog.sync witnesses.
    let add_out = invoke_library_tool(
        &store,
        "catalog.add",
        &json!({
            "path": doc.display().to_string(),
            "title": "Agent Manual",
            "author": "Tempext",
            "lc_section": "Q",
            "tags": ["mcp", "agents"],
            "collections": ["core"]
        }),
    )?;
    let item_id = add_out["entry"]["book_id"]
        .as_str()
        .ok_or("missing book_id")?
        .to_string();
    assert_eq!(add_out["entry"]["lc_section"], "Q");

    let extra_dir = tmp.path().join("books-folder");
    fs::create_dir_all(&extra_dir)?;
    fs::write(
        extra_dir.join("guide.md"),
        "# Guide\n\nDeterministic retrieval workflows.\n",
    )?;
    let folder_out = invoke_library_tool(
        &store,
        "catalog.add_folder",
        &json!({ "dir": extra_dir.display().to_string(), "sync_now": true }),
    )?;
    assert_eq!(folder_out["detected"], "local_folder");
    assert_eq!(folder_out["items_indexed"], 1);

    let sync_out = invoke_library_tool(&store, "catalog.sync", &json!({}))?;
    assert_eq!(sync_out["synced"], 1);
    assert!(
        sync_out["retrieval_stats"]["cas_documents"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );

    let list_out = invoke_library_tool(&store, "catalog.list", &json!({ "query": "Agent" }))?;
    assert_eq!(list_out["returned"], 1);

    let upd_out = invoke_library_tool(
        &store,
        "catalog.update",
        &json!({
            "item_id": item_id,
            "title": "Agent Manual Revised",
            "authors": ["Tempext Labs"],
            "favorite": true,
            "add_tags": ["curated"],
            "remove_tags": ["agents"],
            "add_collections": ["Reference"]
        }),
    )?;
    assert_eq!(upd_out["entry"]["title"], "Agent Manual Revised");
    assert_eq!(upd_out["entry"]["favorite"], true);

    let rm_doc = tmp.path().join("ephemeral.md");
    fs::write(&rm_doc, "# Ephemeral\n\nTemporary note to remove.\n")?;
    let rm_add = invoke_library_tool(
        &store,
        "catalog.add",
        &json!({ "path": rm_doc.display().to_string(), "title": "Ephemeral" }),
    )?;
    let rm_id = rm_add["entry"]["book_id"]
        .as_str()
        .ok_or("missing rm book_id")?
        .to_string();
    let rm_out = invoke_library_tool(&store, "catalog.remove", &json!({ "item_id": rm_id }))?;
    assert_eq!(rm_out["report"]["removed"], true);
    assert!(rm_doc.is_file());

    let card_out = invoke_library_tool(&store, "catalog.card", &json!({ "item_id": item_id }))?;
    assert!(
        card_out["card_text"]
            .as_str()
            .ok_or("missing card_text")?
            .contains("Agent Manual")
    );

    let cover_out = invoke_library_tool(&store, "catalog.cover", &json!({ "item_id": item_id }))?;
    assert_eq!(cover_out["has_cover"], false);
    assert!(cover_out["cover"].is_null());
    assert!(matches!(
        invoke_catalog_cover(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_cover(&store, &json!({ "item_id": "blake3:ffffffff" })),
        Err(LibraryError::InvalidInput { .. })
    ));

    let search_out = invoke_library_tool(
        &store,
        "retrieval.search",
        &json!({ "query": "MCP citations", "budget_chars": 500 }),
    )?;
    assert_eq!(
        search_out["response"]["hits"].as_array().map(Vec::len),
        Some(1)
    );

    let bag_upd = invoke_library_tool(
        &store,
        "reading_bag.update",
        &json!({ "action": "add", "item_id": item_id }),
    )?;
    assert_eq!(bag_upd["bag"]["item_ids"].as_array().map(Vec::len), Some(1));

    let ann_add = invoke_library_tool(
        &store,
        "annotations.add",
        &json!({
            "item_id": item_id,
            "kind": "highlight",
            "quote": "MCP tools expose page:// citations.",
            "note": "Key protocol capability.",
            "tags": ["mcp"]
        }),
    )?;
    let ann_id = ann_add["annotation"]["annotation_id"]
        .as_str()
        .ok_or("missing annotation_id")?
        .to_string();
    let ann_list = invoke_library_tool(&store, "annotations.list", &json!({ "tag": "mcp" }))?;
    assert_eq!(ann_list["returned"], 1);

    let pack_out = invoke_library_tool(
        &store,
        "reading_bag.context_pack",
        &json!({ "query": "citations", "budget_chars": 800 }),
    )?;
    let pack_md = pack_out["markdown"].as_str().ok_or("missing markdown")?;
    assert!(pack_md.contains("Agent Manual"));
    assert!(pack_md.contains("Key protocol capability."));

    let ann_del = invoke_library_tool(
        &store,
        "annotations.delete",
        &json!({ "annotation_id": ann_id }),
    )?;
    assert_eq!(ann_del["deleted"], true);

    let okf_dir = tmp.path().join("okf-bag");
    let okf_out = invoke_library_tool(
        &store,
        "okf.export",
        &json!({ "output_dir": okf_dir.display().to_string(), "reading_bag": "default" }),
    )?;
    assert_eq!(okf_out["report"]["concepts_written"], 1);

    #[cfg(unix)]
    {
        let mock_osm = write_mock_osm_script(tmp.path())?;
        let osm_store = tmp.path().join("osm-mcp-store");
        let idx_out = invoke_library_tool(
            &store,
            "osm.index_pages",
            &json!({
                "store_path": osm_store.display().to_string(),
                "item_id": item_id,
                "binary_path": mock_osm.display().to_string()
            }),
        )?;
        assert_eq!(idx_out["report"]["documents_indexed"], 1);
        assert_eq!(idx_out["report"]["pages_indexed"], 1);

        let lp_out = invoke_library_tool(
            &store,
            "osm.list_pages",
            &json!({
                "store_path": osm_store.display().to_string(),
                "limit": 10,
                "binary_path": mock_osm.display().to_string()
            }),
        )?;
        assert!(
            lp_out["stdout"]
                .as_str()
                .ok_or("missing stdout")?
                .contains("ID: 65537")
        );

        let gp_out = invoke_library_tool(
            &store,
            "osm.get_page",
            &json!({
                "store_path": osm_store.display().to_string(),
                "page_uri": "page://doc/p1",
                "binary_path": mock_osm.display().to_string()
            }),
        )?;
        assert!(
            gp_out["stdout"]
                .as_str()
                .ok_or("missing stdout")?
                .contains("MCP OSM page body")
        );

        let imp_out = invoke_library_tool(
            &store,
            "osm.okf_import",
            &json!({
                "store_path": osm_store.display().to_string(),
                "okf_dir": okf_dir.display().to_string(),
                "binary_path": mock_osm.display().to_string()
            }),
        )?;
        assert_eq!(imp_out["report"]["profile"], "0.2");
        assert_eq!(imp_out["report"]["concepts_imported"], 1);
    }

    assert!(invoke_library_tool(&store, "unknown.tool", &json!({})).is_err());
    assert!(invoke_library_tool(&store, "pages.get", &json!({})).is_err());

    // Direct typed negative-path witnesses for every internal tool helper.
    assert!(matches!(
        req_str(&json!({}), "missing", "test"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_add(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_add(
            &store,
            &json!({ "path": doc.display().to_string(), "lc_section": "INVALID_SECTION" })
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_add_folder(
            &store,
            &json!({ "dir": tmp.path().join("nope").display().to_string() })
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_sync(
            &store,
            &json!({ "dir": tmp.path().join("nope").display().to_string() })
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_card(&store, &json!({ "item_id": "missing" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_retrieval_search(&store, &json!({ "mode": "bad-mode" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_pages_list(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_pages_get(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_update(
            &store,
            &json!({ "item_id": item_id, "authors": "not-array" })
        ),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_update(&store, &json!({ "item_id": "missing" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_catalog_remove(&store, &json!({ "item_id": "missing" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_cas_lookup(&store, &json!({ "hash": "nonexistent" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_cas_verify(&store, &json!({ "item_id": "nonexistent" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_graph_neighbors(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_graph_path(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_reading_bag_update(&store, &json!({ "action": "bogus" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_annotations_list(&store, &json!({ "kind": "bogus" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_annotations_add(&store, &json!({ "item_id": "missing" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_annotations_delete(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_okf_export(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_obsidian_export(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_export(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        build_tool_osm_bridge(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_index_pages(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_list_pages(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_get_page(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_okf_import(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_settings_get(&store, &json!({ "key": "nonexistent.key" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_settings_set(&store, &json!({ "key": "typography.font_preset" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_openers_set(
            &store,
            &json!({ "doc_type": "unknown", "app": "ga-reader" })
        ),
        Err(LibraryError::InvalidInput { .. })
    ));

    let corrupt_root = tmp.path().join("corrupt-tools");
    let corrupt_store = LibraryStore::open(&corrupt_root)?;
    fs::write(corrupt_root.join("library.json"), "{bad")?;
    fs::write(corrupt_root.join("reading_bags.json"), "{bad")?;
    fs::write(corrupt_root.join("settings.toml"), "[[broken")?;
    assert!(matches!(
        invoke_catalog_list(&corrupt_store, &json!({})),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        invoke_reading_bag_get(&corrupt_store, &json!({})),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        invoke_reading_bag_context_pack(&corrupt_store, &json!({})),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        invoke_keybindings_list(&corrupt_store),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}

#[test]
fn osm_sync_search_sparql_and_doctor_tools_work_and_validate_inputs()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let doc = tmp.path().join("osm_parity.md");
    fs::write(&doc, "# OSM Parity\n\nQuerying persisted KOs and SPARQL.\n")?;
    let _entry = store.register_file(&doc, None, None)?;

    assert!(matches!(
        invoke_osm_sync(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_search(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_sparql(&store, &json!({})),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        invoke_osm_doctor(&store, &json!({ "partition": 1, "binary_path": "/bin/sh" })),
        Err(LibraryError::InvalidInput { .. })
    ));

    #[cfg(unix)]
    {
        let mock_osm = write_mock_osm_script(tmp.path())?;
        let osm_store = tmp.path().join("osm-parity-store");
        let bin = mock_osm.display().to_string();
        let sp = osm_store.display().to_string();

        let sync_out = invoke_library_tool(
            &store,
            "osm.sync",
            &json!({ "store_path": sp, "binary_path": bin }),
        )?;
        assert!(sync_out["report"]["node_count"].as_u64().unwrap_or(0) >= 1);
        assert!(
            sync_out["report"]["stdout"]
                .as_str()
                .ok_or("missing osm.sync stdout")?
                .contains("loaded 2 KOs")
        );

        let search_out = invoke_library_tool(
            &store,
            "osm.search",
            &json!({ "store_path": sp, "query": "Agent", "limit": 5, "binary_path": bin }),
        )?;
        assert_eq!(search_out["limit"], 5);
        assert!(
            search_out["stdout"]
                .as_str()
                .ok_or("missing osm.search stdout")?
                .contains("Agent Manual")
        );

        let sparql_out = invoke_library_tool(
            &store,
            "osm.sparql",
            &json!({
                "store_path": sp,
                "query": "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5",
                "binary_path": bin
            }),
        )?;
        assert!(
            sparql_out["stdout"]
                .as_str()
                .ok_or("missing osm.sparql stdout")?
                .contains("authored_by")
        );

        let doctor_out = invoke_library_tool(
            &store,
            "osm.doctor",
            &json!({
                "store_path": sp,
                "project_path": tmp.path().display().to_string(),
                "binary_path": bin
            }),
        )?;
        assert_eq!(doctor_out["report"]["status"], "ok");
        assert_eq!(doctor_out["report"]["ready_for_normal_use"], true);
        assert_eq!(doctor_out["report"]["finding_count"], 0);
    }

    Ok(())
}

#[test]
fn catalog_sync_tool_retires_stale_row_after_file_edit() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path().join("lib"))?;
    let folder = dir.path().join("docs");
    std::fs::create_dir_all(&folder)?;
    store.register_local_folder(&folder)?;
    let doc = folder.join("memo.md");
    std::fs::write(&doc, "# Memo\n\nFirst draft.\n")?;

    let first = invoke_library_tool(&store, "catalog.sync", &json!({}))?;
    assert_eq!(first["synced"], 1);
    assert_eq!(first["entries_retired"], 0);
    let first_entries = store.list_entries()?;
    assert_eq!(first_entries.len(), 1);
    let first_id = first_entries[0].book_id.clone();

    std::fs::write(&doc, "# Memo\n\nSecond revised draft.\n")?;
    let second = invoke_library_tool(&store, "catalog.sync", &json!({}))?;
    assert_eq!(second["synced"], 1);
    assert_eq!(second["entries_retired"], 1);
    let second_entries = store.list_entries()?;
    assert_eq!(second_entries.len(), 1);
    assert_ne!(second_entries[0].book_id, first_id);
    Ok(())
}
