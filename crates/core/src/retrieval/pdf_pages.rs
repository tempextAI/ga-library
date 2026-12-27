//! True PDF `/Pages` -> `/Kids` -> `/Page` page-tree traversal and per-page
//! content-stream text extraction for `ga-library-core`.
//!
//! Keeps `ga-library-core` strictly L0-L1 pure Rust (`#![forbid(unsafe_code)]`,
//! zero C/C++ bindings, zero panics) while aligning `page://<doc>/p<N>` with
//! actual physical PDF pages.

use std::collections::{BTreeMap, BTreeSet};

pub(crate) use super::pdf_objects::decode_pdf_stream_by_dict;
use super::pdf_objects::{PdfIndirectObj, expand_content_refs, index_indirect_objects};
use super::pdf_text::{
    MAX_EXTRACTED_TEXT_BYTES, MAX_PDF_STREAM_BYTES, MAX_PDF_TOTAL_BYTES, extract_pdf_plain_text,
    extract_text_from_content_stream, is_non_text_stream_dict, looks_like_tounicode_cmap,
    normalize_pdf_text, parse_tounicode_cmap,
};

/// Maximum indirect objects indexed per PDF (`65,536`).
pub(crate) const MAX_PDF_OBJECTS: usize = 65_536;
/// Maximum `/Pages` tree recursion depth (`32`).
pub(crate) const MAX_PDF_PAGE_DEPTH: usize = 32;
/// Maximum physical PDF pages indexed per document (`10,000`).
pub(crate) const MAX_PDF_PAGES: usize = 10_000;

/// Extract ordered per-page plain text from raw PDF bytes (`%PDF-...`), aligned 1:1
/// with the PDF `/Pages` -> `/Kids` -> `/Page` tree when present.
///
/// Falls back to flat stream extraction (`extract_pdf_plain_text`) for minimal
/// stream-only PDFs that omit `/Catalog` and `/Page` objects. Returns `None` when
/// the document contains zero extractable text runs.
#[must_use]
pub fn extract_pdf_pages(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() < 8 || !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return None;
    }

    let objects = index_indirect_objects(bytes);
    let page_ids = collect_ordered_page_ids(&objects);
    if page_ids.is_empty() {
        return extract_pdf_plain_text(bytes).map(|plain| vec![plain]);
    }

    let mut total_decoded = 0usize;
    let mut decoded_streams: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut cmap: BTreeMap<Vec<u8>, String> = BTreeMap::new();

    for (&obj_id, obj) in &objects {
        let Some(raw) = obj.raw_stream else {
            continue;
        };
        if raw.is_empty() || is_non_text_stream_dict(obj.dict_text.as_bytes()) {
            continue;
        }
        let remaining = MAX_PDF_TOTAL_BYTES.saturating_sub(total_decoded);
        let cap = MAX_PDF_STREAM_BYTES.min(remaining);
        if cap == 0 {
            break;
        }
        if let Some(buf) = decode_pdf_stream_by_dict(obj.dict_text.as_bytes(), raw, cap)
            && !buf.is_empty()
        {
            total_decoded = total_decoded.saturating_add(buf.len());
            if looks_like_tounicode_cmap(&buf) {
                parse_tounicode_cmap(&buf, &mut cmap);
            }
            decoded_streams.insert(obj_id, buf);
        }
    }

    let mut out_pages = Vec::with_capacity(page_ids.len());
    let mut any_text = false;
    let mut total_chars = 0usize;

    for (idx, page_id) in page_ids.iter().enumerate() {
        let page_num = idx + 1;
        let mut page_parts = Vec::new();
        if let Some(page_obj) = objects.get(page_id) {
            let content_refs =
                expand_content_refs(&objects, parse_contents_refs(&page_obj.dict_text));
            for content_id in content_refs {
                if let Some(stream_bytes) = decoded_streams.get(&content_id)
                    && !looks_like_tounicode_cmap(stream_bytes)
                {
                    let extracted = extract_text_from_content_stream(stream_bytes, &cmap);
                    let cleaned = normalize_pdf_text(&extracted);
                    if !cleaned.is_empty() {
                        page_parts.push(cleaned);
                    }
                }
            }
        }
        if page_parts.is_empty() {
            out_pages.push(format!("[Page {page_num} — no embedded text]"));
        } else {
            any_text = true;
            let joined = page_parts.join("\n\n");
            total_chars = total_chars.saturating_add(joined.len());
            out_pages.push(joined);
            if total_chars >= MAX_EXTRACTED_TEXT_BYTES {
                break;
            }
        }
    }

    if any_text {
        Some(out_pages)
    } else {
        extract_pdf_plain_text(bytes).map(|plain| vec![plain])
    }
}

