//! Single-binary Genesis OSM Edge (`genesis-osm`) integration and
//! Knowledge Object (KO v6.0) envelope builder, validator, and `bundle-load` exporter.
//!
//! Strictly obeys the Genesis OSM Edge downstream contract:
//! - Zero Cargo, git, path, or registry dependency on `genesis-osm*` or `gendb*` crates.
//! - Zero HTTP server or daemon in front of the store.
//! - Edge single-partition discipline (`partition_id >= 0x10000`, default `0x10000` / `65536`)
//!   and `object_id = 0` for OSD auto-generation.
//! - Full KO v6.0 schema identity (`https://tempext.ai/schemas/ko.v6.0.json`,
//!   `schema_version: "6.0"`, `kind: "TESKnowledgeObject"`) with deterministic KO ID
//!   derivation (`ko:{type}:{hex16}:{hex16}`), `metadata.domain_specific.loc`, and
//!   validated `schemas/object-classes/okf.schema.json` attributes.

mod bridge;
mod bundle_export;
mod ko_v6;
mod pages_okf;

pub use bridge::{
    OsmBundleLoadReport, OsmDoctorReport, OsmEdgeBridge, OsmEdgeConfig, resolve_genesis_osm_binary,
};
pub use bundle_export::{
    OsmBundleExportReport, export_entries_to_osm_bundle,
    export_entries_with_annotations_to_osm_bundle, export_store_to_osm_bundle,
};
pub use ko_v6::{build_ko_v6_envelope, derive_ko_id, validate_ko_v6_envelope};
pub use pages_okf::{
    OSM_DEFAULT_PAGE_OVERLAP_CHARS, OSM_DEFAULT_PAGE_SIZE_CHARS, OSM_MIN_PAGE_SIZE_CHARS,
    OsmIndexPagesReport, OsmIndexedPage, OsmOkfImportReport, OsmPageSyncReport,
};

use serde::{Deserialize, Serialize};

/// Canonical KO v6.0 JSON Schema URI (`schemas/ko.v6.0.json`).
pub const KO_V6_SCHEMA_URI: &str = "https://tempext.ai/schemas/ko.v6.0.json";
/// Canonical KO v6.0 kind marker.
pub const KO_V6_KIND: &str = "TESKnowledgeObject";
/// Canonical KO v6.0 schema version.
pub const KO_V6_SCHEMA_VERSION: &str = "6.0";
/// Default single application partition ID for Genesis OSM Edge (`0x10000` = `65536`).
pub const OSM_EDGE_DEFAULT_PARTITION: u64 = 0x10000;

/// Exact 41 allowed KO payload types defined in `schemas/ko.v6.0.json`.
pub const KO_ALLOWED_TYPES: &[&str] = &[
    "doc",
    "chunk",
    "pack_manifest",
    "commit",
    "decision",
    "dicom",
    "tensor",
    "finding",
    "report",
    "triple",
    "audit_log",
    "policy",
    "consent",
    "license",
    "contract",
    "certification",
    "attestation",
    "dicom_sr",
    "fhir_bundle",
    "hl7_message",
    "omop_record",
    "clinical_note",
    "lab_result",
    "audio",
    "video",
    "image",
    "waveform",
    "signal",
    "corpus",
    "dataset",
    "model_weights",
    "vocabulary",
    "ontology",
    "config",
    "secret",
    "key",
    "certificate",
    "metric",
    "lexeme",
    "etymology",
    "meaning",
];

/// Valid `ko_state` lifecycle values per `schemas/ko.v6.0.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum KoLifecycleState {
    /// Newly ingested, not yet verified.
    #[default]
    Unverified,
    /// Integrity and schema verified.
    Verified,
    /// Held for review.
    Quarantined,
    /// Logically erased (requires `tombstone_reason`).
    Tombstoned,
    /// Archived historical record.
    Archived,
}

/// `payload_pointer` section of a KO v6.0 envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoPayloadPointer {
    /// Storage scheme (`"osm"`, `"s3"`, `"file"`, or `"https"`).
    pub scheme: String,
    /// Partition or bucket identifier (required for `osm`, `s3`, `file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    /// Object ID or relative key (required for `osm`, `s3`, `file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// URI (required when `scheme == "https"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// 32-byte BLAKE3 content hash when content-addressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash_blake3: Option<Vec<u8>>,
}

/// `metadata.producer` object form (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoProducer {
    /// Producer name (`"ga-library"`).
    pub name: String,
    /// Producer version.
    pub version: String,
}

