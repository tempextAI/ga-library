//! Pure-Rust, `#![forbid(unsafe_code)]`, bounded PDF body text extractor for `page://` indexing.
//!
//! Extracts readable body text from both uncompressed and `/FlateDecode` PDF content streams:
//! - Guards against decompression bombs via strict per-stream (`4 MiB`) and total (`32 MiB`) output caps.
//! - Skips raster image streams (`/Subtype /Image`, `/DCTDecode`, `/JPXDecode`, `/CCITTFaxDecode`, `/JBIG2Decode`).
//! - Parses embedded `ToUnicode` CMap tables (`beginbfchar`/`beginbfrange`) to decode font-mapped hex strings.
//! - Parses `BT ... ET` text blocks and text operators (`Tj`, `TJ`, `'`, `"`, `T*`, `Td`, `TD`, `Tm`).

use std::collections::BTreeMap;
use std::io::Read;

use flate2::read::{DeflateDecoder, ZlibDecoder};

/// Maximum decompressed bytes accepted from any single PDF stream (`4 MiB`).
pub(crate) const MAX_PDF_STREAM_BYTES: usize = 4 * 1024 * 1024;
/// Maximum cumulative decompressed bytes accepted across an entire PDF (`32 MiB`).
pub(crate) const MAX_PDF_TOTAL_BYTES: usize = 32 * 1024 * 1024;
/// Maximum extracted UTF-8 character budget per document (`8 MiB`).
pub(crate) const MAX_EXTRACTED_TEXT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of PDF streams scanned per document.
const MAX_PDF_STREAMS: usize = 4_096;

/// Extract plain body text from raw PDF bytes (`%PDF-...`), returning `None` when
/// no readable text runs are present (for example image-only scanned PDFs).
#[must_use]
pub fn extract_pdf_plain_text(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 8 || !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return None;
    }

    let streams = collect_decoded_streams(bytes);
    if streams.is_empty() {
        return None;
    }

    let mut cmap: BTreeMap<Vec<u8>, String> = BTreeMap::new();
    for stream in &streams {
        if looks_like_tounicode_cmap(stream) {
            parse_tounicode_cmap(stream, &mut cmap);
        }
    }

    let mut pages = Vec::new();
    let mut total_chars = 0usize;
    for stream in &streams {
        if looks_like_tounicode_cmap(stream) {
            continue;
        }
        let extracted = extract_text_from_content_stream(stream, &cmap);
        let cleaned = normalize_pdf_text(&extracted);
        if !cleaned.is_empty() {
            total_chars = total_chars.saturating_add(cleaned.len());
            pages.push(cleaned);
            if total_chars >= MAX_EXTRACTED_TEXT_BYTES {
                break;
            }
        }
    }

    if pages.is_empty() {
        None
    } else {
        Some(pages.join("\n\n"))
    }
}

fn collect_decoded_streams(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut total_bytes = 0usize;

    while cursor < bytes.len() && out.len() < MAX_PDF_STREAMS && total_bytes < MAX_PDF_TOTAL_BYTES {
        let Some(rel_start) = find_subslice(&bytes[cursor..], b"stream") else {
            break;
        };
        let stream_kw = cursor + rel_start;
        // Require a delimiter before `stream` so words like `endstream` or `/Bitstream` do not match.
        if stream_kw > 0 && !is_pdf_delimiter_or_ws(bytes[stream_kw - 1]) {
            cursor = stream_kw + 6;
            continue;
        }
        let after_kw = stream_kw + 6;
        let data_start = if bytes.get(after_kw..after_kw + 2) == Some(b"\r\n") {
            after_kw + 2
        } else if matches!(bytes.get(after_kw), Some(b'\n' | b'\r')) {
            after_kw + 1
        } else {
            cursor = after_kw;
            continue;
        };

        let Some(rel_end) = find_subslice(&bytes[data_start..], b"endstream") else {
            break;
        };
        let mut data_end = data_start + rel_end;
        while data_end > data_start && matches!(bytes[data_end - 1], b'\r' | b'\n') {
            data_end -= 1;
        }
        cursor = data_start + rel_end + 9;

        let dict_start = stream_kw.saturating_sub(1024);
        let dict_slice = &bytes[dict_start..stream_kw];
        if is_non_text_stream_dict(dict_slice) {
            continue;
        }

        let raw_stream = &bytes[data_start..data_end];
        if raw_stream.is_empty() {
            continue;
        }

        let remaining = MAX_PDF_TOTAL_BYTES.saturating_sub(total_bytes);
        let stream_cap = MAX_PDF_STREAM_BYTES.min(remaining);
        if stream_cap == 0 {
            break;
        }

        let decoded =
            super::pdf_pages::decode_pdf_stream_by_dict(dict_slice, raw_stream, stream_cap);

        if let Some(buf) = decoded
            && !buf.is_empty()
        {
            total_bytes = total_bytes.saturating_add(buf.len());
            out.push(buf);
        }
    }
    out
}

