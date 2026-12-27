//! Direct behavioral and negative-path witnesses for `ga_library_core::retrieval`.

use std::fs;

use ga_library_core::{
    DEFAULT_RRF_K, EmbeddingProvenance, EmbeddingProvider, ItemId, LibraryError, LibraryStore,
    RetrievalEngine, RetrievalMode, RetrieveRequest, VectorMetric, extract_indexable_text,
    short_doc_slug,
};

struct DeterministicTestProvider;

impl EmbeddingProvider for DeterministicTestProvider {
    fn provenance(&self) -> EmbeddingProvenance {
        EmbeddingProvenance {
            model: "witness-embed-4d".to_string(),
            model_sha256: Some("0".repeat(64)),
            dims: 4,
            metric: VectorMetric::Cosine,
            normalized: true,
            quantization: "f32".to_string(),
        }
    }

    fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
        Ok(texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                vec![
                    if low.contains("blake3") { 1.0 } else { 0.1 },
                    if low.contains("rrf") { 1.0 } else { 0.1 },
                    if low.contains("congress") { 1.0 } else { 0.1 },
                    0.2,
                ]
            })
            .collect())
    }
}

struct BadCountProvider;

impl EmbeddingProvider for BadCountProvider {
    fn provenance(&self) -> EmbeddingProvenance {
        EmbeddingProvenance {
            model: "broken-provider".to_string(),
            model_sha256: None,
            dims: 2,
            metric: VectorMetric::Dot,
            normalized: false,
            quantization: "f32".to_string(),
        }
    }

    fn embed_texts(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
        Ok(Vec::new())
    }
}

#[test]
fn retrieval_provider_modes_and_negative_witnesses() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path().join("lib"))?;
    let f1 = dir.path().join("cas_rrf.md");
    let f2 = dir.path().join("catalog.md");
    fs::write(
        &f1,
        "---\ntitle: Hybrid RRF and BLAKE3 CAS\n---\n# Architecture\n\nBLAKE3 verification paired with pure RRF ranking.\n",
    )?;
    fs::write(
        &f2,
        "---\ntitle: Library of Congress Guide\n---\n# Classification\n\nLibrary of Congress call numbers organize shelves.\n",
    )?;
    let e1 = store.register_file(&f1, None, None)?;
    let e2 = store.register_file(&f2, None, None)?;

    assert!(!short_doc_slug(&e1.book_id).is_empty());
    assert_eq!(short_doc_slug(&ItemId::parse("---").ok_or("parse")?), "doc");
    assert!(extract_indexable_text(&e1, &fs::read(&f1)?).contains("BLAKE3"));

    for mode in [
        RetrievalMode::Auto,
        RetrievalMode::Bm25,
        RetrievalMode::Vector,
        RetrievalMode::Graph,
        RetrievalMode::Hybrid,
        RetrievalMode::Cas,
        RetrievalMode::PageIndex,
    ] {
        assert!(!mode.wire_name().is_empty());
    }

    let mut engine = RetrievalEngine::open_synced(&store)?;
    assert_eq!(engine.page_index.len(), 2);

    // Embed every indexed page via pluggable EmbeddingProvider trait.
    let provider = DeterministicTestProvider;
    let count = engine.embed_all_pages_with_provider(&provider)?;
    assert_eq!(count, 2);

    // Query vector matches `cas_rrf.md` first.
    let resp = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: "BLAKE3 RRF".to_string(),
            mode: RetrievalMode::Auto,
            query_vector: Some(vec![1.0, 1.0, 0.0, 0.2]),
            rrf_k: DEFAULT_RRF_K,
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(resp.hits[0].item_id, e1.book_id);
    assert!(resp.modalities_used.contains(&"bm25".to_string()));
    assert!(resp.modalities_used.contains(&"vector".to_string()));

    // Negative witnesses: provider vector count mismatch, unknown item upsert, invalid rrf_k.
    assert!(
        engine
            .embed_all_pages_with_provider(&BadCountProvider)
            .is_err()
    );
    assert!(
        engine
            .upsert_custom_embedding(
                "blake3:unknown",
                None,
                "witness-embed-4d",
                VectorMetric::Cosine,
                None,
                vec![1.0, 0.0, 0.0, 0.0],
            )
            .is_err()
    );
    assert!(
        engine
            .retrieve(
                &store,
                &RetrieveRequest {
                    query: "BLAKE3".to_string(),
                    mode: RetrievalMode::Hybrid,
                    rrf_k: -1.0,
                    ..RetrieveRequest::default()
                },
            )
            .is_err()
    );

    // Exercise remove_item on BM25 and PageIndex cleanly.
    engine.bm25.remove_item(&e2.book_id);
    engine.page_index.remove_item(&e2.book_id);
    assert_eq!(engine.page_index.len(), 1);
    Ok(())
}

