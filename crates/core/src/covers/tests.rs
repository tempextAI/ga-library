use std::fs;
use std::io::Write;

use super::*;

struct TestError(String);

impl std::fmt::Debug for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::fmt::Display> From<E> for TestError {
    fn from(err: E) -> Self {
        Self(err.to_string())
    }
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F'];

fn build_zip(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, TestError> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zw.start_file(*name, opts)?;
            zw.write_all(data)?;
        }
        zw.finish()?;
    }
    Ok(cursor.into_inner())
}

const CONTAINER: &[u8] = br#"<?xml version="1.0"?><container version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;

fn epub_with_opf(opf: &str, extra: &[(&str, &[u8])]) -> Result<Vec<u8>, TestError> {
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", opf.as_bytes()),
    ];
    entries.extend_from_slice(extra);
    build_zip(&entries)
}

#[test]
fn detect_image_type_recognizes_supported_magic_and_rejects_others() {
    assert_eq!(detect_image_type(PNG), Some(("image/png", "png")));
    assert_eq!(detect_image_type(JPEG), Some(("image/jpeg", "jpg")));
    assert_eq!(detect_image_type(b"GIF89a...."), Some(("image/gif", "gif")));
    assert_eq!(
        detect_image_type(b"RIFF\x10\0\0\0WEBPVP8 "),
        Some(("image/webp", "webp"))
    );
    assert_eq!(detect_image_type(b"RIFF\x10\0\0\0WAVE"), None);
    assert_eq!(detect_image_type(b"<svg/>"), None);
    assert_eq!(detect_image_type(&[]), None);
    assert!(format_supports_embedded_cover(MediaFormat::Epub));
    assert!(format_supports_embedded_cover(MediaFormat::Cbz));
    assert!(!format_supports_embedded_cover(MediaFormat::Pdf));
}

#[test]
fn epub3_cover_image_property_resolves_relative_percent_encoded_href() -> Result<(), TestError> {
    let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest>
        <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
        <item id="art" href="text/../images/cover%20art.png" media-type="image/png" properties="cover-image"/>
        </manifest></package>"#;
    let epub = epub_with_opf(opf, &[("OEBPS/images/cover art.png", PNG)])?;
    let cover = extract_cover_image(&epub, MediaFormat::Epub).ok_or("missing epub3 cover")?;
    assert_eq!(cover.media_type, "image/png");
    assert_eq!(cover.extension, "png");
    assert_eq!(cover.bytes, PNG);
    Ok(())
}

#[test]
fn epub2_meta_cover_and_cover_named_fallback_resolve() -> Result<(), TestError> {
    let opf2 = r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
        <metadata><meta name="cover" content="img-front"/></metadata><manifest>
        <item id="img-front" href="front.jpg" media-type="image/jpeg"/>
        <item id="other" href="cover-decoy.png" media-type="image/png"/>
        </manifest></package>"#;
    let epub2 = epub_with_opf(
        opf2,
        &[("OEBPS/front.jpg", JPEG), ("OEBPS/cover-decoy.png", PNG)],
    )?;
    let cover2 = extract_cover_image(&epub2, MediaFormat::Epub).ok_or("missing epub2 cover")?;
    assert_eq!(cover2.media_type, "image/jpeg");

    let opf_fallback = r#"<package version="2.0"><manifest>
        <item id="pic1" href="plate.png" media-type="image/png"/>
        <item id="pic2" href="Images/Cover.png" media-type="image/png"/>
        </manifest></package>"#;
    let epub_fb = epub_with_opf(opf_fallback, &[("OEBPS/Images/Cover.png", PNG)])?;
    let cover_fb = extract_cover_image(&epub_fb, MediaFormat::Epub).ok_or("missing fallback")?;
    assert_eq!(cover_fb.media_type, "image/png");
    Ok(())
}

#[test]
fn epub_cover_negative_witnesses_return_none() -> Result<(), TestError> {
    let no_cover = r#"<package version="3.0"><manifest>
        <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
        </manifest></package>"#;
    assert!(extract_cover_image(&epub_with_opf(no_cover, &[])?, MediaFormat::Epub).is_none());

    let fake_image = r#"<package version="3.0"><manifest>
        <item id="c" href="cover.png" media-type="image/png" properties="cover-image"/>
        </manifest></package>"#;
    let fake = epub_with_opf(fake_image, &[("OEBPS/cover.png", b"not really a png")])?;
    assert!(extract_cover_image(&fake, MediaFormat::Epub).is_none());

    let dangling = epub_with_opf(fake_image, &[])?;
    assert!(extract_cover_image(&dangling, MediaFormat::Epub).is_none());
    assert!(extract_cover_image(b"not a zip", MediaFormat::Epub).is_none());
    assert!(extract_cover_image(&dangling, MediaFormat::Pdf).is_none());

    let mut archive = zip::ZipArchive::new(Cursor::new(dangling.as_slice()))?;
    assert!(read_zip_capped(&mut archive, "META-INF/container.xml", 4).is_none());
    assert_eq!(normalize_zip_path("a/./b/../c//d.png"), "a/c/d.png");
    assert_eq!(percent_decode("a%20b%2"), "a b%2");
    Ok(())
}