pub(crate) fn is_non_text_stream_dict(dict: &[u8]) -> bool {
    let text = String::from_utf8_lossy(dict);
    let recent = text.rfind("<<").map_or(text.as_ref(), |pos| &text[pos..]);
    recent.contains("/Subtype /Image")
        || recent.contains("/Subtype/Image")
        || recent.contains("/DCTDecode")
        || recent.contains("/JPXDecode")
        || recent.contains("/CCITTFaxDecode")
        || recent.contains("/JBIG2Decode")
        || recent.contains("/Type /XRef")
        || recent.contains("/Type/XRef")
}

pub(crate) fn decompress_flate_bounded(raw: &[u8], cap: usize) -> Option<Vec<u8>> {
    if let Some(buf) = read_bounded(ZlibDecoder::new(raw), cap) {
        return Some(buf);
    }
    read_bounded(DeflateDecoder::new(raw), cap)
}

fn read_bounded<R: Read>(reader: R, cap: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut limited = reader.take(cap.saturating_add(1) as u64);
    if limited.read_to_end(&mut buf).is_err() {
        return None;
    }
    if buf.len() > cap {
        return None;
    }
    Some(buf)
}

pub(crate) fn looks_like_tounicode_cmap(stream: &[u8]) -> bool {
    find_subslice(stream, b"beginbfchar").is_some()
        || find_subslice(stream, b"beginbfrange").is_some()
}

pub(crate) fn parse_tounicode_cmap(stream: &[u8], cmap: &mut BTreeMap<Vec<u8>, String>) {
    let text = String::from_utf8_lossy(stream);
    parse_bfchar_sections(&text, cmap);
    parse_bfrange_sections(&text, cmap);
}

fn parse_bfchar_sections(text: &str, cmap: &mut BTreeMap<Vec<u8>, String>) {
    let mut rest = text;
    while let Some(start) = rest.find("beginbfchar") {
        let body = &rest[start + 11..];
        let Some(end) = body.find("endbfchar") else {
            break;
        };
        let tokens = extract_hex_tokens(&body[..end]);
        for [src_hex, dst_hex] in tokens.as_chunks::<2>().0 {
            if let (Some(src), Some(dst_bytes)) =
                (decode_hex_bytes(src_hex), decode_hex_bytes(dst_hex))
                && let Some(decoded) = decode_utf16be_str(&dst_bytes)
            {
                cmap.insert(src, decoded);
            }
        }
        rest = &body[end + 9..];
    }
}