#[test]
fn pdf_body_indexing_and_incremental_sync_skip_unchanged_disk_reads()
-> Result<(), Box<dyn std::error::Error>> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;

    let stream_plain = b"BT /F1 12 Tf 72 720 Td (Bifurcated Provenance Manifold) Tj ET";
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(stream_plain)?;
    let flate = enc.finish()?;
    let mut pdf_bytes = Vec::new();
    pdf_bytes.extend_from_slice(b"%PDF-1.7\n1 0 obj\n<< /Filter /FlateDecode /Length ");
    pdf_bytes.extend_from_slice(flate.len().to_string().as_bytes());
    pdf_bytes.extend_from_slice(b" >>\nstream\n");
    pdf_bytes.extend_from_slice(&flate);
    pdf_bytes.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");

    let pdf_path = tmp.path().join("paper.pdf");
    let md_a = tmp.path().join("alpha.md");
    let md_b = tmp.path().join("beta.md");
    fs::write(&pdf_path, &pdf_bytes)?;
    fs::write(&md_a, "# Alpha\n\nFermentation schedules.\n")?;
    fs::write(&md_b, "# Beta\n\nSpreading activation traversal.\n")?;

    let e_pdf = store.register_file(&pdf_path, Some("Opaque Title"), Some("Author"))?;
    let e_a = store.register_file(&md_a, Some("Alpha"), Some("Baker"))?;

    let mut engine = RetrievalEngine::open_dir(store.root_dir().join("retrieval"))?;
    let d1 = engine.sync_incremental(&store)?;
    assert_eq!(d1.added, 2);
    assert_eq!(d1.unchanged, 0);
    assert!(!d1.full_rebuild);

    // Confirm PDF body text (absent from title) is indexed and retrieved via page://.
    let hit = engine.retrieve(
        &store,
        &RetrieveRequest {
            query: "Bifurcated Provenance Manifold".to_string(),
            mode: RetrievalMode::Bm25,
            ..RetrieveRequest::default()
        },
    )?;
    assert_eq!(hit.hits.len(), 1);
    assert_eq!(hit.hits[0].item_id, e_pdf.book_id);
    assert!(hit.hits[0].page_uri.is_some());
    assert!(
        hit.hits[0]
            .snippet
            .contains("Bifurcated Provenance Manifold")
    );

    // Replace pdf_path with a directory: if incremental sync re-reads unchanged PDFs, fs::read fails!
    fs::remove_file(&pdf_path)?;
    fs::create_dir(&pdf_path)?;

    // Register a third document and verify incremental sync touches only the added item.
    let _e_b = store.register_file(&md_b, Some("Beta"), Some("Graph"))?;
    let d2 = engine.sync_incremental(&store)?;
    assert_eq!(d2.added, 1);
    assert_eq!(d2.unchanged, 2);
    assert_eq!(d2.updated, 0);
    assert_eq!(d2.removed, 0);
    assert!(!d2.full_rebuild);

    // Update e_a metadata and verify updated=1, unchanged=2.
    let mut updated_a = e_a.clone();
    updated_a.title = "Alpha Revised".to_string();
    store.upsert_entry(updated_a)?;
    let d3 = engine.sync_incremental(&store)?;
    assert_eq!(d3.updated, 1);
    assert_eq!(d3.unchanged, 2);

    // Prune e_a from library.json and verify removed=1 cleans CAS, PageIndex, and BM25.
    let catalog_path = store.root_dir().join("library.json");
    let mut catalog_map: std::collections::BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(&catalog_path)?)?;
    catalog_map.remove(e_a.book_id.as_str());
    fs::write(&catalog_path, serde_json::to_string_pretty(&catalog_map)?)?;
    let d4 = engine.sync_incremental(&store)?;
    assert_eq!(d4.removed, 1);
    assert_eq!(d4.unchanged, 2);
    assert!(engine.cas.lookup(e_a.book_id.as_str()).is_none());
    assert!(
        engine
            .page_index
            .list_pages(e_a.book_id.as_str())
            .is_empty()
    );
    Ok(())
}

