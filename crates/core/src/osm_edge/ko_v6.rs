//! KO v6.0 envelope derivation, builder, and validator for Genesis OSM Edge.

use sha2::{Digest, Sha256};

use crate::error::LibraryError;
use crate::frontmatter::{hex_encode_lower, sha256_hex};
use crate::item::MediaFormat;
use crate::lc_catalog::resolve_entry_call_number;
use crate::metadata::SubjectScheme;
use crate::okf::epoch_to_iso_date;
use crate::store::{LibraryEntry, now_epoch_secs};

use super::*;

/// Derive a deterministic KO v6.0 identifier (`ko:{type}:{hex16}:{hex16}`) matching
/// `docs/architecture/KO_IDENTITY.md` §2.2.
pub fn derive_ko_id(ko_type: &str, payload: &[u8]) -> Result<String, LibraryError> {
    if !KO_ALLOWED_TYPES.contains(&ko_type) {
        return Err(LibraryError::InvalidInput {
            context: "derive_ko_id".to_string(),
            reason: format!("KO type '{ko_type}' is not in KO v6.0 KO_ALLOWED_TYPES"),
        });
    }
    let content_hash = blake3::hash(payload);
    let mut b3_input = Vec::with_capacity(ko_type.len() + 32);
    b3_input.extend_from_slice(ko_type.as_bytes());
    b3_input.extend_from_slice(content_hash.as_bytes());
    let b3_full = hex_encode_lower(blake3::hash(&b3_input).as_bytes());
    let hex1: String = b3_full.chars().take(16).collect();

    let mut sha = Sha256::new();
    sha.update((payload.len() as u64).to_le_bytes());
    sha.update(content_hash.as_bytes());
    let sha_out = sha.finalize();
    let sha_full = hex_encode_lower(&sha_out);
    let hex2: String = sha_full.chars().take(16).collect();

    Ok(format!("ko:{ko_type}:{hex1}:{hex2}"))
}

