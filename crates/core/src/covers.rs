//! Embedded cover artwork extraction and content-addressed caching.
//!
//! Extracts the declared cover image from EPUB 2/3 packages (OPF `cover-image`
//! manifest property, `<meta name="cover">`, or a cover-named manifest image) and
//! the first page image from CBZ comic archives. Every extracted image is
//! validated by magic bytes (`PNG`, `JPEG`, `GIF`, `WebP`), capped at
//! [`MAX_COVER_BYTES`], and cached as `<home>/covers/<blake3-hex>.<ext>`.

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::LibraryError;
use crate::item::{ItemId, MediaFormat};
use crate::store::LibraryStore;

/// Maximum accepted cover image size in bytes (8 MiB).
pub const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;

const MAX_OPF_XML_BYTES: usize = 2 * 1024 * 1024;
const COVER_EXTENSIONS: [&str; 4] = ["jpg", "png", "gif", "webp"];

/// One validated raster cover image extracted from a document archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverImage {
    /// IANA media type detected from magic bytes (for example `"image/jpeg"`).
    pub media_type: &'static str,
    /// Canonical cache file extension (`jpg`, `png`, `gif`, `webp`).
    pub extension: &'static str,
    /// Raw image bytes.
    pub bytes: Vec<u8>,
}

/// Location and type of one cached cover image on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedCover {
    /// Canonical `blake3:...` catalog item ID.
    pub item_id: String,
    /// Absolute cache file path (`<home>/covers/<hex>.<ext>`).
    pub path: PathBuf,
    /// IANA media type.
    pub media_type: String,
    /// Image size in bytes.
    pub byte_len: u64,
    /// True when this call extracted the image; false when served from cache.
    pub freshly_extracted: bool,
}

/// Detect a supported raster image type from magic bytes.
#[must_use]
pub fn detect_image_type(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// Extract the embedded cover image from EPUB or CBZ bytes.
///
/// Returns `None` for other formats, malformed archives, missing covers,
/// oversized images, or bytes that are not a supported raster image.
#[must_use]
pub fn extract_cover_image(bytes: &[u8], format: MediaFormat) -> Option<CoverImage> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let entry_name = match format {
        MediaFormat::Epub => find_epub_cover_entry(&mut archive)?,
        MediaFormat::Cbz => find_cbz_first_image(&mut archive)?,
        _ => return None,
    };
    let data = read_zip_capped(&mut archive, &entry_name, MAX_COVER_BYTES)?;
    let (media_type, extension) = detect_image_type(&data)?;
    Some(CoverImage {
        media_type,
        extension,
        bytes: data,
    })
}

impl LibraryStore {
    /// Managed cover cache directory (`<root>/covers`).
    #[must_use]
    pub fn covers_dir(&self) -> PathBuf {
        self.root_dir().join("covers")
    }

    /// Return an already cached cover without reading the source document.
    pub fn cached_cover(&self, item_id: &ItemId) -> Result<Option<CachedCover>, LibraryError> {
        let hex = cover_cache_key(item_id.as_str())?;
        Ok(
            find_cached(&self.covers_dir(), &hex)?.map(|(path, media, len)| CachedCover {
                item_id: item_id.as_str().to_string(),
                path,
                media_type: media.to_string(),
                byte_len: len,
                freshly_extracted: false,
            }),
        )
    }

