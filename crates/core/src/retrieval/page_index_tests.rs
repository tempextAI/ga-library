use std::fs;
use std::io::{Cursor, Write};

use super::*;
use crate::LibraryStore;

#[test]
fn page_index_segments_markdown_html_epub_and_enforces_validators()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(
        PageIndex::with_config(PageIndexConfig {
            page_size_hint: 50,
            overlap_chars: 10
        })
        .is_err()
    );
    assert!(
        PageIndex::with_config(PageIndexConfig {
            page_size_hint: 400,
            overlap_chars: 250
        })
        .is_err()
    );

    let dir = tempfile::tempdir()?;
    let store = LibraryStore::open(dir.path().join("lib"))?;
    let mut idx = PageIndex::with_config(PageIndexConfig {
        page_size_hint: 300,
        overlap_chars: 50,
    })?;
    assert!(idx.is_empty());

    // 1. Multi-page Markdown document.
    let md_path = dir.path().join("handbook.md");
    let long_md = format!(
        "---\ntitle: Systems Handbook\n---\n# Chapter One\n\n{}\n\n## Chapter Two\n\n{}\n",
        "Rust ownership guarantees deterministic memory reclamation without garbage collection pauses. ".repeat(6),
        "Content addressed storage pairs BLAKE3 digests with verifiable passage citations. ".repeat(6),
    );
    fs::write(&md_path, &long_md)?;
    let md_entry = store.register_file(&md_path, None, None)?;
    let pages = idx.index_entry(&md_entry, long_md.as_bytes())?;
    assert!(pages.len() >= 2);
    assert_eq!(pages[0].page_number, 1);
    assert_eq!(pages[0].total_pages, pages.len());
    assert!(pages[0].page_uri.starts_with("page://"));
    assert!(pages[0].page_ko_id.starts_with("ko:chunk:"));
    assert_eq!(pages[0].heading.as_deref(), Some("Chapter One"));

    let outline = idx.list_pages(md_entry.book_id.as_str());
    assert_eq!(outline.len(), pages.len());
    let fetched = idx.get_page(&outline[0].page_uri)?;
    assert_eq!(fetched.text, pages[0].text);

    // 2. HTML document.
    let html_path = dir.path().join("note.html");
    let html = "<html><head><style>body{color:red}</style></head><body><h1>Web Spec</h1><p>Clean &amp; fast extraction.</p></body></html>";
    fs::write(&html_path, html)?;
    let html_entry = store.register_file(&html_path, None, None)?;
    let html_pages = idx.index_entry(&html_entry, html.as_bytes())?;
    assert!(html_pages[0].text.contains("Clean & fast extraction."));

    // 3. Real EPUB ZIP archive with container.xml + OPF spine + XHTML chapter.
    let epub_path = dir.path().join("book.epub");
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("META-INF/container.xml", opts)?;
        zw.write_all(br##"<?xml version="1.0"?><container version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"##)?;
        zw.start_file("OEBPS/content.opf", opts)?;
        zw.write_all(br##"<?xml version="1.0"?><package><metadata><dc:title>Epub Book</dc:title></metadata><manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="ch1"/></spine></package>"##)?;
        zw.start_file("OEBPS/ch1.xhtml", opts)?;
        zw.write_all(
            b"<html><body><h1>EPUB Chapter</h1><p>Passage inside spine XHTML.</p></body></html>",
        )?;
        zw.finish()?;
    }
    let epub_bytes = cursor.into_inner();
    fs::write(&epub_path, &epub_bytes)?;
    let epub_entry = store.register_file(&epub_path, None, None)?;
    let epub_pages = idx.index_entry(&epub_entry, &epub_bytes)?;
    assert!(epub_pages[0].text.contains("Passage inside spine XHTML."));

    // 4. DOCX ZIP archive extracts body text from word/document.xml.
    let docx_path = dir.path().join("brief.docx");
    let mut docx_cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut docx_cur);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts)?;
        zw.write_all(b"<w:document><w:body><w:p><w:r><w:t>Archival DOCX body prose.</w:t></w:r></w:p></w:body></w:document>")?;
        zw.finish()?;
    }
    let docx_bytes = docx_cur.into_inner();
    fs::write(&docx_path, &docx_bytes)?;
    let docx_entry = store.register_file(&docx_path, None, None)?;
    let docx_pages = idx.index_entry(&docx_entry, &docx_bytes)?;
    assert!(docx_pages[0].text.contains("Archival DOCX body prose."));

    // Negative witnesses for invalid/missing page URI and config validation.
    assert!(matches!(
        validate_page_config(PageIndexConfig {
            page_size_hint: 50,
            overlap_chars: 10
        }),
        Err(LibraryError::InvalidInput { .. })
    ));
    let mut bad_idx = PageIndex {
        config: PageIndexConfig {
            page_size_hint: 50,
            overlap_chars: 10,
        },
        ..PageIndex::default()
    };
    assert!(matches!(
        bad_idx.index_entry(&md_entry, b"x"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        idx.get_page("http://wrong-scheme"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        idx.get_page("page://missing/p1"),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(idx.list_pages("no-such-item").is_empty());
    assert!(!idx.is_empty());
    Ok(())
}