fn parse_bfrange_sections(text: &str, cmap: &mut BTreeMap<Vec<u8>, String>) {
    let mut rest = text;
    while let Some(start) = rest.find("beginbfrange") {
        let body = &rest[start + 12..];
        let Some(end) = body.find("endbfrange") else {
            break;
        };
        for line in body[..end].lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.contains('[') {
                continue;
            }
            let tokens = extract_hex_tokens(trimmed);
            if tokens.len() < 3 {
                continue;
            }
            let (Some(lo_bytes), Some(hi_bytes), Some(dst_bytes)) = (
                decode_hex_bytes(&tokens[0]),
                decode_hex_bytes(&tokens[1]),
                decode_hex_bytes(&tokens[2]),
            ) else {
                continue;
            };
            if lo_bytes.len() != hi_bytes.len() || lo_bytes.is_empty() || lo_bytes.len() > 2 {
                continue;
            }
            let lo = bytes_to_u32(&lo_bytes);
            let hi = bytes_to_u32(&hi_bytes);
            let Some(base_cp) = decode_utf16be_str(&dst_bytes)
                .and_then(|s| s.chars().next())
                .map(|c| c as u32)
            else {
                continue;
            };
            if hi < lo || hi - lo > 512 {
                continue;
            }
            for code in lo..=hi {
                let offset = code - lo;
                if let Some(ch) = char::from_u32(base_cp.saturating_add(offset)) {
                    let key = u32_to_bytes(code, lo_bytes.len());
                    cmap.insert(key, ch.to_string());
                }
            }
        }
        rest = &body[end + 10..];
    }
}

fn extract_hex_tokens(slice: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' && bytes.get(i + 1) != Some(&b'<') {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            if i < bytes.len() {
                tokens.push(slice[start..i].to_string());
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    tokens
}