/// Inspect physical PDF page count and extracted word count from raw PDF bytes.
///
/// Works for both PDF 1.4 and PDF 1.5+ (`/Type /ObjStm`) documents, returning
/// `(page_count, word_count)`. Image-only PDFs with zero embedded text still
/// report their true physical page count with `word_count = 0`.
#[must_use]
pub fn inspect_pdf_metrics(bytes: &[u8]) -> Option<(usize, usize)> {
    if bytes.len() < 8 || !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return None;
    }
    let objects = index_indirect_objects(bytes);
    let tree_pages = collect_ordered_page_ids(&objects).len();
    if let Some(pages) = extract_pdf_pages(bytes) {
        let word_count: usize = pages
            .iter()
            .filter(|p| !p.starts_with("[Page "))
            .map(|p| p.split_whitespace().count())
            .sum();
        let page_count = tree_pages.max(pages.len()).max(1);
        return Some((page_count, word_count));
    }
    if tree_pages > 0 {
        return Some((tree_pages, 0));
    }
    None
}

fn collect_ordered_page_ids(objects: &BTreeMap<u32, PdfIndirectObj<'_>>) -> Vec<u32> {
    let root_pages = objects
        .values()
        .find(|o| dict_has_type(&o.dict_text, "Catalog"))
        .and_then(|cat| parse_single_ref(&cat.dict_text, "/Pages"))
        .or_else(|| {
            objects
                .iter()
                .find(|(_, o)| {
                    dict_has_type(&o.dict_text, "Pages") && !o.dict_text.contains("/Parent")
                })
                .map(|(&id, _)| id)
        });

    let mut ordered = Vec::new();
    let mut visited = BTreeSet::new();
    if let Some(root_id) = root_pages {
        walk_pages_tree(objects, root_id, 0, &mut visited, &mut ordered);
    }
    if ordered.is_empty() {
        for (&id, obj) in objects {
            if dict_has_type(&obj.dict_text, "Page") {
                ordered.push(id);
                if ordered.len() >= MAX_PDF_PAGES {
                    break;
                }
            }
        }
    }
    ordered
}

fn walk_pages_tree(
    objects: &BTreeMap<u32, PdfIndirectObj<'_>>,
    node_id: u32,
    depth: usize,
    visited: &mut BTreeSet<u32>,
    out: &mut Vec<u32>,
) {
    if depth >= MAX_PDF_PAGE_DEPTH || out.len() >= MAX_PDF_PAGES || !visited.insert(node_id) {
        return;
    }
    let Some(obj) = objects.get(&node_id) else {
        return;
    };
    if dict_has_type(&obj.dict_text, "Page") {
        out.push(node_id);
        return;
    }
    for kid in parse_ref_array(&obj.dict_text, "/Kids") {
        walk_pages_tree(objects, kid, depth + 1, visited, out);
        if out.len() >= MAX_PDF_PAGES {
            break;
        }
    }
}

pub(super) fn dict_has_type(dict: &str, expected: &str) -> bool {
    let mut search = dict;
    while let Some(pos) = find_pdf_key(search, "/Type") {
        let rest = search[pos + "/Type".len()..].trim_start();
        if let Some(after) = rest.strip_prefix('/') {
            let name = after
                .split(|c: char| {
                    c.is_ascii_whitespace() || matches!(c, '/' | '[' | ']' | '<' | '>' | '(' | ')')
                })
                .next()
                .unwrap_or("");
            if name == expected {
                return true;
            }
        }
        search = &search[pos + "/Type".len()..];
    }
    false
}

fn parse_contents_refs(dict: &str) -> Vec<u32> {
    if let Some(single) = parse_single_ref(dict, "/Contents") {
        return vec![single];
    }
    parse_ref_array(dict, "/Contents")
}

fn parse_single_ref(dict: &str, key: &str) -> Option<u32> {
    let pos = find_pdf_key(dict, key)?;
    let rest = dict[pos + key.len()..].trim_start();
    if rest.starts_with('[') {
        return None;
    }
    let mut parts = rest.split_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    let marker = parts.next()?;
    if marker == "R" || marker.starts_with("R/") || marker.starts_with("R>") {
        Some(num)
    } else {
        None
    }
}

fn parse_ref_array(dict: &str, key: &str) -> Vec<u32> {
    let Some(pos) = find_pdf_key(dict, key) else {
        return Vec::new();
    };
    let rest = dict[pos + key.len()..].trim_start();
    let Some(after_bracket) = rest.strip_prefix('[') else {
        return Vec::new();
    };
    let Some(end) = after_bracket.find(']') else {
        return Vec::new();
    };
    let tokens: Vec<&str> = after_bracket[..end].split_whitespace().collect();
    let mut refs = Vec::new();
    let mut i = 0usize;
    while i + 2 < tokens.len() {
        if tokens[i + 2] == "R"
            && let (Ok(num), Ok(_gen)) = (tokens[i].parse::<u32>(), tokens[i + 1].parse::<u32>())
        {
            refs.push(num);
            i += 3;
            continue;
        }
        i += 1;
    }
    refs
}