    /// Extract and cache a cover from in-memory document bytes (used at ingest time).
    ///
    /// Returns `Ok(None)` when the format carries no extractable cover.
    pub fn cache_cover_from_bytes(
        &self,
        item_id: &ItemId,
        bytes: &[u8],
        format: MediaFormat,
    ) -> Result<Option<CachedCover>, LibraryError> {
        if let Some(hit) = self.cached_cover(item_id)? {
            return Ok(Some(hit));
        }
        if !format_supports_embedded_cover(format) {
            return Ok(None);
        }
        let Some(cover) = extract_cover_image(bytes, format) else {
            return Ok(None);
        };
        let hex = cover_cache_key(item_id.as_str())?;
        let dir = self.covers_dir();
        fs::create_dir_all(&dir).map_err(|err| storage_err(&dir, &err))?;
        let path = dir.join(format!("{hex}.{}", cover.extension));
        let tmp = dir.join(format!(".{hex}.{}.tmp", cover.extension));
        fs::write(&tmp, &cover.bytes).map_err(|err| storage_err(&tmp, &err))?;
        fs::rename(&tmp, &path).map_err(|err| storage_err(&path, &err))?;
        Ok(Some(CachedCover {
            item_id: item_id.as_str().to_string(),
            path,
            media_type: cover.media_type.to_string(),
            byte_len: cover.bytes.len() as u64,
            freshly_extracted: true,
        }))
    }

    /// Return the cached cover for one catalog item, extracting and caching it on first use.
    ///
    /// Returns `Ok(None)` when the item has no extractable embedded cover.
    pub fn cover_for_item(&self, id_or_prefix: &str) -> Result<Option<CachedCover>, LibraryError> {
        let item_id = self.resolve_entry_id(id_or_prefix)?;
        if let Some(hit) = self.cached_cover(&item_id)? {
            return Ok(Some(hit));
        }
        let entries = self.list_entries()?;
        let Some(entry) = entries.iter().find(|e| e.book_id == item_id) else {
            return Ok(None);
        };
        if !format_supports_embedded_cover(entry.source_format) {
            return Ok(None);
        }
        let Ok(source) = fs::read(&entry.source_path) else {
            return Ok(None);
        };
        self.cache_cover_from_bytes(&item_id, &source, entry.source_format)
    }

    /// Extract and cache covers for every EPUB/CBZ item that has no cached cover yet.
    ///
    /// Unreadable source files are skipped. Returns the number of newly cached covers.
    pub fn refresh_missing_covers(&self) -> Result<usize, LibraryError> {
        let mut cached = 0usize;
        for entry in self.list_entries()? {
            if !format_supports_embedded_cover(entry.source_format)
                || self.cached_cover(&entry.book_id)?.is_some()
            {
                continue;
            }
            let Ok(source) = fs::read(&entry.source_path) else {
                continue;
            };
            if self
                .cache_cover_from_bytes(&entry.book_id, &source, entry.source_format)?
                .is_some_and(|c| c.freshly_extracted)
            {
                cached += 1;
            }
        }
        Ok(cached)
    }

    /// Read cached (or freshly extracted) cover bytes and media type for one catalog item.
    pub fn read_cover_bytes(
        &self,
        id_or_prefix: &str,
    ) -> Result<Option<(String, Vec<u8>)>, LibraryError> {
        let Some(cover) = self.cover_for_item(id_or_prefix)? else {
            return Ok(None);
        };
        let bytes = fs::read(&cover.path).map_err(|err| storage_err(&cover.path, &err))?;
        Ok(Some((cover.media_type, bytes)))
    }
}

/// Whether a media format can carry an embedded cover that `ga-library` extracts.
#[must_use]
pub const fn format_supports_embedded_cover(format: MediaFormat) -> bool {
    matches!(format, MediaFormat::Epub | MediaFormat::Cbz)
}

fn cover_cache_key(item_id: &str) -> Result<String, LibraryError> {
    let hex = item_id.strip_prefix("blake3:").unwrap_or(item_id);
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(LibraryError::InvalidInput {
            context: "cover_cache_key".to_string(),
            reason: format!("item id '{item_id}' is not a hex content address"),
        });
    }
    Ok(hex.to_ascii_lowercase())
}

fn find_cached(
    dir: &Path,
    hex: &str,
) -> Result<Option<(PathBuf, &'static str, u64)>, LibraryError> {
    for ext in COVER_EXTENSIONS {
        let candidate = dir.join(format!("{hex}.{ext}"));
        match fs::metadata(&candidate) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {
                let media = match ext {
                    "png" => "image/png",
                    "gif" => "image/gif",
                    "webp" => "image/webp",
                    _ => "image/jpeg",
                };
                return Ok(Some((candidate, media, meta.len())));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(storage_err(&candidate, &err)),
        }
    }
    Ok(None)
}

