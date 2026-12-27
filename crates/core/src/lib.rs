//! `ga-library-core`: L0–L1 pure-Rust universal local-first library catalog,
//! digital-publishing bibliographic metadata & provenance engine, optional
//! Library of Congress Card Catalog notation & 21-class schedule, Google OKF
//! bundle adapter, Obsidian Vault adapter, single-binary Genesis OSM Edge
//! (KO v6.0) bridge, flexible multi-facet Bookshelf engine, OPDS 1.2 Atom XML
//! feed, and KOReader `kosync` progress sync store.
//!
//! Designed for reuse and extension across Genesis desktop, terminal, and server
//! applications with `#![forbid(unsafe_code)]`, zero panics, and zero GPU or
//! windowing dependencies.

pub mod annotations;
pub mod bookshelf;
pub mod covers;
pub mod error;
pub mod frontmatter;
pub mod io_util;
pub mod item;
pub mod keybindings;
pub mod lc_catalog;
pub mod lc_taxonomy;
pub mod menu_model;
pub mod metadata;
pub mod obsidian;
mod obsidian_export;
pub mod okf;
pub mod openers;
pub mod osm_edge;
pub mod reading_bag;
pub mod retrieval;
pub mod settings;
pub mod settings_store;
pub mod store;
pub mod sync;
pub mod tools;
pub mod watch;

pub use menu_model as genesis_menu_model;
pub use settings_store as genesis_settings;