#[test]
fn cbz_selects_first_sorted_page_and_skips_metadata_entries() -> Result<(), TestError> {
    let cbz = build_zip(&[
        ("__MACOSX/pages/._001.jpg", b"junk"),
        ("ComicInfo.xml", b"<ComicInfo/>"),
        ("pages/.hidden.png", PNG),
        ("pages/002.png", PNG),
        ("pages/001.JPG", JPEG),
    ])?;
    let cover = extract_cover_image(&cbz, MediaFormat::Cbz).ok_or("missing cbz cover")?;
    assert_eq!(cover.media_type, "image/jpeg");
    assert_eq!(cover.bytes, JPEG);

    let no_pages = build_zip(&[("ComicInfo.xml", b"<ComicInfo/>")])?;
    assert!(extract_cover_image(&no_pages, MediaFormat::Cbz).is_none());
    Ok(())
}

#[test]
fn store_caches_covers_at_ingest_serves_lazily_and_backfills() -> Result<(), TestError> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let opf = r#"<package version="3.0"><metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Cover Test</dc:title></metadata><manifest>
        <item id="c" href="cover.png" media-type="image/png" properties="cover-image"/>
        </manifest></package>"#;
    let epub_path = tmp.path().join("cover-test.epub");
    fs::write(&epub_path, epub_with_opf(opf, &[("OEBPS/cover.png", PNG)])?)?;
    let md_path = tmp.path().join("plain.md");
    fs::write(&md_path, "# Plain\n\nNo cover here.\n")?;

    let epub_entry = store.register_file(&epub_path, None, None)?;
    let md_entry = store.register_file(&md_path, None, None)?;

    let cached = store
        .cached_cover(&epub_entry.book_id)?
        .ok_or("cover not cached at ingest")?;
    assert_eq!(cached.media_type, "image/png");
    assert!(cached.path.starts_with(store.covers_dir()));
    assert!(cached.path.extension().is_some_and(|e| e == "png"));

    let served = store
        .cover_for_item(epub_entry.book_id.as_str())?
        .ok_or("cover_for_item returned none")?;
    assert!(!served.freshly_extracted);
    let (media, bytes) = store
        .read_cover_bytes(&epub_entry.book_id.as_str()[..16])?
        .ok_or("read_cover_bytes returned none")?;
    assert_eq!(media, "image/png");
    assert_eq!(bytes, PNG);

    assert!(store.cover_for_item(md_entry.book_id.as_str())?.is_none());
    assert!(store.read_cover_bytes(md_entry.book_id.as_str())?.is_none());
    assert!(store.cover_for_item("").is_err());
    assert!(store.cover_for_item("blake3:ffffffffffffffff").is_err());
    assert!(cover_cache_key("blake3:not-hex").is_err());

    fs::remove_dir_all(store.covers_dir())?;
    assert!(store.cached_cover(&epub_entry.book_id)?.is_none());
    assert_eq!(store.refresh_missing_covers()?, 1);
    assert_eq!(store.refresh_missing_covers()?, 0);

    fs::remove_dir_all(store.covers_dir())?;
    let lazy = store
        .cover_for_item(epub_entry.book_id.as_str())?
        .ok_or("lazy extraction failed")?;
    assert!(lazy.freshly_extracted);
    Ok(())
}

#[test]
fn cover_cache_errors_surface_as_typed_storage_and_format_errors() -> Result<(), TestError> {
    let tmp = tempfile::tempdir()?;
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let opf = r#"<package version="3.0"><metadata></metadata><manifest>
        <item id="c" href="cover.png" media-type="image/png" properties="cover-image"/>
        </manifest></package>"#;
    let epub_bytes = epub_with_opf(opf, &[("OEBPS/cover.png", PNG)])?;
    let epub_path = tmp.path().join("err-test.epub");
    fs::write(&epub_path, &epub_bytes)?;
    let entry = store.register_file(&epub_path, None, None)?;

    // A regular file at the cover directory path makes every cache probe fail (ENOTDIR).
    fs::remove_dir_all(store.covers_dir())?;
    fs::write(store.covers_dir(), b"not a directory")?;
    let hex = cover_cache_key(entry.book_id.as_str())?;
    assert!(matches!(
        find_cached(&store.covers_dir(), &hex),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        store.cache_cover_from_bytes(&entry.book_id, &epub_bytes, MediaFormat::Epub),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        store.read_cover_bytes(entry.book_id.as_str()),
        Err(LibraryError::Storage { .. })
    ));
    assert!(matches!(
        store.refresh_missing_covers(),
        Err(LibraryError::Storage { .. })
    ));

    fs::remove_file(store.covers_dir())?;
    fs::write(store.root_dir().join("library.json"), "{bad")?;
    assert!(matches!(
        store.refresh_missing_covers(),
        Err(LibraryError::Format { .. })
    ));
    Ok(())
}
