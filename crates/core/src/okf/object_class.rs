//! Genesis `schemas/object-classes/okf.schema.json` four-kind attribute contract & validator.

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;

/// The four canonical Genesis OKF storage object kinds (`schemas/object-classes/okf.schema.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OkfObjectKind {
    /// Root descriptor for one portable knowledge bundle.
    Bundle,
    /// Canonical note or concept document.
    Concept,
    /// Binary or document asset (PDF, image, dataset).
    Asset,
    /// Bounded ingest/export evidence token (forbids `path`, `type`, `profile`).
    Receipt,
}

impl OkfObjectKind {
    /// Wire string required for `class.okf.kind`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bundle => "bundle",
            Self::Concept => "concept",
            Self::Asset => "asset",
            Self::Receipt => "receipt",
        }
    }

    /// Parse a kind string (`bundle`, `concept`, `asset`, `receipt`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bundle" => Some(Self::Bundle),
            "concept" => Some(Self::Concept),
            "asset" => Some(Self::Asset),
            "receipt" => Some(Self::Receipt),
            _ => None,
        }
    }
}

/// Lifecycle state for the Genesis `okf` object class (`draft -> active -> archived`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OkfLifecycle {
    /// Draft / work-in-progress.
    Draft,
    /// Active published concept/bundle/asset/receipt.
    #[default]
    Active,
    /// Archived historical version.
    Archived,
}

impl OkfLifecycle {
    /// Wire string required for `object.lifecycle`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }
}

/// Validated `object.class=okf` attribute bundle conforming to `schemas/object-classes/okf.schema.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfObjectAttributes {
    /// One of the four ruled OKF kinds.
    pub kind: OkfObjectKind,
    /// Lifecycle state (`draft`, `active`, `archived`).
    pub lifecycle: OkfLifecycle,
    /// `class.okf.bundle_id` (1..=128 bytes, no whitespace).
    pub bundle_id: Option<String>,
    /// `class.okf.concept_id` (1..=256 bytes, no whitespace).
    pub concept_id: Option<String>,
    /// `class.okf.type` (1..=64 bytes, no whitespace).
    pub doc_type: Option<String>,
    /// `class.okf.path` (root-relative `/...`, <=1024 bytes, no empty/`.`/`..` components).
    pub path: Option<String>,
    /// `class.okf.profile` (e.g. `"1.0"`).
    pub profile: Option<String>,
    /// `class.okf.content_hash` (64 lowercase hex SHA-256 characters).
    pub content_hash: Option<String>,
}