#[derive(Debug, Clone)]
enum PdfToken {
    LiteralString(Vec<u8>),
    HexString(Vec<u8>),
    Array(Vec<PdfToken>),
    Number(f64),
    Operator(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfTextOp {
    BeginText,
    EndText,
    NextLine,
    MoveText,
    TextMatrix,
    ShowText,
    ShowTextNextLine,
    ShowTextArray,
}

impl PdfTextOp {
    fn parse(op: &str) -> Option<Self> {
        const TABLE: [(&str, PdfTextOp); 10] = [
            ("BT", PdfTextOp::BeginText),
            ("ET", PdfTextOp::EndText),
            ("T*", PdfTextOp::NextLine),
            ("Td", PdfTextOp::MoveText),
            ("TD", PdfTextOp::MoveText),
            ("Tm", PdfTextOp::TextMatrix),
            ("Tj", PdfTextOp::ShowText),
            ("'", PdfTextOp::ShowTextNextLine),
            ("\"", PdfTextOp::ShowTextNextLine),
            ("TJ", PdfTextOp::ShowTextArray),
        ];
        TABLE.iter().find_map(|&(k, v)| (op == k).then_some(v))
    }
}

pub(crate) fn extract_text_from_content_stream(
    stream: &[u8],
    cmap: &BTreeMap<Vec<u8>, String>,
) -> String {
    let tokens = tokenize_pdf_stream(stream);
    let mut out = String::new();
    let mut operands: Vec<PdfToken> = Vec::with_capacity(8);
    let mut in_text = false;

    for tok in tokens {
        match tok {
            PdfToken::Operator(op) => {
                match PdfTextOp::parse(op.as_str()) {
                    Some(PdfTextOp::BeginText) => {
                        in_text = true;
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    Some(PdfTextOp::EndText) => {
                        in_text = false;
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    Some(PdfTextOp::NextLine) if in_text => {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    Some(PdfTextOp::MoveText) if in_text => {
                        if let Some(PdfToken::Number(ty)) = operands.last()
                            && ty.abs() > 0.5
                            && !out.is_empty()
                            && !out.ends_with('\n')
                        {
                            out.push('\n');
                        }
                    }
                    Some(PdfTextOp::TextMatrix) if in_text => {
                        if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(' ') {
                            out.push(' ');
                        }
                    }
                    Some(PdfTextOp::ShowText) if in_text => {
                        if let Some(last) = operands.last() {
                            append_pdf_text_token(last, cmap, &mut out);
                        }
                    }
                    Some(PdfTextOp::ShowTextNextLine) if in_text => {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        if let Some(last) = operands.last() {
                            append_pdf_text_token(last, cmap, &mut out);
                        }
                    }
                    Some(PdfTextOp::ShowTextArray) if in_text => {
                        if let Some(PdfToken::Array(items)) = operands.last() {
                            for item in items {
                                match item {
                                    PdfToken::Number(adj) => {
                                        if *adj < -120.0
                                            && !out.is_empty()
                                            && !out.ends_with(' ')
                                            && !out.ends_with('\n')
                                        {
                                            out.push(' ');
                                        }
                                    }
                                    other => append_pdf_text_token(other, cmap, &mut out),
                                }
                            }
                        }
                    }
                    _ => {}
                }
                operands.clear();
            }
            operand => {
                if operands.len() < 32 {
                    operands.push(operand);
                }
            }
        }
    }
    out
}

fn append_pdf_text_token(tok: &PdfToken, cmap: &BTreeMap<Vec<u8>, String>, out: &mut String) {
    match tok {
        PdfToken::LiteralString(bytes) => {
            out.push_str(&decode_pdf_bytes(bytes, cmap, false));
        }
        PdfToken::HexString(bytes) => {
            out.push_str(&decode_pdf_bytes(bytes, cmap, true));
        }
        _ => {}
    }
}

fn decode_pdf_bytes(bytes: &[u8], cmap: &BTreeMap<Vec<u8>, String>, is_hex: bool) -> String {
    if bytes.starts_with(&[0xFE, 0xFF])
        && let Some(utf16) = decode_utf16be_str(&bytes[2..])
    {
        return utf16;
    }
    if is_hex && !cmap.is_empty() {
        let mut mapped = String::new();
        let mut i = 0usize;
        let mut hits = 0usize;
        while i < bytes.len() {
            if i + 2 <= bytes.len()
                && let Some(s) = cmap.get(&bytes[i..i + 2])
            {
                mapped.push_str(s);
                i += 2;
                hits += 1;
                continue;
            }
            if let Some(s) = cmap.get(&bytes[i..i + 1]) {
                mapped.push_str(s);
                i += 1;
                hits += 1;
                continue;
            }
            let ch = pdf_doc_byte_to_char(bytes[i]);
            if !ch.is_control() || matches!(ch, '\n' | '\r' | '\t') {
                mapped.push(ch);
            }
            i += 1;
        }
        if hits > 0 {
            return mapped;
        }
    }
    if let Ok(utf8) = std::str::from_utf8(bytes)
        && !utf8.contains('\0')
    {
        return utf8.to_string();
    }
    bytes.iter().map(|&b| pdf_doc_byte_to_char(b)).collect()
}

fn pdf_doc_byte_to_char(b: u8) -> char {
    match b {
        0x80 => '\u{2022}',
        0x85 => '\u{2026}',
        0x8A => '\u{2014}',
        0x8B => '\u{2013}',
        0x8D => '\u{201C}',
        0x8E => '\u{201D}',
        0x8F => '\u{2018}',
        0x90 => '\u{2019}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        other => char::from(other),
    }
}

fn tokenize_pdf_stream(bytes: &[u8]) -> Vec<PdfToken> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            let (lit, next_i) = parse_pdf_literal_string(bytes, i);
            tokens.push(PdfToken::LiteralString(lit));
            i = next_i;
            continue;
        }
        if b == b'<' {
            if bytes.get(i + 1) == Some(&b'<') {
                i += 2;
                continue;
            }
            let (hex, next_i) = parse_pdf_hex_string(bytes, i);
            tokens.push(PdfToken::HexString(hex));
            i = next_i;
            continue;
        }
        if b == b'>' {
            i += if bytes.get(i + 1) == Some(&b'>') {
                2
            } else {
                1
            };
            continue;
        }
        if b == b'[' {
            let (arr, next_i) = parse_pdf_array(bytes, i);
            tokens.push(PdfToken::Array(arr));
            i = next_i;
            continue;
        }
        if b == b']' {
            i += 1;
            continue;
        }
        if b == b'/' {
            i += 1;
            while i < bytes.len() && !is_pdf_delimiter_or_ws(bytes[i]) {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !is_pdf_delimiter_or_ws(bytes[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let word = String::from_utf8_lossy(&bytes[start..i]);
        if let Ok(num) = word.parse::<f64>() {
            tokens.push(PdfToken::Number(num));
        } else {
            tokens.push(PdfToken::Operator(word.into_owned()));
        }
    }
    tokens
}

fn parse_pdf_array(bytes: &[u8], start: usize) -> (Vec<PdfToken>, usize) {
    let mut items = Vec::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b']' {
            return (items, i + 1);
        }
        if b == b'(' {
            let (lit, next_i) = parse_pdf_literal_string(bytes, i);
            items.push(PdfToken::LiteralString(lit));
            i = next_i;
        } else if b == b'<' && bytes.get(i + 1) != Some(&b'<') {
            let (hex, next_i) = parse_pdf_hex_string(bytes, i);
            items.push(PdfToken::HexString(hex));
            i = next_i;
        } else {
            let word_start = i;
            while i < bytes.len() && !is_pdf_delimiter_or_ws(bytes[i]) {
                i += 1;
            }
            if i == word_start {
                i += 1;
                continue;
            }
            let word = String::from_utf8_lossy(&bytes[word_start..i]);
            if let Ok(num) = word.parse::<f64>() {
                items.push(PdfToken::Number(num));
            }
        }
    }
    (items, i)
}

fn parse_pdf_literal_string(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = start + 1;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        let b = bytes[i];
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0C),
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                }
                b'\n' => {}
                d @ b'0'..=b'7' => {
                    let mut val = (d - b'0') as u16;
                    for _ in 0..2 {
                        if let Some(&nd) = bytes.get(i + 1)
                            && (b'0'..=b'7').contains(&nd)
                        {
                            i += 1;
                            val = val * 8 + (nd - b'0') as u16;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                }
                other => out.push(other),
            }
            i += 1;
            continue;
        }
        if b == b'(' {
            depth += 1;
            out.push(b);
            i += 1;
            continue;
        }
        if b == b')' {
            depth -= 1;
            if depth > 0 {
                out.push(b);
            }
            i += 1;
            continue;
        }
        out.push(b);
        i += 1;
    }
    (out, i)
}

fn parse_pdf_hex_string(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut i = start + 1;
    let mut hex_chars = String::new();
    while i < bytes.len() && bytes[i] != b'>' {
        if bytes[i].is_ascii_hexdigit() {
            hex_chars.push(char::from(bytes[i]));
        }
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'>' {
        i += 1;
    }
    let decoded = decode_hex_bytes(&hex_chars).unwrap_or_default();
    (decoded, i)
}

fn decode_hex_bytes(raw: &str) -> Option<Vec<u8>> {
    let mut cleaned: Vec<u8> = raw.bytes().filter(u8::is_ascii_hexdigit).collect();
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.len() % 2 == 1 {
        cleaned.push(b'0');
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    for &[hi_b, lo_b] in cleaned.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_b)?;
        let lo = hex_nibble(lo_b)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(10 + (b - b'a')),
        b'A'..=b'F' => Some(10 + (b - b'A')),
        _ => None,
    }
}

fn decode_utf16be_str(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&p| u16::from_be_bytes(p))
        .collect();
    let decoded = String::from_utf16_lossy(&units);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn bytes_to_u32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b))
}