/// Build a schema-valid [`KoV6Envelope`] from a [`LibraryEntry`] and its payload bytes.
pub fn build_ko_v6_envelope(
    entry: &LibraryEntry,
    payload: &[u8],
    partition_id: u64,
) -> Result<KoV6Envelope, LibraryError> {
    if partition_id < OSM_EDGE_DEFAULT_PARTITION {
        return Err(LibraryError::InvalidInput {
            context: "build_ko_v6_envelope".to_string(),
            reason: format!(
                "partition_id {partition_id} is below T10 minimum user partition {OSM_EDGE_DEFAULT_PARTITION}"
            ),
        });
    }
    let ko_type = ko_type_for_format(entry.source_format);
    let id = derive_ko_id(ko_type, payload)?;
    let content_hash_sha256 = if !entry.provenance.source_sha256.is_empty()
        && is_lower_hex_64(&entry.provenance.source_sha256)
    {
        entry.provenance.source_sha256.clone()
    } else {
        sha256_hex(payload)
    };
    let blake3_bytes = blake3::hash(payload).as_bytes().to_vec();
    let version_id = deterministic_uuid_v4_shaped(&blake3_bytes);
    let now_iso = format!("{}T00:00:00Z", epoch_to_iso_date(now_epoch_secs()));

    let call = resolve_entry_call_number(entry);
    let mut isbns = Vec::new();
    if let Some(v) = &entry.publishing.ids.isbn_13 {
        isbns.push(v.clone());
    }
    if let Some(v) = &entry.publishing.ids.isbn_10 {
        isbns.push(v.clone());
    }

    let mut loc_authors = Vec::new();
    if !entry.publishing.contributors.is_empty() {
        for c in &entry.publishing.contributors {
            loc_authors.push(KoLocAuthor {
                name: c.name.clone(),
                role: normalize_ko_loc_author_role(&c.role).to_string(),
            });
        }
    } else {
        for a in &entry.authors {
            loc_authors.push(KoLocAuthor {
                name: a.clone(),
                role: "author".to_string(),
            });
        }
    }

    let mut loc_subjects = Vec::with_capacity(entry.publishing.subjects.len());
    for s in &entry.publishing.subjects {
        let auth = match s.scheme {
            SubjectScheme::Mesh => "MeSH",
            _ => "LCSH",
        };
        loc_subjects.push(KoLocSubject {
            heading: s.heading.clone(),
            authority: auth.to_string(),
        });
    }

    let mut notes = Vec::new();
    if let Some(asin) = &entry.publishing.ids.asin {
        notes.push(format!("ASIN:{asin}"));
    }
    if let Some(doi) = &entry.publishing.ids.doi {
        notes.push(format!("DOI:{doi}"));
    }
    if let Some(oclc) = &entry.publishing.ids.oclc {
        notes.push(format!("OCLC:{oclc}"));
    }
    if let Some(ddc) = &entry.publishing.dewey_decimal {
        notes.push(format!("DDC:{ddc}"));
    }
    if let Some(epub_uid) = &entry.publishing.ids.epub_unique_id {
        notes.push(format!("EPUB-UID:{epub_uid}"));
    }

    let publication = if entry.publishing.publisher.is_some()
        || entry.publishing.published_date.is_some()
        || entry.publishing.publication_place.is_some()
        || entry.publishing.edition.is_some()
    {
        Some(KoLocPublication {
            place: entry.publishing.publication_place.clone(),
            publisher: entry.publishing.publisher.clone(),
            date: entry.publishing.published_date.clone(),
            edition: entry.publishing.edition.clone(),
        })
    } else {
        None
    };

    let series = entry.publishing.series.as_ref().map(|s| KoLocSeries {
        title: s.name.clone(),
        number: s.position.clone(),
    });

    let mut class_codes = Vec::with_capacity(
        usize::from(entry.publishing.dewey_decimal.is_some())
            + entry.publishing.bisac_codes.len()
            + entry.publishing.thema_codes.len(),
    );
    if let Some(ddc) = &entry.publishing.dewey_decimal {
        class_codes.push(format!("DDC:{ddc}"));
    }
    for b in &entry.publishing.bisac_codes {
        class_codes.push(format!("BISAC:{b}"));
    }
    for t in &entry.publishing.thema_codes {
        class_codes.push(format!("THEMA:{t}"));
    }

    let lang = normalize_ko_language(&entry.publishing.language);
    let license = entry.publishing.rights.as_ref().map(|r| KoLicense {
        spdx: r.clone(),
        owner: entry.publishing.publisher.clone(),
    });

    let envelope = KoV6Envelope {
        ko_schema: KO_V6_SCHEMA_URI.to_string(),
        kind: KO_V6_KIND.to_string(),
        schema_version: KO_V6_SCHEMA_VERSION.to_string(),
        id,
        version_id,
        ko_state: KoLifecycleState::Verified,
        tombstone_reason: None,
        content_hash_sha256: content_hash_sha256.clone(),
        content_type: Some(entry.source_format.mime_type().to_string()),
        size_bytes: Some(payload.len() as u64),
        created_at: Some(now_iso.clone()),
        updated_at: Some(now_iso),
        segregation_tag: Some("library".to_string()),
        payload_pointer: KoPayloadPointer {
            scheme: "osm".to_string(),
            bucket: Some(partition_id.to_string()),
            key: Some("0".to_string()),
            uri: None,
            content_hash_blake3: Some(blake3_bytes),
        },
        metadata: KoV6Metadata {
            domain: "ga-library".to_string(),
            producer: KoProducer {
                name: "ga-library".to_string(),
                version: crate::VERSION.to_string(),
            },
            license,
            provenance: KoProvenance {
                source_uri: entry
                    .provenance
                    .source_uri
                    .clone()
                    .or_else(|| Some(format!("file://{}", entry.source_path.display()))),
                source_mime: Some(entry.source_format.mime_type().to_string()),
                source_sha256: Some(content_hash_sha256),
                was_derived_from: entry.provenance.lineage.clone(),
                was_generated_by: Some(format!("ga-library/{}", crate::VERSION)),
            },
            internationalization: Some(KoInternationalization {
                language: lang.clone(),
            }),
            classification: Some(KoClassification {
                method: Some("automated".to_string()),
                primary_code: Some(call.format_single_line()),
                codes: class_codes,
                tags: entry.tags.clone(),
            }),
            domain_specific: Some(KoDomainSpecific {
                loc: Some(KoLocProfile {
                    title: Some(entry.title.clone()),
                    uniform_title: entry.publishing.uniform_title.clone(),
                    authors: loc_authors,
                    lcc_class: Some(call.class_letters.clone()),
                    call_number: Some(call.format_single_line()),
                    lccn: entry.publishing.ids.lccn.clone(),
                    isbn: isbns,
                    subject_headings: loc_subjects,
                    series,
                    language: Some(lang),
                    publication,
                    notes,
                }),
            }),
        },
    };
    validate_ko_v6_envelope(&envelope)?;
    Ok(envelope)
}

