//! Bounded filesystem read and streaming digest helpers for `ga-library-core`.
//!
//! Prevents unbounded whole-file heap allocations (`MEM-LUA-001`) by checking
//! file metadata size before allocation and capping reads with [`std::io::Read::take`].

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use crate::error::LibraryError;

/// Maximum document byte size loaded into memory for metadata/text extraction (`256 MiB`).
pub const MAX_DOCUMENT_READ_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum JSON/JSONL store or batch payload loaded into memory (`64 MiB`).
pub const MAX_JSON_STORE_BYTES: u64 = 64 * 1024 * 1024;

const STREAM_HASH_BUF_BYTES: usize = 65_536;

/// Read a file into memory with an explicit upper byte bound enforced via both
/// metadata inspection and [`Read::take`].
pub fn read_bytes_bounded(
    path: &Path,
    max_bytes: u64,
    context: &str,
) -> Result<Vec<u8>, LibraryError> {
    let file = fs::File::open(path).map_err(|err| LibraryError::Storage {
        context: context.to_string(),
        reason: format!("cannot open {}: {err}", path.display()),
    })?;
    let meta = file.metadata().map_err(|err| LibraryError::Storage {
        context: context.to_string(),
        reason: format!("cannot stat {}: {err}", path.display()),
    })?;
    if !meta.is_file() {
        return Err(LibraryError::Storage {
            context: context.to_string(),
            reason: format!("{} is not a regular file", path.display()),
        });
    }
    let meta_len = meta.len();
    if meta_len > max_bytes {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: format!(
                "{} exceeds maximum allowed size ({meta_len} > {max_bytes} bytes)",
                path.display()
            ),
        });
    }
    let reserve = usize::try_from(meta_len.min(max_bytes)).unwrap_or(0);
    let mut out = Vec::with_capacity(reserve);
    let mut limited = file.take(max_bytes.saturating_add(1));
    limited
        .read_to_end(&mut out)
        .map_err(|err| LibraryError::Storage {
            context: context.to_string(),
            reason: format!("cannot read {}: {err}", path.display()),
        })?;
    if (out.len() as u64) > max_bytes {
        return Err(LibraryError::InvalidInput {
            context: context.to_string(),
            reason: format!(
                "{} grew past maximum allowed size ({max_bytes} bytes) while reading",
                path.display()
            ),
        });
    }
    Ok(out)
}

/// Read an optional file into memory with an explicit upper byte bound, returning
/// `Ok(None)` when `path` does not exist.
pub fn read_optional_bytes_bounded(
    path: &Path,
    max_bytes: u64,
    context: &str,
) -> Result<Option<Vec<u8>>, LibraryError> {
    match fs::File::open(path) {
        Ok(file) => {
            let meta = file.metadata().map_err(|err| LibraryError::Storage {
                context: context.to_string(),
                reason: format!("cannot stat {}: {err}", path.display()),
            })?;
            if !meta.is_file() {
                return Err(LibraryError::Storage {
                    context: context.to_string(),
                    reason: format!("{} is not a regular file", path.display()),
                });
            }
            let meta_len = meta.len();
            if meta_len > max_bytes {
                return Err(LibraryError::InvalidInput {
                    context: context.to_string(),
                    reason: format!(
                        "{} exceeds maximum allowed size ({meta_len} > {max_bytes} bytes)",
                        path.display()
                    ),
                });
            }
            let reserve = usize::try_from(meta_len.min(max_bytes)).unwrap_or(0);
            let mut out = Vec::with_capacity(reserve);
            let mut limited = file.take(max_bytes.saturating_add(1));
            limited
                .read_to_end(&mut out)
                .map_err(|err| LibraryError::Storage {
                    context: context.to_string(),
                    reason: format!("cannot read {}: {err}", path.display()),
                })?;
            if (out.len() as u64) > max_bytes {
                return Err(LibraryError::InvalidInput {
                    context: context.to_string(),
                    reason: format!(
                        "{} grew past maximum allowed size ({max_bytes} bytes) while reading",
                        path.display()
                    ),
                });
            }
            Ok(Some(out))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(LibraryError::Storage {
            context: context.to_string(),
            reason: format!("cannot read {}: {err}", path.display()),
        }),
    }
}

/// Read a UTF-8 text file into memory with an explicit upper byte bound.
pub fn read_to_string_bounded(
    path: &Path,
    max_bytes: u64,
    context: &str,
) -> Result<String, LibraryError> {
    let bytes = read_bytes_bounded(path, max_bytes, context)?;
    String::from_utf8(bytes).map_err(|err| LibraryError::Format {
        context: context.to_string(),
        reason: format!("{} is not valid UTF-8: {err}", path.display()),
    })
}

/// Read an optional UTF-8 text file with an explicit upper byte bound, returning
/// `Ok(None)` when `path` does not exist.
pub fn read_optional_to_string_bounded(
    path: &Path,
    max_bytes: u64,
    context: &str,
) -> Result<Option<String>, LibraryError> {
    let Some(bytes) = read_optional_bytes_bounded(path, max_bytes, context)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|err| LibraryError::Format {
        context: context.to_string(),
        reason: format!("{} is not valid UTF-8: {err}", path.display()),
    })?;
    Ok(Some(text))
}