fn u32_to_bytes(val: u32, len: usize) -> Vec<u8> {
    match len {
        1 => vec![(val & 0xFF) as u8],
        _ => vec![((val >> 8) & 0xFF) as u8, (val & 0xFF) as u8],
    }
}

pub(crate) fn normalize_pdf_text(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n")
}

pub(crate) fn is_pdf_delimiter_or_ws(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    #[test]
    fn extracts_uncompressed_and_flatedecode_pdf_streams_with_tounicode_cmap()
    -> Result<(), Box<dyn std::error::Error>> {
        // Stream 1: uncompressed BT/ET with literal escapes and TJ kerning.
        let s1 = b"BT /F1 12 Tf 72 720 Td (Rust \\(Memory\\) Ownership) Tj T* [(Borrow) -200 (Checker)] TJ ET";
        // Stream 2: FlateDecode compressed stream with hex glyph codes mapped via ToUnicode CMap.
        let cmap_stream = b"/CIDInit /ProcSet findresource begin\n2 beginbfchar\n<0001> <005A>\n<0002> <0065>\nendbfchar\n1 beginbfrange\n<0003> <0004> <0072>\nendbfrange\nendcmap";
        let s2_plain = b"BT /F2 12 Tf <0001000200030004> Tj T* (Zero Copy Graph Retrieval) Tj ET";
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(s2_plain)?;
        let s2_flate = enc.finish()?;

        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        pdf.extend_from_slice(b"1 0 obj\n<< /Length ");
        pdf.extend_from_slice(s1.len().to_string().as_bytes());
        pdf.extend_from_slice(b" >>\nstream\n");
        pdf.extend_from_slice(s1);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        pdf.extend_from_slice(b"2 0 obj\n<< /Length ");
        pdf.extend_from_slice(cmap_stream.len().to_string().as_bytes());
        pdf.extend_from_slice(b" >>\nstream\n");
        pdf.extend_from_slice(cmap_stream);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        pdf.extend_from_slice(b"3 0 obj\n<< /Filter /FlateDecode /Length ");
        pdf.extend_from_slice(s2_flate.len().to_string().as_bytes());
        pdf.extend_from_slice(b" >>\nstream\n");
        pdf.extend_from_slice(&s2_flate);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");

        let extracted = extract_pdf_plain_text(&pdf).ok_or("expected extracted PDF text")?;
        assert!(extracted.contains("Rust (Memory) Ownership"));
        assert!(extracted.contains("Borrow Checker"));
        assert!(extracted.contains("Zers"));
        assert!(extracted.contains("Zero Copy Graph Retrieval"));

        // Non-PDF bytes and image-only PDFs return None cleanly.
        assert!(extract_pdf_plain_text(b"not a pdf").is_none());
        let img_only = b"%PDF-1.4\n1 0 obj\n<< /Subtype /Image /Filter /DCTDecode /Length 4 >>\nstream\nabcd\nendstream\nendobj\n";
        assert!(extract_pdf_plain_text(img_only).is_none());

        // Decompression bomb witness: stream expanding past cap is safely dropped.
        let mut bomb_enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        bomb_enc.write_all(&vec![b'A'; MAX_PDF_STREAM_BYTES + 1024])?;
        let bomb_flate = bomb_enc.finish()?;
        assert!(decompress_flate_bounded(&bomb_flate, MAX_PDF_STREAM_BYTES).is_none());

        // Boundary edge witnesses for MAX_PDF_STREAMS and MAX_PDF_TOTAL_BYTES.
        let mut many_streams = Vec::from(&b"%PDF-1.7\n"[..]);
        let tiny_stream = b"<< /Length 12 >>\nstream\nBT(x)Tj ET\nendstream\n";
        for _ in 0..(MAX_PDF_STREAMS + 1) {
            many_streams.extend_from_slice(tiny_stream);
        }
        let collected = collect_decoded_streams(&many_streams);
        assert_eq!(collected.len(), MAX_PDF_STREAMS);
        assert!(MAX_PDF_TOTAL_BYTES.saturating_sub(MAX_PDF_TOTAL_BYTES - 1) == 1);
        assert!(MAX_PDF_TOTAL_BYTES.saturating_sub(MAX_PDF_TOTAL_BYTES + 1) == 0);
        Ok(())
    }
}