/// Validate a [`KoV6Envelope`] strictly against `schemas/ko.v6.0.json` contract rules.
pub fn validate_ko_v6_envelope(env: &KoV6Envelope) -> Result<(), LibraryError> {
    if env.ko_schema != KO_V6_SCHEMA_URI {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: format!(
                "ko_schema must equal '{KO_V6_SCHEMA_URI}' (got '{}')",
                env.ko_schema
            ),
        });
    }
    if env.kind != KO_V6_KIND {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: format!("kind must equal '{KO_V6_KIND}' (got '{}')", env.kind),
        });
    }
    if env.schema_version != KO_V6_SCHEMA_VERSION {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: format!(
                "schema_version must equal '{KO_V6_SCHEMA_VERSION}' (got '{}')",
                env.schema_version
            ),
        });
    }
    validate_ko_id_format(&env.id)?;
    if !is_valid_version_id(&env.version_id) {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: format!(
                "version_id '{}' is neither a 26-char ULID nor canonical UUID",
                env.version_id
            ),
        });
    }
    if !is_lower_hex_64(&env.content_hash_sha256) {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: "content_hash_sha256 must be 64 lowercase hexadecimal chars".to_string(),
        });
    }
    if env.ko_state == KoLifecycleState::Tombstoned && env.tombstone_reason.is_none() {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: "TOMBSTONED KO must specify tombstone_reason".to_string(),
        });
    }
    match env.payload_pointer.scheme.as_str() {
        "osm" | "s3" | "file" => {
            if env
                .payload_pointer
                .bucket
                .as_deref()
                .is_none_or(str::is_empty)
                || env.payload_pointer.key.as_deref().is_none_or(str::is_empty)
            {
                return Err(LibraryError::Format {
                    context: "validate_ko_v6_envelope".to_string(),
                    reason: "payload_pointer with scheme osm/s3/file requires bucket and key"
                        .to_string(),
                });
            }
        }
        "https" => {
            if env.payload_pointer.uri.as_deref().is_none_or(str::is_empty) {
                return Err(LibraryError::Format {
                    context: "validate_ko_v6_envelope".to_string(),
                    reason: "payload_pointer with scheme https requires uri".to_string(),
                });
            }
        }
        other => {
            return Err(LibraryError::Format {
                context: "validate_ko_v6_envelope".to_string(),
                reason: format!("unsupported payload_pointer.scheme '{other}'"),
            });
        }
    }
    if let Some(b3) = &env.payload_pointer.content_hash_blake3
        && b3.len() != 32
    {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: format!("content_hash_blake3 must be 32 bytes (got {})", b3.len()),
        });
    }
    if env.metadata.domain.trim().is_empty() || env.metadata.producer.name.trim().is_empty() {
        return Err(LibraryError::Format {
            context: "validate_ko_v6_envelope".to_string(),
            reason: "metadata.domain and metadata.producer.name must be non-empty".to_string(),
        });
    }
    Ok(())
}

fn ko_type_for_format(format: MediaFormat) -> &'static str {
    match format {
        MediaFormat::Audiobook | MediaFormat::Daisy => "audio",
        MediaFormat::Cbz | MediaFormat::DiViNa => "image",
        MediaFormat::ObsidianCanvas => "dataset",
        _ => "doc",
    }
}

fn validate_ko_id_format(id: &str) -> Result<(), LibraryError> {
    let parts: Vec<&str> = id.split(':').collect();
    if parts.len() != 4
        || parts[0] != "ko"
        || !KO_ALLOWED_TYPES.contains(&parts[1])
        || !is_lower_hex_16(parts[2])
        || !is_lower_hex_16(parts[3])
    {
        return Err(LibraryError::Format {
            context: "validate_ko_id_format".to_string(),
            reason: format!("KO id '{id}' does not match ko:{{allowed_type}}:{{hex16}}:{{hex16}}"),
        });
    }
    Ok(())
}

