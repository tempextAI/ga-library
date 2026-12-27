//! Pure-Rust PDF indirect object indexing, `/ObjStm` unpacking, and bounded
//! chained stream filter decoding (`/FlateDecode`, `/ASCII85Decode`, `/ASCIIHexDecode`).

use std::collections::BTreeMap;

use super::pdf_pages::{MAX_PDF_OBJECTS, dict_has_type, find_pdf_key};
use super::pdf_text::{
    MAX_PDF_STREAM_BYTES, decompress_flate_bounded, find_subslice, is_pdf_delimiter_or_ws,
};

/// Maximum chained `/Filter [...]` entries applied to a single stream (`8`).
pub(super) const MAX_FILTER_CHAIN: usize = 8;
/// Maximum PDF 1.5+ `/ObjStm` compressed object streams unpacked per document (`256`).
pub(super) const MAX_OBJSTM_STREAMS: usize = 256;
/// Maximum embedded objects unpacked from a single `/ObjStm` (`4,096`).
const MAX_OBJSTM_ENTRIES: usize = 4_096;
/// Maximum cumulative decompressed bytes across all `/ObjStm` streams (`16 MiB`).
const MAX_OBJSTM_TOTAL_BYTES: usize = 16 * 1024 * 1024;

/// Supported pure-Rust PDF stream filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PdfStreamFilter {
    Flate,
    Ascii85,
    AsciiHex,
    Unsupported,
}

/// One indexed PDF indirect object (`<num> <gen> obj ... endobj`), either borrowed
/// directly from the PDF buffer or owned after unpacking a PDF 1.5+ `/ObjStm`.
#[derive(Debug, Clone)]
pub(super) struct PdfIndirectObj<'a> {
    pub(super) dict_text: String,
    pub(super) raw_stream: Option<&'a [u8]>,
}

/// Decode a PDF stream according to its dictionary `/Filter` entry (single name or
/// left-to-right filter array) with strict `cap` enforcement on every stage.
pub(crate) fn decode_pdf_stream_by_dict(
    dict_slice: &[u8],
    raw_stream: &[u8],
    cap: usize,
) -> Option<Vec<u8>> {
    let filters = parse_dict_filters(dict_slice);
    if filters.is_empty() {
        return (raw_stream.len() <= cap).then(|| raw_stream.to_vec());
    }
    let mut current = raw_stream.to_vec();
    for filter in filters.into_iter().take(MAX_FILTER_CHAIN) {
        current = match filter {
            PdfStreamFilter::Flate => decompress_flate_bounded(&current, cap)?,
            PdfStreamFilter::Ascii85 => decode_ascii85_bounded(&current, cap)?,
            PdfStreamFilter::AsciiHex => decode_ascii_hex_bounded(&current, cap)?,
            PdfStreamFilter::Unsupported => return None,
        };
    }
    Some(current)
}

pub(super) fn parse_dict_filters(dict: &[u8]) -> Vec<PdfStreamFilter> {
    let text = String::from_utf8_lossy(dict);
    let recent = text.rfind("<<").map_or(text.as_ref(), |pos| &text[pos..]);
    let Some(pos) = find_pdf_key(recent, "/Filter") else {
        return Vec::new();
    };
    let rest = recent[pos + "/Filter".len()..].trim_start();
    if let Some(after_bracket) = rest.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return vec![PdfStreamFilter::Unsupported];
        };
        let inside = &after_bracket[..end];
        let mut out = Vec::new();
        for token in inside.split('/') {
            let name = token
                .split(|c: char| c.is_ascii_whitespace() || matches!(c, '[' | ']' | '<' | '>'))
                .next()
                .unwrap_or("")
                .trim();
            if !name.is_empty() {
                out.push(classify_filter_name(name));
            }
        }
        return out;
    }
    if let Some(after_slash) = rest.strip_prefix('/') {
        let name = after_slash
            .split(|c: char| {
                c.is_ascii_whitespace() || matches!(c, '/' | '[' | ']' | '<' | '>' | '(' | ')')
            })
            .next()
            .unwrap_or("");
        if !name.is_empty() {
            return vec![classify_filter_name(name)];
        }
    }
    Vec::new()
}

fn classify_filter_name(name: &str) -> PdfStreamFilter {
    match name {
        "FlateDecode" | "Fl" => PdfStreamFilter::Flate,
        "ASCII85Decode" | "A85" => PdfStreamFilter::Ascii85,
        "ASCIIHexDecode" | "AHx" => PdfStreamFilter::AsciiHex,
        _ => PdfStreamFilter::Unsupported,
    }
}