fn storage_err(path: &Path, err: &std::io::Error) -> LibraryError {
    LibraryError::Storage {
        context: "covers".to_string(),
        reason: format!("{}: {err}", path.display()),
    }
}

fn read_zip_capped(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    cap: usize,
) -> Option<Vec<u8>> {
    let file = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    let mut limited = file.take((cap + 1) as u64);
    limited.read_to_end(&mut buf).ok()?;
    if buf.len() > cap || buf.is_empty() {
        return None;
    }
    Some(buf)
}

fn find_epub_cover_entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    let container = read_zip_capped(archive, "META-INF/container.xml", MAX_OPF_XML_BYTES)?;
    let container = String::from_utf8(container).ok()?;
    let container_doc = roxmltree::Document::parse(&container).ok()?;
    let opf_path = container_doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let opf_bytes = read_zip_capped(archive, &opf_path, MAX_OPF_XML_BYTES)?;
    let opf_xml = String::from_utf8(opf_bytes).ok()?;
    let opf_dir = opf_path.rfind('/').map_or("", |idx| &opf_path[..=idx]);
    let href = select_opf_cover_href(&opf_xml)?;
    let resolved = normalize_zip_path(&format!("{opf_dir}{}", percent_decode(&href)));
    archive.index_for_name(&resolved).map(|_| resolved)
}

/// Pick the cover image `href` from an OPF package document.
fn select_opf_cover_href(opf_xml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(opf_xml).ok()?;
    let items: Vec<roxmltree::Node<'_, '_>> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
        .collect();
    let is_image = |n: &roxmltree::Node<'_, '_>| {
        n.attribute("media-type")
            .is_some_and(|m| m.trim().to_ascii_lowercase().starts_with("image/"))
    };
    // EPUB 3: manifest item carrying properties="cover-image".
    if let Some(item) = items.iter().find(|n| {
        n.attribute("properties")
            .is_some_and(|p| p.split_whitespace().any(|t| t == "cover-image"))
    }) {
        return item.attribute("href").map(str::to_owned);
    }
    // EPUB 2: <meta name="cover" content="<manifest-id>"/>.
    let meta_id = doc
        .descendants()
        .find(|n| {
            n.is_element()
                && n.tag_name().name() == "meta"
                && n.attribute("name")
                    .is_some_and(|v| v.eq_ignore_ascii_case("cover"))
        })
        .and_then(|n| n.attribute("content"));
    if let Some(id) = meta_id
        && let Some(item) = items
            .iter()
            .find(|n| n.attribute("id") == Some(id) && is_image(n))
    {
        return item.attribute("href").map(str::to_owned);
    }
    // Fallback: first image whose id or href mentions "cover".
    items
        .iter()
        .filter(|n| is_image(n))
        .find(|n| {
            let id = n.attribute("id").unwrap_or("").to_ascii_lowercase();
            let href = n.attribute("href").unwrap_or("").to_ascii_lowercase();
            id.contains("cover") || href.contains("cover")
        })
        .and_then(|n| n.attribute("href"))
        .map(str::to_owned)
}

fn find_cbz_first_image(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    let mut names: Vec<String> = archive
        .file_names()
        .filter_map(Result::ok)
        .map(std::borrow::Cow::into_owned)
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !lower.ends_with('/')
                && !lower.starts_with("__macosx/")
                && !lower
                    .rsplit('/')
                    .next()
                    .is_some_and(|base| base.starts_with('.'))
                && [".jpg", ".jpeg", ".png", ".gif", ".webp"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
        })
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.into_iter().next()
}

fn normalize_zip_path(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[idx + 1]), hex_val(bytes[idx + 2]))
        {
            out.push(hi * 16 + lo);
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
