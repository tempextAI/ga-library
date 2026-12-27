//! End-to-end CLI tests exercising zero-config agent retrieval across all five
//! pillars: Page Indexing (`pages`, `page`), Custom Embeddings (`embed`),
//! Knowledge Graph (`graph`), BM25 + Pure RRF (`retrieve`), and CAS (`cas`).

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_ga-library")
}

fn run_json(home: &Path, args: &[&str]) -> Result<(i32, Value), Box<dyn std::error::Error>> {
    let out = Command::new(bin())
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(out.stdout)?;
    let val: Value = serde_json::from_str(&stdout)?;
    Ok((code, val))
}

#[test]
fn cli_zero_config_agent_retrieval_e2e_covers_all_five_pillars()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join(".obsidian"))?;
    fs::write(vault.join(".obsidian/app.json"), "{}")?;
    fs::write(
        vault.join("ZeroCopyEngine.md"),
        "---\ntitle: Zero Copy Retrieval Engine\nauthor: Tempext Architecture\nisbn_13: 9780131103627\ntags: [rust, retrieval]\nlc_section: Q\n---\n# Architecture\n\nPure Rust Okapi BM25 combined with BLAKE3 CAS and [[GraphSpreading]] produces deterministic citations.\n",
    )?;
    fs::write(
        vault.join("GraphSpreading.md"),
        "---\ntitle: Knowledge Graph Spreading Activation\nauthor: Tempext Architecture\ntags: [graph, sparql]\nlc_section: Q\n---\n# Multi-Hop Traversal\n\nReciprocal rank fusion merges lexical hits with graph proximity without arbitrary weights.\n",
    )?;

    // 1. Zero-config add-folder auto-detects Obsidian vault and ingests both notes.
    let (code, add_val) = run_json(&home, &["add-folder", vault.to_str().ok_or("utf8")?])?;
    assert_eq!(code, 0);
    assert_eq!(add_val["payload"]["detected"], "obsidian_vault");

    // 2. Zero manual index command needed: `retrieve` auto-builds CAS, Pages, BM25, and Graph!
    let (code, ret_val) = run_json(&home, &["retrieve", "Okapi BM25 BLAKE3"])?;
    assert_eq!(code, 0);
    assert_eq!(ret_val["payload"]["mode"], "hybrid");
    let hits = ret_val["payload"]["hits"].as_array().ok_or("hits array")?;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["title"], "Zero Copy Retrieval Engine");
    let first_id = hits[0]["item_id"].as_str().ok_or("item_id")?.to_string();
    let second_id = hits[1]["item_id"].as_str().ok_or("item_id2")?.to_string();
    let page_uri = hits[0]["page_uri"].as_str().ok_or("page_uri")?.to_string();

    // 3. Page Index workflow ("list then open").
    let (code, pages_val) = run_json(&home, &["pages", &first_id])?;
    assert_eq!(code, 0);
    assert_eq!(pages_val["payload"]["count"], 1);
    let (code, page_val) = run_json(&home, &["page", &page_uri])?;
    assert_eq!(code, 0);
    assert!(
        page_val["payload"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("deterministic citations")
    );
    // Auto-mode direct page:// fetch.
    let (code, auto_page) = run_json(&home, &["retrieve", &page_uri])?;
    assert_eq!(code, 0);
    assert_eq!(auto_page["payload"]["mode"], "page_index");

    // 4. Custom Embeddings (single upsert + batch JSONL + models + export + 3-way hybrid RRF!).
    let (code, up_val) = run_json(
        &home,
        &[
            "embed",
            "upsert",
            "--item",
            &first_id,
            "--page-uri",
            &page_uri,
            "--model",
            "nomic-custom-3d",
            "--vector-json",
            "[1.0, 0.1, 0.0]",
        ],
    )?;
    assert_eq!(code, 0);
    assert!(up_val["payload"]["source_cas_blake3"].as_str().is_some());

    let batch_file = tmp.path().join("vecs.jsonl");
    fs::write(
        &batch_file,
        format!(
            "{{\"item_id\":\"{second_id}\",\"model\":\"nomic-custom-3d\",\"vector\":[0.1, 1.0, 0.0]}}\n"
        ),
    )?;
    let (code, batch_val) = run_json(
        &home,
        &["embed", "batch", batch_file.to_str().ok_or("utf8")?],
    )?;
    assert_eq!(code, 0);
    assert_eq!(batch_val["payload"]["ingested"], 1);

    let (code, models_val) = run_json(&home, &["embed", "models"])?;
    assert_eq!(code, 0);
    assert_eq!(models_val["payload"]["vector_count"], 2);

    let (code, exp_val) = run_json(&home, &["embed", "export"])?;
    assert_eq!(code, 0);
    assert!(
        exp_val["payload"]["jsonl"]
            .as_str()
            .unwrap_or("")
            .contains("source_cas_blake3")
    );

    // Vector-only query + 3-way Hybrid RRF with context budget.
    let (code, vec_val) = run_json(
        &home,
        &[
            "retrieve",
            "--mode",
            "vector",
            "--vector-json",
            "[0.0, 1.0, 0.0]",
        ],
    )?;
    assert_eq!(code, 0);
    assert_eq!(vec_val["payload"]["hits"][0]["item_id"], second_id);

    let (code, hybrid3) = run_json(
        &home,
        &[
            "retrieve",
            "Okapi BM25",
            "--vector-json",
            "[0.95, 0.1, 0.0]",
            "--budget-chars",
            "120",
        ],
    )?;
    assert_eq!(code, 0);
    let mods = hybrid3["payload"]["modalities_used"]
        .as_array()
        .ok_or("modalities")?;
    assert_eq!(mods.len(), 3);
    assert!(
        hybrid3["payload"]["budget_chars_used"]
            .as_u64()
            .unwrap_or(999)
            <= 120
    );

    // 5. Knowledge Graph traversal (neighbors, backlinks, shortest path, RDF N-Triples).
    let (code, neigh_val) = run_json(&home, &["graph", "neighbors", &first_id, "--depth", "1"])?;
    assert_eq!(code, 0);
    assert!(neigh_val["payload"]["count"].as_u64().unwrap_or(0) >= 3);

    let (code, back_val) = run_json(&home, &["graph", "backlinks", &second_id])?;
    assert_eq!(code, 0);
    assert!(back_val["payload"]["count"].as_u64().unwrap_or(0) >= 1);

    let (code, path_val) = run_json(&home, &["graph", "path", &first_id, &second_id])?;
    assert_eq!(code, 0);
    assert_eq!(path_val["payload"]["found"], true);

    let (code, nt_val) = run_json(&home, &["graph", "ntriples"])?;
    assert_eq!(code, 0);
    assert!(
        nt_val["payload"]["ntriples"]
            .as_str()
            .unwrap_or("")
            .contains("urn:genesis:rel:references")
    );

    // 6. Index stats & explicit rebuild.
    let (code, stats_val) = run_json(&home, &["index", "stats"])?;
    assert_eq!(code, 0);
    assert_eq!(stats_val["payload"]["cas_documents"], 2);
    assert_eq!(stats_val["payload"]["vector_records"], 2);

    let (code, rebuild_val) = run_json(&home, &["index", "rebuild"])?;
    assert_eq!(code, 0);
    assert_eq!(rebuild_val["payload"]["vector_records"], 2);

    // 7. CAS lookup + intact verification + tamper detection (exit code 2!).
    let (code, cas_val) = run_json(&home, &["cas", "lookup", &first_id])?;
    assert_eq!(code, 0);
    let b3_hash = cas_val["payload"]["blake3"]
        .as_str()
        .ok_or("blake3")?
        .to_string();

    let (code, ver_ok) = run_json(&home, &["cas", "verify"])?;
    assert_eq!(code, 0);
    assert_eq!(ver_ok["payload"]["all_verified"], true);

    // Tamper source file on disk and confirm `cas verify` catches it immediately!
    fs::write(vault.join("ZeroCopyEngine.md"), "tampered bytes")?;
    let (code, ver_bad) = run_json(&home, &["cas", "verify", "--item", &b3_hash])?;
    assert_eq!(code, 2);
    assert_eq!(ver_bad["payload"]["mismatches"], 1);

    Ok(())
}