/// `metadata.license` section (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLicense {
    /// SPDX license expression or rights notice.
    pub spdx: String,
    /// Rights owner (optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// `metadata.provenance` section (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoProvenance {
    /// Source URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_uri: Option<String>,
    /// Source MIME media type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_mime: Option<String>,
    /// Lowercase 64-char hex SHA-256 of source bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Derivation lineage (`wasDerivedFrom`).
    #[serde(
        rename = "wasDerivedFrom",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub was_derived_from: Vec<String>,
    /// Generating workflow (`wasGeneratedBy`).
    #[serde(
        rename = "wasGeneratedBy",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub was_generated_by: Option<String>,
}

/// `metadata.internationalization` section (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoInternationalization {
    /// Language code matching `^[a-z]{2,3}(-[A-Z]{2})?$`.
    pub language: String,
}

/// `metadata.classification` section (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoClassification {
    /// Classification method (`"automated"` or `"manual"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Primary classification code (LC call number or department).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_code: Option<String>,
    /// Additional classification codes (DDC, BISAC, Thema).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// Subject tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// Author record inside `metadata.domain_specific.loc.authors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLocAuthor {
    /// Author display name.
    pub name: String,
    /// MARC21 relator role (`author`, `editor`, `compiler`, `creator`, `translator`, `illustrator`, `commentator`, `narrator`, `adapter`).
    pub role: String,
}

/// Subject heading inside `metadata.domain_specific.loc.subject_headings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLocSubject {
    /// Subject heading string.
    pub heading: String,
    /// Controlled authority (`LCSH`, `MeSH`, `AAT`, `TGM`).
    pub authority: String,
}

/// Publication imprint inside `metadata.domain_specific.loc.publication`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLocPublication {
    /// Place of publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Publisher or imprint name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Publication date string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Edition statement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
}

/// Series record inside `metadata.domain_specific.loc.series`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLocSeries {
    /// Series title.
    pub title: String,
    /// Optional volume number string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
}

/// Library of Congress bibliographic profile (`metadata.domain_specific.loc` in `schemas/ko.v6.0.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoLocProfile {
    /// Title of the work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Uniform title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniform_title: Option<String>,
    /// Authors with MARC21 roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<KoLocAuthor>,
    /// Library of Congress main/subclass code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lcc_class: Option<String>,
    /// Full LC call number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_number: Option<String>,
    /// Library of Congress Control Number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lccn: Option<String>,
    /// ISBN-13 / ISBN-10 identifiers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isbn: Vec<String>,
    /// Controlled subject headings (`LCSH`, `MeSH`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject_headings: Vec<KoLocSubject>,
    /// Series membership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<KoLocSeries>,
    /// Language code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Imprint details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<KoLocPublication>,
    /// Bibliographic and provenance notes (ASIN, DOI, OCLC, DDC).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// `metadata.domain_specific` container (`additionalProperties: false` in `schemas/ko.v6.0.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoDomainSpecific {
    /// Library of Congress bibliographic profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc: Option<KoLocProfile>,
}

/// `metadata` section of a KO v6.0 envelope (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoV6Metadata {
    /// Domain namespace (`"ga-library"`).
    pub domain: String,
    /// Producer descriptor.
    pub producer: KoProducer,
    /// Optional license block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<KoLicense>,
    /// Mandatory provenance block.
    pub provenance: KoProvenance,
    /// Optional internationalization block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internationalization: Option<KoInternationalization>,
    /// Optional classification block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<KoClassification>,
    /// Optional typed domain-specific profile (`loc`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_specific: Option<KoDomainSpecific>,
}

/// Self-describing Knowledge Object v6.0 envelope (`schemas/ko.v6.0.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KoV6Envelope {
    /// Permanent schema URI (`https://tempext.ai/schemas/ko.v6.0.json`).
    pub ko_schema: String,
    /// Kind marker (`TESKnowledgeObject`).
    pub kind: String,
    /// Schema version (`6.0`).
    pub schema_version: String,
    /// Deterministic 128-bit KO ID (`ko:{type}:{hex16}:{hex16}`).
    pub id: String,
    /// Version UUID/ULID.
    pub version_id: String,
    /// KO lifecycle state.
    pub ko_state: KoLifecycleState,
    /// Required when `ko_state == Tombstoned`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tombstone_reason: Option<String>,
    /// Lowercase 64-char hex SHA-256 of payload bytes.
    pub content_hash_sha256: String,
    /// IANA content type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Payload size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Creation timestamp (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Last update timestamp (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Segregation tag (`"library"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segregation_tag: Option<String>,
    /// Storage pointer (`osm` partition/object + BLAKE3 bytes).
    pub payload_pointer: KoPayloadPointer,
    /// Structured metadata, provenance, and LC bibliographic profile.
    pub metadata: KoV6Metadata,
}