impl OkfObjectAttributes {
    /// Validate strictly against `schemas/object-classes/okf.schema.json`.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if let Some(bid) = &self.bundle_id {
            validate_bounded_token("class.okf.bundle_id", bid, 128)?;
        }
        if let Some(cid) = &self.concept_id {
            validate_bounded_token("class.okf.concept_id", cid, 256)?;
        }
        if let Some(dt) = &self.doc_type {
            validate_bounded_token("class.okf.type", dt, 64)?;
        }
        if let Some(p) = &self.path {
            validate_okf_path(p)?;
        }
        if let Some(prof) = &self.profile {
            validate_okf_profile(prof)?;
        }
        if let Some(hash) = &self.content_hash {
            validate_sha256_lower(hash)?;
        }

        match self.kind {
            OkfObjectKind::Bundle => {
                require_present("class.okf.bundle_id", &self.bundle_id)?;
                require_present("class.okf.profile", &self.profile)?;
                require_present("class.okf.path", &self.path)?;
            }
            OkfObjectKind::Concept => {
                require_present("class.okf.concept_id", &self.concept_id)?;
                require_present("class.okf.type", &self.doc_type)?;
                require_present("class.okf.path", &self.path)?;
                require_present("class.okf.content_hash", &self.content_hash)?;
            }
            OkfObjectKind::Asset => {
                require_present("class.okf.bundle_id", &self.bundle_id)?;
                require_present("class.okf.path", &self.path)?;
                require_present("class.okf.content_hash", &self.content_hash)?;
            }
            OkfObjectKind::Receipt => {
                require_present("class.okf.bundle_id", &self.bundle_id)?;
                if self.path.is_some() || self.doc_type.is_some() || self.profile.is_some() {
                    return Err(LibraryError::InvalidInput {
                        context: "OkfObjectAttributes::validate".to_string(),
                        reason: "OKF receipt kind must not carry class.okf.path, class.okf.type, or class.okf.profile".to_string(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Emit deterministic `(key, value)` pairs for `genesis-osm create --attr key=value`.
    pub fn to_attr_pairs(&self) -> Result<Vec<(String, String)>, LibraryError> {
        self.validate()?;
        let mut pairs = vec![
            ("object.class".to_string(), "okf".to_string()),
            (
                "object.lifecycle".to_string(),
                self.lifecycle.as_str().to_string(),
            ),
            ("class.okf.kind".to_string(), self.kind.as_str().to_string()),
        ];
        if let Some(v) = &self.bundle_id {
            pairs.push(("class.okf.bundle_id".to_string(), v.clone()));
        }
        if let Some(v) = &self.concept_id {
            pairs.push(("class.okf.concept_id".to_string(), v.clone()));
        }
        if let Some(v) = &self.doc_type {
            pairs.push(("class.okf.type".to_string(), v.clone()));
        }
        if let Some(v) = &self.path {
            pairs.push(("class.okf.path".to_string(), v.clone()));
        }
        if let Some(v) = &self.profile {
            pairs.push(("class.okf.profile".to_string(), v.clone()));
        }
        if let Some(v) = &self.content_hash {
            pairs.push(("class.okf.content_hash".to_string(), v.clone()));
        }
        Ok(pairs)
    }
}

fn validate_bounded_token(field: &str, value: &str, max_len: usize) -> Result<(), LibraryError> {
    if value.is_empty()
        || value.len() > max_len
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(LibraryError::InvalidInput {
            context: "validate_okf_token".to_string(),
            reason: format!("{field} must be 1..={max_len} non-whitespace bytes (got {value:?})"),
        });
    }
    Ok(())
}

fn validate_okf_path(path: &str) -> Result<(), LibraryError> {
    if path.len() < 2 || path.len() > 1024 || !path.starts_with('/') || path.ends_with('/') {
        return Err(LibraryError::InvalidInput {
            context: "validate_okf_path".to_string(),
            reason: format!("class.okf.path must be root-relative '/...': {path:?}"),
        });
    }
    for seg in path[1..].split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(LibraryError::InvalidInput {
                context: "validate_okf_path".to_string(),
                reason: format!("class.okf.path contains invalid segment: {path:?}"),
            });
        }
    }
    Ok(())
}

fn validate_okf_profile(profile: &str) -> Result<(), LibraryError> {
    let valid = profile.split_once('.').is_some_and(|(maj, min)| {
        !maj.is_empty()
            && !min.is_empty()
            && maj.bytes().all(|b| b.is_ascii_digit())
            && min.bytes().all(|b| b.is_ascii_digit())
    });
    if !valid || profile.len() > 32 {
        return Err(LibraryError::InvalidInput {
            context: "validate_okf_profile".to_string(),
            reason: format!("class.okf.profile must match major.minor (got {profile:?})"),
        });
    }
    Ok(())
}

fn validate_sha256_lower(hash: &str) -> Result<(), LibraryError> {
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(LibraryError::InvalidInput {
            context: "validate_sha256_lower".to_string(),
            reason: format!("class.okf.content_hash must be 64 lowercase hex chars (got {hash:?})"),
        });
    }
    Ok(())
}

fn require_present(field: &str, value: &Option<String>) -> Result<(), LibraryError> {
    if value.as_deref().is_none_or(str::is_empty) {
        return Err(LibraryError::InvalidInput {
            context: "OkfObjectAttributes::validate".to_string(),
            reason: format!("missing required OKF attribute `{field}`"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontmatter::sha256_hex;

    #[test]
    fn okf_object_class_validators_enforce_positive_and_negative_controls() {
        assert!(validate_bounded_token("class.okf.bundle_id", "", 128).is_err());
        assert!(validate_bounded_token("class.okf.bundle_id", "has space", 128).is_err());
        assert!(validate_okf_path("relative.md").is_err());
        assert!(validate_okf_path("/a/../b.md").is_err());
        assert!(validate_okf_path("/a//b.md").is_err());
        assert!(validate_okf_profile("invalid").is_err());
        assert!(validate_sha256_lower(&"A".repeat(64)).is_err());
        assert!(require_present("class.okf.bundle_id", &None).is_err());

        let valid_concept = OkfObjectAttributes {
            kind: OkfObjectKind::Concept,
            lifecycle: OkfLifecycle::Active,
            bundle_id: Some("workspace-wiki".to_string()),
            concept_id: Some("local-retrieval".to_string()),
            doc_type: Some("note".to_string()),
            path: Some("/concepts/local-retrieval.md".to_string()),
            profile: None,
            content_hash: Some(sha256_hex(b"# Local Retrieval")),
        };
        assert!(valid_concept.to_attr_pairs().is_ok());

        let bad_receipt = OkfObjectAttributes {
            kind: OkfObjectKind::Receipt,
            lifecycle: OkfLifecycle::Active,
            bundle_id: Some("workspace-wiki".to_string()),
            concept_id: None,
            doc_type: None,
            path: Some("/receipts/r1.json".to_string()),
            profile: None,
            content_hash: None,
        };
        assert!(bad_receipt.validate().is_err());
        assert!(
            OkfObjectAttributes {
                path: None,
                ..bad_receipt
            }
            .validate()
            .is_ok()
        );
    }
}
