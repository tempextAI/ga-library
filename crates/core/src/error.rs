//! Structured error types for `ga-library-core`.

use thiserror::Error;

/// Domain error emitted by catalog storage, LC taxonomy scanning, or sync operations.
#[derive(Debug, Error)]
pub enum LibraryError {
    /// Invalid input parameter or configuration.
    #[error("invalid library input in {context}: {reason}")]
    InvalidInput {
        /// Operation or field name.
        context: String,
        /// Plain-language failure detail.
        reason: String,
    },
    /// Storage I/O or directory initialization error.
    #[error("library storage error in {context}: {reason}")]
    Storage {
        /// Operation or path label.
        context: String,
        /// Plain-language failure detail.
        reason: String,
    },
    /// Fail-closed serialization or schema validation error.
    #[error("library format error in {context}: {reason}")]
    Format {
        /// File or payload label.
        context: String,
        /// Plain-language failure detail.
        reason: String,
    },
}