pub use annotations::{
    ANNOTATIONS_SCHEMA_VERSION, AnnotationColor, AnnotationFilter, AnnotationInput, AnnotationKind,
    AnnotationRecord, AnnotationStore, MAX_ANNOTATION_NOTE_CHARS, MAX_ANNOTATION_QUOTE_CHARS,
    group_annotations_by_item, render_annotations_markdown_section,
    render_annotations_obsidian_callouts, validate_annotation_page_uri,
};
pub use bookshelf::{
    BookshelfCategory, BookshelfFilter, BookshelfSnapshot, BookshelfSort, BookshelfStatus,
    BookshelfViewMode, filter_bookshelf,
};
pub use covers::{
    CachedCover, CoverImage, MAX_COVER_BYTES, detect_image_type, extract_cover_image,
    format_supports_embedded_cover,
};
pub use error::LibraryError;
pub use frontmatter::{
    extract_first_h1, hex_encode_lower, parse_yaml_mapping, sha256_hex, split_frontmatter,
    yaml_get_str, yaml_get_value, yaml_quote, yaml_value_as_string_list,
};
pub use io_util::{
    MAX_DOCUMENT_READ_BYTES, MAX_JSON_STORE_BYTES, blake3_optional_file_streaming,
    read_bytes_bounded, read_optional_bytes_bounded, read_optional_to_string_bounded,
    read_to_string_bounded,
};
pub use item::{ItemId, LibraryItemInput, MediaFormat, SUPPORTED_ITEM_EXTENSIONS};
pub use keybindings::{
    KeyBindingDescriptor, build_library_menu_spec, default_keybindings, effective_keybindings,
    resolve_keybinding,
};
pub use lc_catalog::{
    FULL_LC_MAIN_CLASSES, LcCallNumber, LcCatalogCard, LcMainClass, build_lc_catalog_card,
    generate_lc_cutter, lc_class_to_salon_department, lookup_lc_main_class,
    resolve_entry_call_number,
};
pub use lc_taxonomy::{
    CANONICAL_LOC_SECTIONS, LC_TAXONOMY_VERSION, LcCustomCollection, LcDiscoveredDoc,
    LcLibraryFiling, LcLibraryFolder, LcTaxonomyStore, LocSectionInfo, classify_lc_section,
    configured_lc_document_roots, configured_lc_taxonomy_path, discover_lc_docs_in_roots,
    is_valid_lc_section, lc_call_prefix, load_lc_taxonomy, normalize_lc_section,
};
pub use menu_model::{MenuPlatform, MenuSpec};
pub use metadata::{
    BibliographicIds, Contributor, ExtractedDocumentMetadata, ProvenanceRecord, PublishingMetadata,
    SeriesInfo, SubjectHeading, SubjectScheme, extract_document_metadata, is_valid_asin,
    is_valid_isbn10, is_valid_isbn13, normalize_isbn, parse_opf_xml,
};
pub use obsidian::{
    ObsidianCanvas, ObsidianExportReport, ObsidianLink, ObsidianNote, ObsidianSyncReport,
    ObsidianVaultInfo, ObsidianVaultScan, export_entries_to_obsidian_vault,
    export_entries_with_annotations_to_obsidian_vault, export_store_to_obsidian_vault,
    is_obsidian_vault_dir, scan_obsidian_vault, sync_obsidian_vault_into_store,
};
pub use okf::{
    OkfBundleScan, OkfConceptDocument, OkfDiagnostic, OkfExportReport, OkfHashStatus, OkfLifecycle,
    OkfManifest, OkfObjectAttributes, OkfObjectKind, OkfRootConfig, OkfSyncReport, OkfTypeConfig,
    OkfVaultBundleRef, OkfVaultManifest, export_entries_to_okf_bundle,
    export_entries_with_annotations_to_okf_bundle, export_store_to_okf_bundle, is_okf_bundle_dir,
    load_okf_manifest, load_okf_vault, scan_okf_bundle, sync_okf_bundle_into_store,
};
pub use openers::{
    DEFAULT_GENESIS_APPS_DIR_NAME, DEFAULT_OPENER_APP, GA_LIBRARY_BUNDLE_ID, GA_READER_BUNDLE_ID,
    OPENER_PRESET_APPS, OPENER_SETTINGS_SCHEMA_VERSION, OpenerLaunchSpec, OpenerSettings,
    PrimaryDocumentType, QUIET_NOTES_BUNDLE_ID, SYSTEM_DEFAULT_OPENER,
    default_genesis_apps_dir_from, is_valid_bundle_id, known_macos_bundle_id,
    lookup_launch_services_bundles, macos_app_env_keys, resolve_macos_app_bundle,
    resolve_macos_app_bundle_with_sources,
};
pub use osm_edge::{
    KO_ALLOWED_TYPES, KO_V6_KIND, KO_V6_SCHEMA_URI, KO_V6_SCHEMA_VERSION, KoClassification,
    KoDomainSpecific, KoInternationalization, KoLicense, KoLifecycleState, KoLocAuthor,
    KoLocProfile, KoLocPublication, KoLocSeries, KoLocSubject, KoPayloadPointer, KoProducer,
    KoProvenance, KoV6Envelope, KoV6Metadata, OSM_DEFAULT_PAGE_OVERLAP_CHARS,
    OSM_DEFAULT_PAGE_SIZE_CHARS, OSM_EDGE_DEFAULT_PARTITION, OSM_MIN_PAGE_SIZE_CHARS,
    OsmBundleExportReport, OsmBundleLoadReport, OsmDoctorReport, OsmEdgeBridge, OsmEdgeConfig,
    OsmIndexPagesReport, OsmIndexedPage, OsmOkfImportReport, OsmPageSyncReport,
    build_ko_v6_envelope, derive_ko_id, export_entries_to_osm_bundle,
    export_entries_with_annotations_to_osm_bundle, export_store_to_osm_bundle,
    resolve_genesis_osm_binary, validate_ko_v6_envelope,
};
pub use reading_bag::{
    AgentContextPack, ContextPackPassage, ContextPackSource, DEFAULT_CONTEXT_PACK_BUDGET_CHARS,
    DEFAULT_READING_BAG_NAME, READING_BAG_SCHEMA_VERSION, ReadingBag, ReadingBagStore,
    normalize_reading_bag_name,
};
pub use retrieval::{
    Bm25DocumentMeta, Bm25Hit, Bm25Index, CasEntry, CasIndex, CasIntegrityStatus, CasVerifyReport,
    DEFAULT_BM25_B, DEFAULT_BM25_K1, DEFAULT_PAGE_OVERLAP_CHARS, DEFAULT_PAGE_SIZE_HINT,
    DEFAULT_RRF_K, EmbeddingProvenance, EmbeddingProvider, GraphEdge, GraphNeighbor, GraphNode,
    GraphNodeKind, GraphProximityHit, KnowledgeGraph, PageIndex, PageIndexConfig, PageOutlineItem,
    PageRecord, REL_AUTHORED_BY, REL_CLASSIFIED_AS, REL_DERIVED_FROM, REL_HAS_SUBJECT, REL_PART_OF,
    REL_REFERENCES, RetrievalEngine, RetrievalIndexStats, RetrievalMode, RetrievalSyncDelta,
    RetrieveHit, RetrieveRequest, RetrieveResponse, RrfFusedHit, RrfRankedList, VectorHit,
    VectorIndex, VectorMetric, VectorRecord, VectorUpsertInput, extract_excerpt,
    extract_indexable_text, extract_pdf_pages, extract_pdf_plain_text, fuse_rrf,
    looks_like_cas_query, short_doc_slug, tokenize,
};
pub use settings::{
    APP_ID, Api, FEATURED_THEMES, FONT_PRESETS, FONT_SIZE_DEFAULT_PT, FONT_SIZE_MAX_PT,
    FONT_SIZE_MIN_PT, LibraryAppSettings, LibraryThemeDescriptor, LibraryTypographySettings,
    THEME_ESPRESSO_OAK, THEME_PINE_SLATE, ThemeMode, available_themes, is_forbidden_google_font,
    is_valid_theme_name, validate_non_google_font,
};
pub use store::{
    CatalogRemoveReport, LibraryEntry, LibraryMetadataPatch, LibraryStore, LibrarySummary,
    LibrarySyncSource, ReadingInsights, SavedItemState, now_epoch_secs,
};
pub use sync::{
    KosyncAck, KosyncProgress, OpdsFeedItem, build_opds_feed, build_opds_feed_with_covers,
    get_kosync_progress, parse_opds_catalog_xml, put_kosync_progress,
};
pub use tools::{LibraryToolDescriptor, invoke_library_tool, list_library_tools};
pub use watch::{
    BundleStamp, DEFAULT_WATCH_INTERVAL_SECS, FileStamp, MAX_WATCH_INGEST_PER_TICK,
    MAX_WATCH_INTERVAL_SECS, MIN_WATCH_INTERVAL_SECS, WatchSnapshot, WatchTickReport,
    clamp_watch_interval_secs,
};

/// Crate version string.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
