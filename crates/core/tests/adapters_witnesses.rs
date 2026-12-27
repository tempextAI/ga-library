//! Direct public-API & negative-path witness tests covering digital-publishing
//! metadata, LC Card Catalog notation, Google OKF, Obsidian Vault, store sync
//! registration, and Genesis OSM Edge boundaries.

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use ga_library_core::{
    BibliographicIds, ItemId, LcCallNumber, LibraryEntry, LibraryItemInput, LibraryStore,
    MediaFormat, OSM_EDGE_DEFAULT_PARTITION, ProvenanceRecord, PublishingMetadata,
    build_lc_catalog_card, export_store_to_okf_bundle, export_store_to_osm_bundle,
    extract_document_metadata, generate_lc_cutter, is_okf_bundle_dir, is_valid_asin,
    is_valid_isbn10, is_valid_isbn13, load_okf_manifest, load_okf_vault, lookup_lc_main_class,
    normalize_isbn, parse_opf_xml, resolve_entry_call_number, resolve_genesis_osm_binary,
    scan_okf_bundle, sync_okf_bundle_into_store,
};

#[test]
fn publishing_metadata_lc_catalog_okf_store_and_osm_witnesses()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;

    // 1. Metadata helpers & lossless merges
    assert_eq!(normalize_isbn("978-0-13-110362-7"), "9780131103627");
    assert!(is_valid_isbn13("978-0-13-110362-7"));
    assert!(!is_valid_isbn13("978-0-13-110362-0"));
    assert!(is_valid_isbn10("0-13-110362-8"));
    assert!(!is_valid_isbn10("0-13-110362-9"));
    assert!(is_valid_asin("B08N5WRWNW"));
    assert!(!is_valid_asin("BAD"));

    let mut base_ids = BibliographicIds::default();
    let fallback_ids = BibliographicIds {
        isbn_13: Some("9780131103627".to_string()),
        asin: Some("B08N5WRWNW".to_string()),
        ..Default::default()
    };
    base_ids.merge_missing_from(&fallback_ids);
    assert_eq!(base_ids.isbn_13.as_deref(), Some("9780131103627"));

    let mut pub_empty = PublishingMetadata::default();
    assert!(pub_empty.is_default_empty());
    let pub_full = PublishingMetadata {
        ids: fallback_ids,
        publisher: Some("Archival Press".to_string()),
        published_date: Some("2026-04-01".to_string()),
        ..Default::default()
    };
    pub_empty.merge_missing_from(&pub_full);
    assert!(!pub_empty.is_default_empty());
    assert_eq!(pub_empty.publisher.as_deref(), Some("Archival Press"));

    let mut prov_a = ProvenanceRecord::default();
    let prov_b = ProvenanceRecord::from_bytes(
        b"payload",
        Path::new("/tmp/doc.md"),
        MediaFormat::Markdown,
        "local-file",
    );
    prov_a.merge_preserved_from(&prov_b);
    assert_eq!(prov_a.source_sha256.len(), 64);

    // EPUB OPF extraction witness
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("META-INF/container.xml", opts)?;
        zw.write_all(
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        )?;
        zw.start_file("OEBPS/content.opf", opts)?;
        zw.write_all(
            br##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier id="uid">urn:uuid:11111111-2222-4333-8444-555555555555</dc:identifier>
    <dc:identifier opf:scheme="ISBN">978-0-13-110362-7</dc:identifier>
    <dc:identifier opf:scheme="ASIN">B08N5WRWNW</dc:identifier>
    <dc:title>The Art of Reading</dc:title>
    <dc:creator opf:role="aut">Donald Knuth</dc:creator>
    <dc:publisher>Archival Press</dc:publisher>
    <dc:date>2026-04-01</dc:date>
    <dc:subject id="s1">Systems</dc:subject>
    <meta refines="#s1" property="authority">LCSH</meta>
    <meta name="custom:tag" content="v1"/>
  </metadata>
</package>"##,
        )?;
        zw.finish()?;
    }
    let extracted = extract_document_metadata(
        &zip_buf.into_inner(),
        Path::new("/tmp/book.epub"),
        MediaFormat::Epub,
        "local-file",
    );
    assert_eq!(extracted.title.as_deref(), Some("The Art of Reading"));
    assert_eq!(
        extracted.publishing.ids.isbn_13.as_deref(),
        Some("9780131103627")
    );
    let mut opf_only = ga_library_core::ExtractedDocumentMetadata::default();
    parse_opf_xml(
        r#"<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>T</dc:title></metadata></package>"#,
        &mut opf_only,
    );
    assert_eq!(opf_only.title.as_deref(), Some("T"));

    // 2. LC Card Catalog helpers
    assert_eq!(lookup_lc_main_class("QA").map(|c| c.code), Some("Q"));
    let call = LcCallNumber::parse("QA76.73 .K68 2026").ok_or("parse call failed")?;
    assert_eq!(call.main_class_letter(), "Q");
    assert!(generate_lc_cutter("Donald Knuth").starts_with(".K"));

    let entry = LibraryEntry::from_input(LibraryItemInput {
        item_id: ItemId::from_bytes(b"witness"),
        title: "Systems Craft".to_string(),
        authors: vec!["Donald Knuth".to_string()],
        language: "en".to_string(),
        source_format: MediaFormat::Epub,
        source_path: PathBuf::from("/tmp/systems.epub"),
        file_size_bytes: 2048,
        word_count: 1000,
        section_count: 2,
        tags: vec!["rust".to_string()],
        collections: vec!["Specs".to_string()],
        lc_section: Some("Q".to_string()),
        call_number: None,
        source_origin: Some("local".to_string()),
        has_media_overlays: false,
        skin_id: "atelier-folio".to_string(),
        publishing: pub_empty,
        provenance: prov_a,
    });
    let resolved = resolve_entry_call_number(&entry);
    assert_eq!(resolved.main_class_letter(), "Q");
    assert!(
        build_lc_catalog_card(&entry)
            .render_text_card()
            .contains("Knuth, Donald.")
    );

    // 3. Store sync source registrations + direct Err witnesses
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let missing_dir = tmp.path().join("missing-dir");
    assert!(store.register_okf_bundle(&missing_dir, None).is_err());
    assert!(store.register_obsidian_vault(&missing_dir).is_err());
    assert!(store.register_osm_edge_store(tmp.path(), 1).is_err());
    assert!(store.register_osm_edge_store(tmp.path(), OSM_EDGE_DEFAULT_PARTITION)?);

    // 4. OKF manifest, vault, scan, sync, export positive & negative witnesses
    let bad_manifest = tmp.path().join("bad-okf.yaml");
    fs::write(&bad_manifest, "not_base: true\n")?;
    assert!(load_okf_manifest(&bad_manifest).is_err());
    assert!(load_okf_manifest(&tmp.path().join("absent.yaml")).is_err());

    let bad_vault = tmp.path().join("bad-vault.json");
    fs::write(&bad_vault, "{}")?;
    assert!(load_okf_vault(&bad_vault).is_err());
    assert!(load_okf_vault(&tmp.path().join("absent-vault.json")).is_err());

    assert!(scan_okf_bundle(&missing_dir).is_err());
    assert!(sync_okf_bundle_into_store(&store, &missing_dir, false).is_err());
    let blocker = tmp.path().join("file-blocker");
    fs::write(&blocker, b"x")?;
    assert!(export_store_to_okf_bundle(&store, &blocker, "Bad").is_err());

    let md = tmp.path().join("guide.md");
    fs::write(
        &md,
        "---\ntitle: \"Guide\"\nisbn: \"978-0-13-110362-7\"\nasin: \"B08N5WRWNW\"\n---\n# Guide\n\nBody.\n",
    )?;
    store.register_file(&md, None, None)?;

    let okf_dir = tmp.path().join("okf-out");
    let exp = export_store_to_okf_bundle(&store, &okf_dir, "Witness OKF")?;
    assert_eq!(exp.concepts_written, 1);
    assert!(is_okf_bundle_dir(&okf_dir));
    assert!(load_okf_manifest(&exp.manifest_path).is_ok());
    assert!(scan_okf_bundle(&okf_dir)?.is_valid());

    let vault_json = tmp.path().join("okf-vault.json");
    fs::write(
        &vault_json,
        format!(
            r#"{{"okf_vault_version":"0.1","name":"WitnessVault","bundles":[{{"path":"{}"}}]}}"#,
            okf_dir.display()
        ),
    )?;
    assert_eq!(load_okf_vault(&vault_json)?.bundles.len(), 1);
    assert_eq!(
        sync_okf_bundle_into_store(&store, tmp.path(), true)?.concepts_indexed,
        1
    );

    // 5. OSM Edge export + binary resolver check
    let osm_out = tmp.path().join("osm-bundle");
    assert_eq!(
        export_store_to_osm_bundle(&store, &osm_out, OSM_EDGE_DEFAULT_PARTITION)?.node_count,
        2
    );
    let _bin_check = resolve_genesis_osm_binary();
    Ok(())
}