/// Compute the lowercase 64-hex BLAKE3 digest of a file using fixed-size streaming reads,
/// returning `Ok(None)` when `path` does not exist.
pub fn blake3_optional_file_streaming(
    path: &Path,
    context: &str,
) -> Result<Option<String>, LibraryError> {
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(LibraryError::Storage {
                context: context.to_string(),
                reason: format!("cannot read {}: {err}", path.display()),
            });
        }
    };
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; STREAM_HASH_BUF_BYTES];
    loop {
        let n = file.read(&mut buf).map_err(|err| LibraryError::Storage {
            context: context.to_string(),
            reason: format!("cannot read {}: {err}", path.display()),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(Some(hasher.finalize().to_hex().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_reads_enforce_exact_and_over_limit_and_stream_blake3()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let ok_file = tmp.path().join("ok.txt");
        fs::write(&ok_file, b"0123456789")?;

        assert_eq!(read_bytes_bounded(&ok_file, 10, "test")?.len(), 10);
        assert_eq!(read_to_string_bounded(&ok_file, 10, "test")?, "0123456789");
        assert_eq!(
            read_optional_to_string_bounded(&ok_file, 10, "test")?.as_deref(),
            Some("0123456789")
        );
        assert!(matches!(
            read_bytes_bounded(&ok_file, 9, "test"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            read_optional_bytes_bounded(&ok_file, 9, "test"),
            Err(LibraryError::InvalidInput { .. })
        ));
        assert!(matches!(
            read_optional_to_string_bounded(&ok_file, 9, "test"),
            Err(LibraryError::InvalidInput { .. })
        ));

        let missing = tmp.path().join("missing.txt");
        assert!(read_optional_bytes_bounded(&missing, 10, "test")?.is_none());
        assert!(read_optional_to_string_bounded(&missing, 10, "test")?.is_none());
        assert!(blake3_optional_file_streaming(&missing, "test")?.is_none());

        let expected = blake3::hash(b"0123456789").to_hex().to_string();
        assert_eq!(
            blake3_optional_file_streaming(&ok_file, "test")?.as_deref(),
            Some(expected.as_str())
        );

        let bad_utf8 = tmp.path().join("bad.bin");
        fs::write(&bad_utf8, [0xFF, 0xFE, 0xFD])?;
        assert!(matches!(
            read_to_string_bounded(&bad_utf8, 16, "test"),
            Err(LibraryError::Format { .. })
        ));
        assert!(matches!(
            read_optional_to_string_bounded(&bad_utf8, 16, "test"),
            Err(LibraryError::Format { .. })
        ));
        Ok(())
    }
}