fn is_lower_hex_16(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_lower_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_version_id(v: &str) -> bool {
    let b = v.as_bytes();
    if b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    {
        return true;
    }
    b.len() == 26
        && b.iter()
            .all(|c| matches!(c, b'0'..=b'9' | b'A'..=b'H' | b'J'..=b'K' | b'M'..=b'N' | b'P'..=b'T' | b'V'..=b'Z'))
}

fn deterministic_uuid_v4_shaped(b3: &[u8]) -> String {
    let mut bytes = [0u8; 16];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = b3.get(i).copied().unwrap_or(0);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex_encode_lower(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn normalize_ko_loc_author_role(role: &str) -> &'static str {
    const KNOWN_ROLES: [(&str, &str); 8] = [
        ("editor", "editor"),
        ("compiler", "compiler"),
        ("creator", "creator"),
        ("translator", "translator"),
        ("illustrator", "illustrator"),
        ("commentator", "commentator"),
        ("narrator", "narrator"),
        ("adapter", "adapter"),
    ];
    let trimmed = role.trim();
    KNOWN_ROLES
        .iter()
        .find_map(|&(key, val)| trimmed.eq_ignore_ascii_case(key).then_some(val))
        .unwrap_or("author")
}

fn normalize_ko_language(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((lang, region)) = trimmed.split_once('-') {
        let l = lang.to_ascii_lowercase();
        let r = region.to_ascii_uppercase();
        if (2..=3).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_lowercase())
            && r.len() == 2
            && r.bytes().all(|b| b.is_ascii_uppercase())
        {
            return format!("{l}-{r}");
        }
    }
    let l = trimmed.to_ascii_lowercase();
    if (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()) {
        l
    } else {
        "en".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, LibraryItemInput};
    use crate::metadata::{BibliographicIds, PublishingMetadata};
    use std::path::PathBuf;

    #[test]
    fn ko_v6_envelope_and_id_validators_enforce_contract() -> Result<(), Box<dyn std::error::Error>>
    {
        let payload = b"Deterministic KO v6.0 library payload";
        let id1 = derive_ko_id("doc", payload)?;
        let id2 = derive_ko_id("doc", payload)?;
        assert_eq!(id1, id2);
        assert!(derive_ko_id("okf", payload).is_err());
        assert!(validate_ko_id_format("bad-id").is_err());
        assert!(validate_ko_id_format("ko:okf:0123456789abcdef:0123456789abcdef").is_err());

        let entry = LibraryEntry::from_input(LibraryItemInput {
            item_id: ItemId::from_bytes(payload),
            title: "OSM Edge Guide".to_string(),
            authors: vec!["Tempext Corporation".to_string()],
            language: "en-US".to_string(),
            source_format: MediaFormat::Epub,
            source_path: PathBuf::from("/tmp/osm-guide.epub"),
            file_size_bytes: payload.len() as u64,
            word_count: 500,
            section_count: 3,
            tags: vec!["osm-edge".to_string()],
            collections: vec!["Specs".to_string()],
            lc_section: Some("T".to_string()),
            call_number: Some("TK5105 .T46 2026".to_string()),
            source_origin: Some("local".to_string()),
            has_media_overlays: false,
            skin_id: "atelier-folio".to_string(),
            publishing: PublishingMetadata {
                ids: BibliographicIds {
                    isbn_13: Some("9780131103627".to_string()),
                    asin: Some("B08N5WRWNW".to_string()),
                    ..Default::default()
                },
                publisher: Some("Tempext Press".to_string()),
                published_date: Some("2026-06-01".to_string()),
                language: "en-US".to_string(),
                ..Default::default()
            },
            provenance: Default::default(),
        });

        let mut env = build_ko_v6_envelope(&entry, payload, OSM_EDGE_DEFAULT_PARTITION)?;
        assert_eq!(env.ko_schema, KO_V6_SCHEMA_URI);
        assert!(validate_ko_v6_envelope(&env).is_ok());
        assert!(build_ko_v6_envelope(&entry, payload, 1).is_err());

        env.ko_state = KoLifecycleState::Tombstoned;
        assert!(validate_ko_v6_envelope(&env).is_err());
        env.tombstone_reason = Some("superseded".to_string());
        assert!(validate_ko_v6_envelope(&env).is_ok());

        env.ko_schema = "https://example.com/bad.json".to_string();
        assert!(validate_ko_v6_envelope(&env).is_err());
        Ok(())
    }
}