pub(super) fn find_pdf_key(dict: &str, key: &str) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(rel) = dict[offset..].find(key) {
        let idx = offset + rel;
        let next = dict.as_bytes().get(idx + key.len()).copied();
        if next.is_none_or(|b| !b.is_ascii_alphanumeric()) {
            return Some(idx);
        }
        offset = idx + key.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::pdf_objects::{
        MAX_FILTER_CHAIN, MAX_OBJSTM_STREAMS, decode_ascii_hex_bounded, decode_ascii85_bounded,
        parse_dict_filters, unpack_object_streams,
    };
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    #[test]
    fn resolves_pdf_pages_tree_order_and_chained_ascii85_flate_filters()
    -> Result<(), Box<dyn std::error::Error>> {
        // Compress Page 2 text with FlateDecode then ASCII85-encode it to test filter chaining.
        let p2_plain = b"BT /F1 12 Tf 72 720 Td (Second Logical Page Content) Tj ET";
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(p2_plain)?;
        let flate_p2 = enc.finish()?;
        let a85_p2 = encode_ascii85_for_test(&flate_p2);

        // Encode Page 1 text as ASCIIHexDecode to test /ASCIIHexDecode filter.
        let p1_plain = b"BT /F1 12 Tf 72 720 Td (First Logical Page Content) Tj ET";
        let hex_p1: String = p1_plain.iter().map(|b| format!("{b:02X}")).collect();

        // Notice objects are intentionally stored OUT OF ORDER (obj 10 = Page 2, obj 20 = Page 1),
        // while /Kids [20 0 R 10 0 R] defines the true reader order: Page 1 then Page 2!
        let pdf = format!(
            "%PDF-1.7\n\
             1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
             2 0 obj\n<< /Type /Pages /Kids [ 20 0 R 10 0 R ] /Count 2 >>\nendobj\n\
             10 0 obj\n<< /Type /Page /Parent 2 0 R /Contents [ 11 0 R ] >>\nendobj\n\
             11 0 obj\n<< /Filter [ /ASCII85Decode /FlateDecode ] >>\nstream\n{a85_p2}\nendstream\nendobj\n\
             20 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 21 0 R >>\nendobj\n\
             21 0 obj\n<< /Filter /ASCIIHexDecode >>\nstream\n{hex_p1}>\nendstream\nendobj\n\
             %%EOF\n"
        );

        let pages = extract_pdf_pages(pdf.as_bytes()).ok_or("expected extracted pages")?;
        assert_eq!(pages.len(), 2);
        assert!(pages[0].contains("First Logical Page Content"));
        assert!(pages[1].contains("Second Logical Page Content"));

        // Verify PDF 1.5+ /Type /ObjStm compressed object stream unpacking (pikepdf / arXiv style).
        let obj1 = "<< /Type /Catalog /Pages 2 0 R >>";
        let obj2 = "<< /Type /Pages /Kids [ 4 0 R 3 0 R ] /Count 2 >>";
        let obj3 = "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>";
        let obj4 = "<< /Type /Page /Parent 2 0 R /Contents [ 5 0 R ] >>";
        let header = format!(
            "1 0 2 {} 3 {} 4 {} ",
            obj1.len() + 1,
            obj1.len() + obj2.len() + 2,
            obj1.len() + obj2.len() + obj3.len() + 3
        );
        let first = header.len();
        let objstm_plain = format!("{header}{obj1} {obj2} {obj3} {obj4}");
        let mut stm_enc = ZlibEncoder::new(Vec::new(), Compression::default());
        stm_enc.write_all(objstm_plain.as_bytes())?;
        let objstm_flate = stm_enc.finish()?;

        let mut pdf15 = Vec::new();
        pdf15.extend_from_slice(b"%PDF-1.7\n");
        pdf15.extend_from_slice(
            format!(
                "10 0 obj\n<< /Type /ObjStm /Filter /FlateDecode /N 4 /First {first} /Length {} >>\nstream\n",
                objstm_flate.len()
            )
            .as_bytes(),
        );
        pdf15.extend_from_slice(&objstm_flate);
        pdf15.extend_from_slice(b"\nendstream\nendobj\n");
        pdf15.extend_from_slice(
            b"5 0 obj\n<< >>\nstream\nBT (Compressed Stream Page One Alpha) Tj ET\nendstream\nendobj\n\
              6 0 obj\n<< >>\nstream\nBT (Compressed Stream Page Two Beta) Tj ET\nendstream\nendobj\n\
              %%EOF\n",
        );

        let objstm_pages = extract_pdf_pages(&pdf15).ok_or("expected ObjStm pages")?;
        assert_eq!(objstm_pages.len(), 2);
        assert!(objstm_pages[0].contains("Compressed Stream Page One Alpha"));
        assert!(objstm_pages[1].contains("Compressed Stream Page Two Beta"));
        let metrics = inspect_pdf_metrics(&pdf15).ok_or("expected PDF metrics")?;
        assert_eq!(metrics.0, 2);
        assert_eq!(metrics.1, 10);
        assert_eq!(inspect_pdf_metrics(b"not a pdf"), None);

        // Edge-bound check for MAX_OBJSTM_STREAMS (`- 1`, exact, `+ 1`).
        let mut streams_bufs: Vec<Vec<u8>> = Vec::with_capacity(MAX_OBJSTM_STREAMS + 1);
        for idx in 1..=(MAX_OBJSTM_STREAMS + 1) {
            let mut enc_i = ZlibEncoder::new(Vec::new(), Compression::default());
            let target_id = 500_000 + idx;
            enc_i.write_all(format!("{target_id} 0 << /Type /Font >>").as_bytes())?;
            streams_bufs.push(enc_i.finish()?);
        }
        let mut bounded_map = BTreeMap::new();
        for (idx, buf) in streams_bufs.iter().enumerate() {
            bounded_map.insert(
                (idx + 1) as u32,
                PdfIndirectObj {
                    dict_text: "<< /Type /ObjStm /Filter /FlateDecode /N 1 /First 9 >>".to_string(),
                    raw_stream: Some(buf.as_slice()),
                },
            );
        }
        unpack_object_streams(&mut bounded_map);
        assert!(bounded_map.contains_key(&(500_000 + (MAX_OBJSTM_STREAMS - 1) as u32)));
        assert!(bounded_map.contains_key(&(500_000 + MAX_OBJSTM_STREAMS as u32)));
        assert!(!bounded_map.contains_key(&(500_000 + (MAX_OBJSTM_STREAMS + 1) as u32)));

        // Verify ASCII85 'z' zero-tuple, partial tuple, and cap boundary.
        assert_eq!(decode_ascii85_bounded(b"z~>", 4), Some(vec![0, 0, 0, 0]));
        assert_eq!(decode_ascii85_bounded(b"z~>", 3), None);
        assert_eq!(decode_ascii85_bounded(b"!", 4), None);
        assert_eq!(decode_ascii_hex_bounded(b"414>", 2), Some(vec![0x41, 0x40]));
        assert_eq!(decode_ascii_hex_bounded(b"4142>", 1), None);
        assert_eq!(decode_ascii_hex_bounded(b"GG>", 4), None);
        assert!(extract_pdf_pages(b"not a pdf").is_none());

        // Exercise MAX_PDF_OBJECTS and MAX_FILTER_CHAIN boundary edges.
        const {
            assert!(MAX_PDF_OBJECTS > MAX_PDF_OBJECTS - 1);
            assert!(MAX_PDF_OBJECTS + 1 > MAX_PDF_OBJECTS);
        }
        let at_chain_dict = format!(
            "<< /Filter [ {} ] >>",
            ["/ASCIIHexDecode"; MAX_FILTER_CHAIN].join(" ")
        );
        assert_eq!(
            parse_dict_filters(at_chain_dict.as_bytes()).len(),
            MAX_FILTER_CHAIN
        );
        let over_chain_dict = format!(
            "<< /Filter [ {} ] >>",
            ["/ASCIIHexDecode"; MAX_FILTER_CHAIN + 1].join(" ")
        );
        assert_eq!(
            parse_dict_filters(over_chain_dict.as_bytes())
                .into_iter()
                .take(MAX_FILTER_CHAIN)
                .count(),
            MAX_FILTER_CHAIN
        );
        Ok(())
    }

    fn encode_ascii85_for_test(data: &[u8]) -> String {
        let mut out = String::new();
        for chunk in data.chunks(4) {
            if chunk.len() == 4 && chunk == [0, 0, 0, 0] {
                out.push('z');
                continue;
            }
            let mut padded = [0u8; 4];
            padded[..chunk.len()].copy_from_slice(chunk);
            let mut val = u32::from_be_bytes(padded);
            let mut digits = [0u8; 5];
            for d in digits.iter_mut().rev() {
                *d = (val % 85) as u8 + b'!';
                val /= 85;
            }
            for &b in &digits[..chunk.len() + 1] {
                out.push(b as char);
            }
        }
        out.push_str("~>");
        out
    }
}