/// Pure-Rust bounded Adobe ASCII85 (`/ASCII85Decode`) decoder (PDF 1.7 §7.4.3).
pub(crate) fn decode_ascii85_bounded(raw: &[u8], cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut group = [0u32; 5];
    let mut count = 0usize;
    let mut i = 0usize;

    while i < raw.len() {
        let b = raw[i];
        i += 1;
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'~' {
            if raw.get(i) == Some(&b'>') {
                break;
            }
            return None;
        }
        if b == b'z' {
            if count != 0 {
                return None;
            }
            if out.len().saturating_add(4) > cap {
                return None;
            }
            out.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        if !(b'!'..=b'u').contains(&b) {
            return None;
        }
        group[count] = u32::from(b - b'!');
        count += 1;
        if count == 5 {
            let val = ascii85_tuple_to_u32(&group)?;
            if out.len().saturating_add(4) > cap {
                return None;
            }
            out.extend_from_slice(&val.to_be_bytes());
            count = 0;
        }
    }

    if count == 1 {
        return None;
    }
    if count > 1 {
        for slot in group.iter_mut().skip(count) {
            *slot = 84;
        }
        let val = ascii85_tuple_to_u32(&group)?;
        let emit = count - 1;
        if out.len().saturating_add(emit) > cap {
            return None;
        }
        out.extend_from_slice(&val.to_be_bytes()[..emit]);
    }
    Some(out)
}

fn ascii85_tuple_to_u32(group: &[u32; 5]) -> Option<u32> {
    let mut acc: u64 = 0;
    for &digit in group {
        acc = acc.checked_mul(85)?.checked_add(u64::from(digit))?;
    }
    u32::try_from(acc).ok()
}

/// Pure-Rust bounded `/ASCIIHexDecode` decoder (PDF 1.7 §7.4.2).
pub(crate) fn decode_ascii_hex_bounded(raw: &[u8], cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    for &b in raw {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'>' {
            break;
        }
        let nibble = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return None,
        };
        if let Some(hi) = high.take() {
            if out.len() >= cap {
                return None;
            }
            out.push((hi << 4) | nibble);
        } else {
            high = Some(nibble);
        }
    }
    if let Some(hi) = high {
        if out.len() >= cap {
            return None;
        }
        out.push(hi << 4);
    }
    Some(out)
}

pub(super) fn index_indirect_objects(bytes: &[u8]) -> BTreeMap<u32, PdfIndirectObj<'_>> {
    let mut map = BTreeMap::new();
    let mut cursor = 0usize;

    while cursor < bytes.len() && map.len() < MAX_PDF_OBJECTS {
        let Some(rel_obj) = find_subslice(&bytes[cursor..], b" obj") else {
            break;
        };
        let obj_kw = cursor + rel_obj;
        let after_kw = obj_kw + 4;
        if !matches!(
            bytes.get(after_kw),
            Some(b'\n' | b'\r' | b' ' | b'\t' | b'<')
        ) {
            cursor = after_kw;
            continue;
        }
        let Some(obj_num) = parse_preceding_obj_number(bytes, obj_kw) else {
            cursor = after_kw;
            continue;
        };
        let Some(rel_end) = find_subslice(&bytes[after_kw..], b"endobj") else {
            break;
        };
        let body = &bytes[after_kw..after_kw + rel_end];
        cursor = after_kw + rel_end + 6;

        let (dict_bytes, raw_stream) = split_obj_dict_and_stream(body);
        map.insert(
            obj_num,
            PdfIndirectObj {
                dict_text: String::from_utf8_lossy(dict_bytes).into_owned(),
                raw_stream,
            },
        );
    }
    unpack_object_streams(&mut map);
    map
}