#[test]
fn pdf_pages_tree_and_epub_spine_preserve_true_page_boundaries()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;

    // Out-of-order PDF indirect objects where /Kids [20 0 R 10 0 R] orders Page 1 then Page 2.
    let multi_pdf = b"%PDF-1.7\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [ 20 0 R 10 0 R ] /Count 2 >>\nendobj\n\
10 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 11 0 R >>\nendobj\n\
11 0 obj\n<< /Length 49 >>\nstream\nBT /F1 12 Tf 72 720 Td (Page Two Epilogue) Tj ET\nendstream\nendobj\n\
20 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 21 0 R >>\nendobj\n\
21 0 obj\n<< /Length 49 >>\nstream\nBT /F1 12 Tf 72 720 Td (Page One Prologue) Tj ET\nendstream\nendobj\n\
%%EOF\n";
    let pdf_path = tmp.path().join("book.pdf");
    fs::write(&pdf_path, multi_pdf)?;
    let e_pdf = store.register_file(&pdf_path, Some("Ordered Pages"), Some("Author"))?;
    assert_eq!(e_pdf.total_pages, 2);
    assert_eq!(e_pdf.word_count, 6);

    // Minimal EPUB with reversed alphabetical spine (ch_b first, ch_a second).
    let epub_path = tmp.path().join("novel.epub");
    let mut zw = ZipWriter::new(fs::File::create(&epub_path)?);
    let opts = SimpleFileOptions::default();
    zw.start_file("META-INF/container.xml", opts)?;
    zw.write_all(
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    )?;
    zw.start_file("OEBPS/content.opf", opts)?;
    zw.write_all(
        br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest><item id="c1" href="z_first.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="a_second.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#,
    )?;
    zw.start_file("OEBPS/z_first.xhtml", opts)?;
    zw.write_all(b"<html><head><title>Opening Chapter</title></head><body><h1>Opening Chapter</h1><p>First chapter narrative.</p></body></html>")?;
    zw.start_file("OEBPS/a_second.xhtml", opts)?;
    zw.write_all(b"<html><head><title>Closing Chapter</title></head><body><h1>Closing Chapter</h1><p>Second chapter resolution.</p></body></html>")?;
    zw.finish()?;
    let e_epub = store.register_file(&epub_path, Some("Spine Novel"), Some("Novelist"))?;
    assert_eq!(e_epub.total_pages, 2);
    assert!(e_epub.word_count >= 10);

    // Simulate legacy zero-word / 1-page catalog record and confirm refresh_missing_metrics repairs it.
    let mut legacy = e_pdf.clone();
    legacy.word_count = 0;
    legacy.total_pages = 1;
    legacy.favorite = true;
    store.upsert_entry(legacy)?;
    assert_eq!(store.refresh_missing_metrics()?, 1);
    let repaired = store
        .list_entries()?
        .into_iter()
        .find(|e| e.book_id == e_pdf.book_id)
        .ok_or("missing repaired pdf")?;
    assert_eq!(repaired.total_pages, 2);
    assert_eq!(repaired.word_count, 6);
    assert!(repaired.favorite, "refresh must preserve user curation");

    // Direct negative witness for refresh_missing_metrics on corrupt catalog JSON.
    let corrupt_store = LibraryStore::open(tmp.path().join("corrupt-lib"))?;
    fs::write(
        corrupt_store.root_dir().join("library.json"),
        b"{not-valid-json",
    )?;
    assert!(corrupt_store.refresh_missing_metrics().is_err());

    let engine = RetrievalEngine::open_synced(&store)?;

    let pdf_pages = engine.page_index.list_pages(e_pdf.book_id.as_str());
    assert_eq!(pdf_pages.len(), 2);
    assert_eq!(pdf_pages[0].heading.as_deref(), Some("Page 1"));
    assert_eq!(pdf_pages[1].heading.as_deref(), Some("Page 2"));
    assert!(
        engine
            .page_index
            .get_page(&pdf_pages[0].page_uri)?
            .text
            .contains("Page One Prologue")
    );
    assert!(
        engine
            .page_index
            .get_page(&pdf_pages[1].page_uri)?
            .text
            .contains("Page Two Epilogue")
    );

    let epub_pages = engine.page_index.list_pages(e_epub.book_id.as_str());
    assert_eq!(epub_pages.len(), 2);
    assert_eq!(epub_pages[0].heading.as_deref(), Some("Opening Chapter"));
    assert_eq!(epub_pages[1].heading.as_deref(), Some("Closing Chapter"));
    assert!(
        engine
            .page_index
            .get_page(&epub_pages[0].page_uri)?
            .text
            .contains("First chapter narrative.")
    );
    assert!(
        !engine
            .page_index
            .get_page(&epub_pages[0].page_uri)?
            .text
            .contains("Second chapter resolution.")
    );
    Ok(())
}
