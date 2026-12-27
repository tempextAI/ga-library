use super::*;
use crate::sync_obsidian_vault_into_store;

#[test]
fn retrieval_engine_auto_syncs_and_runs_all_five_modalities_plus_rrf()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(RetrievalEngine::open_dir("").is_err());
    assert_eq!(RetrievalMode::parse_name("auto"), Some(RetrievalMode::Auto));
    assert_eq!(RetrievalMode::parse_name("bm25"), Some(RetrievalMode::Bm25));
    assert_eq!(
        RetrievalMode::parse_name("vector"),
        Some(RetrievalMode::Vector)
    );
    assert_eq!(
        RetrievalMode::parse_name("graph"),
        Some(RetrievalMode::Graph)
    );
    assert_eq!(
        RetrievalMode::parse_name("hybrid"),
        Some(RetrievalMode::Hybrid)
    );
    assert_eq!(RetrievalMode::parse_name("cas"), Some(RetrievalMode::Cas));
    assert_eq!(
        RetrievalMode::parse_name("page"),
        Some(RetrievalMode::PageIndex)
    );
    assert_eq!(RetrievalMode::parse_name("nope"), None);

    let dir = tempfile::tempdir()?;
    let vault = dir.path().join("vault");
    fs::create_dir_all(vault.join(".obsidian"))?;
    fs::write(vault.join(".obsidian/app.json"), "{}")?;
    fs::write(
        vault.join("RustMemory.md"),
        "---\ntitle: Rust Memory Ownership\nauthor: Tempext Systems\ntags: [rust, systems]\nlc_section: Q\n---\n# Ownership Model\n\nBorrow checking enforces alias xor mutability and links to [[ZeroCopyGraph]].\n",
    )?;
    fs::write(
        vault.join("ZeroCopyGraph.md"),
        "---\ntitle: Zero Copy Knowledge Graph\nauthor: Tempext Systems\ntags: [graph, retrieval]\nlc_section: Q\n---\n# Graph Traversal\n\nSpreading activation connects related citations across local books.\n",
    )?;

    let store = LibraryStore::open(dir.path().join("lib"))?;
    sync_obsidian_vault_into_store(&store, &vault, false)?;

    let mut engine = RetrievalEngine::open_synced(&store)?;
    let stats = engine.stats();
    assert_eq!(stats.cas_documents, 2);
    assert_eq!(stats.indexed_pages, 2);
    assert!(stats.bm25_vocab_terms > 10);
    assert!(stats.graph_edges >= 4);

    let hybrid = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: "borrow checking mutability".to_string(),
            limit: 5,
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(hybrid.mode, RetrievalMode::Hybrid);
    assert!(hybrid.modalities_used.contains(&"bm25".to_string()));
    assert!(hybrid.modalities_used.contains(&"graph".to_string()));
    assert_eq!(hybrid.hits.len(), 2);
    assert_eq!(hybrid.hits[0].title, "Rust Memory Ownership");
    let page_uri = hybrid.hits[0].page_uri.clone().ok_or("missing page_uri")?;
    let item_id = hybrid.hits[0].item_id.clone();

    let page_resp = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: page_uri.clone(),
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(page_resp.mode, RetrievalMode::PageIndex);
    assert_eq!(page_resp.hits.len(), 1);
    assert!(page_resp.hits[0].snippet.contains("alias xor mutability"));

    let cas_resp = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: item_id.as_str().to_string(),
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(cas_resp.mode, RetrievalMode::Cas);
    assert_eq!(cas_resp.hits.len(), 1);

    let second_item = hybrid.hits[1].item_id.clone();
    engine.upsert_custom_embedding(
        item_id.as_str(),
        Some(&page_uri),
        "custom-3d",
        VectorMetric::Cosine,
        None,
        vec![1.0, 0.2, 0.0],
    )?;
    engine.upsert_custom_embedding(
        second_item.as_str(),
        None,
        "custom-3d",
        VectorMetric::Cosine,
        None,
        vec![0.1, 1.0, 0.0],
    )?;
    let vec_only = engine.retrieve(
        &store,
        &RetrieveRequest {
            mode: RetrievalMode::Vector,
            query_vector: Some(vec![0.0, 1.0, 0.0]),
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(vec_only.hits[0].item_id, second_item);

    let three_way = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: "borrow checking".to_string(),
            query_vector: Some(vec![0.95, 0.1, 0.0]),
            budget_chars: Some(90),
            ..RetrieveRequest::default()
        },
    )?;
    assert!(three_way.modalities_used.contains(&"bm25".to_string()));
    assert!(three_way.modalities_used.contains(&"vector".to_string()));
    assert!(three_way.modalities_used.contains(&"graph".to_string()));
    assert!(three_way.budget_chars_used <= 90);

    let graph_resp = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: item_id.as_str().to_string(),
            mode: RetrievalMode::Graph,
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(graph_resp.hits[0].item_id, second_item);

    let bm25_filtered = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: "ownership".to_string(),
            mode: RetrievalMode::Bm25,
            lc_section: Some("Q".to_string()),
            tag: Some("rust".to_string()),
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(bm25_filtered.hits.len(), 1);

    assert!(!engine.ensure_synced(&store)?);
    let rebuilt = engine.rebuild_from_store(&store)?;
    assert_eq!(rebuilt.vector_records, 2);

    // Direct negative-path witnesses for every fallible retrieval operation.
    let empty_entries: BTreeMap<String, &LibraryEntry> = BTreeMap::new();
    let bad_vec_req = RetrieveRequest {
        mode: RetrievalMode::Vector,
        ..RetrieveRequest::default()
    };
    assert!(matches!(
        engine.execute_single_vector(&bad_vec_req, &empty_entries, None, 5),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        engine.retrieve(&store, &bad_vec_req),
        Err(LibraryError::InvalidInput { .. })
    ));
    let bad_rrf_req = RetrieveRequest {
        query: "ownership".to_string(),
        mode: RetrievalMode::Hybrid,
        rrf_k: -1.0,
        ..RetrieveRequest::default()
    };
    assert!(matches!(
        engine.execute_hybrid_rrf(&bad_rrf_req, &empty_entries, None, 5),
        Err(LibraryError::InvalidInput { .. })
    ));

    // Storage/format error witnesses using corrupt catalog & unwritable index_dir.
    let corrupt_root = dir.path().join("corrupt-lib");
    let corrupt_store = LibraryStore::open(&corrupt_root)?;
    fs::write(corrupt_root.join("library.json"), "{bad")?;
    assert!(matches!(
        RetrievalEngine::open_synced(&corrupt_store),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        engine.ensure_synced(&corrupt_store),
        Err(LibraryError::Format { .. })
    ));
    assert!(matches!(
        engine.rebuild_from_store(&corrupt_store),
        Err(LibraryError::Format { .. })
    ));

    let mut dir_source_entries = store.list_entries()?;
    dir_source_entries[0].source_path = dir.path().to_path_buf();
    assert!(matches!(
        engine.rebuild_with_entries(&dir_source_entries, "fp".to_string()),
        Err(LibraryError::Storage { .. })
    ));

    let mut unwritable = engine.clone();
    unwritable.index_dir = dir.path().join("no-such-parent").join("retrieval");
    assert!(matches!(
        unwritable.save_vectors(),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        unwritable.save_all(),
        Err(LibraryError::Storage { .. })
    ));
    Ok(())
}