/// Unpack PDF 1.5+ `/Type /ObjStm` compressed object streams (ISO 32000-1 §7.5.7)
/// so `/Catalog`, `/Pages`, and `/Page` objects stored inside Flate streams are
/// indexed alongside top-level indirect objects.
pub(super) fn unpack_object_streams(map: &mut BTreeMap<u32, PdfIndirectObj<'_>>) {
    let objstm_ids: Vec<u32> = map
        .iter()
        .filter(|(_, obj)| obj.raw_stream.is_some() && dict_has_type(&obj.dict_text, "ObjStm"))
        .map(|(&id, _)| id)
        .take(MAX_OBJSTM_STREAMS)
        .collect();
    if objstm_ids.is_empty() {
        return;
    }

    let mut total_decoded = 0usize;
    let mut unpacked: Vec<(u32, String)> = Vec::new();
    for id in objstm_ids {
        if map.len().saturating_add(unpacked.len()) >= MAX_PDF_OBJECTS {
            break;
        }
        let Some(obj) = map.get(&id) else {
            continue;
        };
        let Some(raw) = obj.raw_stream else {
            continue;
        };
        let Some(entry_count) = parse_pdf_usize(&obj.dict_text, "/N") else {
            continue;
        };
        let Some(first_offset) = parse_pdf_usize(&obj.dict_text, "/First") else {
            continue;
        };
        if entry_count == 0 || entry_count > MAX_OBJSTM_ENTRIES {
            continue;
        }
        let remaining = MAX_OBJSTM_TOTAL_BYTES.saturating_sub(total_decoded);
        let cap = MAX_PDF_STREAM_BYTES.min(remaining);
        if cap == 0 {
            break;
        }
        let Some(decoded) = decode_pdf_stream_by_dict(obj.dict_text.as_bytes(), raw, cap) else {
            continue;
        };
        total_decoded = total_decoded.saturating_add(decoded.len());
        if first_offset > decoded.len() {
            continue;
        }
        let header = String::from_utf8_lossy(&decoded[..first_offset]);
        let nums: Vec<usize> = header
            .split_whitespace()
            .filter_map(|tok| tok.parse::<usize>().ok())
            .take(entry_count.saturating_mul(2))
            .collect();
        let pairs_len = (nums.len() / 2).min(entry_count);
        for i in 0..pairs_len {
            let Ok(embedded_id) = u32::try_from(nums[i * 2]) else {
                continue;
            };
            let rel_start = nums[i * 2 + 1];
            let Some(start) = first_offset.checked_add(rel_start) else {
                continue;
            };
            let end = if i + 1 < pairs_len {
                let Some(next_start) = first_offset.checked_add(nums[(i + 1) * 2 + 1]) else {
                    continue;
                };
                next_start
            } else {
                decoded.len()
            };
            if start < end && end <= decoded.len() {
                let body = String::from_utf8_lossy(&decoded[start..end])
                    .trim()
                    .to_string();
                if !body.is_empty() {
                    unpacked.push((embedded_id, body));
                }
            }
        }
    }

    for (embedded_id, dict_text) in unpacked {
        if map.len() >= MAX_PDF_OBJECTS {
            break;
        }
        map.entry(embedded_id).or_insert(PdfIndirectObj {
            dict_text,
            raw_stream: None,
        });
    }
}

fn parse_pdf_usize(dict: &str, key: &str) -> Option<usize> {
    let pos = find_pdf_key(dict, key)?;
    let rest = dict[pos + key.len()..].trim_start();
    let token = rest
        .split(|c: char| {
            c.is_ascii_whitespace() || matches!(c, '/' | '[' | ']' | '<' | '>' | '(' | ')')
        })
        .next()?;
    token.parse::<usize>().ok()
}

pub(super) fn expand_content_refs(
    objects: &BTreeMap<u32, PdfIndirectObj<'_>>,
    refs: Vec<u32>,
) -> Vec<u32> {
    let mut expanded = Vec::with_capacity(refs.len());
    for id in refs {
        if let Some(obj) = objects.get(&id)
            && obj.raw_stream.is_none()
            && obj.dict_text.trim_start().starts_with('[')
        {
            let nested = parse_bare_ref_array(&obj.dict_text);
            if !nested.is_empty() {
                expanded.extend(nested);
                continue;
            }
        }
        expanded.push(id);
    }
    expanded
}

fn parse_bare_ref_array(text: &str) -> Vec<u32> {
    let Some(after_bracket) = text.trim_start().strip_prefix('[') else {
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

fn parse_preceding_obj_number(bytes: &[u8], obj_kw: usize) -> Option<u32> {
    let min_start = obj_kw.saturating_sub(32);
    let mut start = obj_kw;
    while start > min_start {
        let b = bytes[start - 1];
        if b.is_ascii_digit() || matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            start -= 1;
        } else {
            break;
        }
    }
    let prefix = std::str::from_utf8(&bytes[start..obj_kw]).ok()?;
    let tokens: Vec<&str> = prefix.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let _gen: u32 = tokens[tokens.len() - 1].parse().ok()?;
    tokens[tokens.len() - 2].parse::<u32>().ok()
}

fn split_obj_dict_and_stream(body: &[u8]) -> (&[u8], Option<&[u8]>) {
    let mut pos = 0usize;
    while pos < body.len() {
        let Some(rel) = find_subslice(&body[pos..], b"stream") else {
            return (body, None);
        };
        let kw = pos + rel;
        if kw > 0 && !is_pdf_delimiter_or_ws(body[kw - 1]) {
            pos = kw + 6;
            continue;
        }
        let after = kw + 6;
        let data_start = if body.get(after..after + 2) == Some(b"\r\n") {
            after + 2
        } else if matches!(body.get(after), Some(b'\n' | b'\r')) {
            after + 1
        } else {
            pos = after;
            continue;
        };
        let Some(rel_end) = find_subslice(&body[data_start..], b"endstream") else {
            return (&body[..kw], None);
        };
        let mut data_end = data_start + rel_end;
        while data_end > data_start && matches!(body[data_end - 1], b'\r' | b'\n') {
            data_end -= 1;
        }
        return (&body[..kw], Some(&body[data_start..data_end]));
    }
    (body, None)
}
