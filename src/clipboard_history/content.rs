// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Pure clipboard payload and legacy history codecs, adapted from the pinned
//! lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321 clipboard_store.rs
//! and clipboard_monitor.rs. No local files, system clipboard or clock are
//! accessed here. File URI strings are display metadata, never dereferenced.
use lawn_toolkit::base::{
    hash::{Algorithm, CryptographicHash},
    json::Value,
    strings, url,
};
use std::{collections::BTreeSet, io};

pub type ClipboardPayload = Vec<(Vec<u8>, Vec<u8>)>;
pub const MAX_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;
pub const INDEXED_TEXT_LENGTH: usize = 8192;
pub const DEFAULT_LIMIT: usize = 200;
pub const INDEX_NAME: &str = "index.json";
pub const PASSWORD_HINT: &[u8] = b"x-kde-passwordManagerHint";
pub const ENTRY_TYPE: &[u8] = b"application/x-cutefish-clipboard-history";
pub const SERVICES_TYPE: &[u8] = b"application/x-cutefish-clipboard";
const URI_LIST: &[u8] = b"text/uri-list";
const TEXT_TYPES: [&[u8]; 4] = [
    b"text/plain;charset=utf-8",
    b"text/plain",
    b"UTF8_STRING",
    b"STRING",
];
const MAX_OFFERED_FORMATS: usize = 256;
const MAX_FORMAT_RECORDS: usize = 64;
const MAX_MIME_BYTES: usize = 255;
const MAX_FILES: usize = 4096;
pub(crate) const MAX_BODY_BYTES: usize =
    MAX_PAYLOAD_SIZE + MAX_FORMAT_RECORDS * (MAX_MIME_BYTES + 22);
pub(crate) const MAX_INDEX_BYTES: usize = 32 * 1024 * 1024;
const MAX_INDEX_TOKENS: usize = 1_000_000;
const MAX_INDEX_RECORDS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Text = 0,
    Image = 1,
    Files = 2,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub key: String,
    pub kind: Kind,
    pub copied: Option<i64>,
    pub text: String,
    pub files: Vec<String>,
    pub image_type: String,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn valid_mime(t: &[u8]) -> bool {
    !t.is_empty() && t.len() <= MAX_MIME_BYTES && !t.iter().any(|b| b.is_ascii_control())
}

/// Exact source capture precedence, with a stricter ambiguity/privacy gate.
/// The source monitor advertises both own markers together, but exclusion of
/// either exact marker is intentional even if the other is absent. These
/// strings never prove owner, identity or privilege. The trusted compositor
/// selection/offer contract (#19) must authenticate the complete offered MIME
/// list and actual owner before any body fetch or self-selection correlation.
pub fn formats_to_keep(offered: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let has = |s: &[u8]| offered.iter().any(|x| x == s);
    let mut formats = Vec::new();
    if offered.len() > MAX_OFFERED_FORMATS
        || has(PASSWORD_HINT)
        || has(ENTRY_TYPE)
        || has(SERVICES_TYPE)
    {
        return formats;
    }
    if has(URI_LIST) {
        formats.push(URI_LIST.to_vec());
    }
    if let Some(t) = TEXT_TYPES.iter().find(|t| has(t)) {
        formats.push(t.to_vec());
    }
    if formats.is_empty() {
        if has(b"image/png") {
            formats.push(b"image/png".to_vec());
        } else if let Some(t) = offered.iter().find(|t| t.starts_with(b"image/")) {
            if !valid_mime(t) {
                return Vec::new();
            }
            formats.push(t.clone());
        }
    }
    formats
}

fn validate_payload(payload: &ClipboardPayload) -> io::Result<()> {
    if payload.is_empty() || payload.len() > MAX_FORMAT_RECORDS {
        return Err(invalid("invalid clipboard format record count"));
    }
    let mut total = 0usize;
    for (t, d) in payload {
        if !valid_mime(t) || t == PASSWORD_HINT || t == ENTRY_TYPE {
            return Err(invalid("invalid or excluded clipboard format"));
        }
        total = total
            .checked_add(d.len())
            .ok_or_else(|| invalid("clipboard payload too large"))?;
        if total > MAX_PAYLOAD_SIZE {
            return Err(invalid("clipboard payload too large"));
        }
    }
    Ok(())
}

/// New captured payloads must have exactly the formats/order selected from
/// the trusted offer. This does not establish that an offer was authentic;
/// the compositor's selection/session adapter remains mandatory.
pub fn validate_capture(payload: &ClipboardPayload) -> io::Result<()> {
    validate_payload(payload)?;
    let offered: Vec<_> = payload.iter().map(|(t, _)| t.clone()).collect();
    if formats_to_keep(&offered) != offered {
        return Err(invalid(
            "clipboard payload is not a selected capture format set",
        ));
    }
    Ok(())
}

/// Source hashes native-endian u64 payload lengths, not little-endian by
/// decree. Preserve the original host-architecture digest for legacy keys;
/// portability across differently endian architectures was not guaranteed.
pub fn key_for(payload: &ClipboardPayload) -> String {
    let mut hash = CryptographicHash::new(Algorithm::Sha256);
    for (t, bytes) in payload {
        hash.add_data(t);
        hash.add_data([0]);
        hash.add_data((bytes.len() as u64).to_ne_bytes());
        hash.add_data(bytes);
    }
    strings::to_hex(&hash.result())
}

pub(crate) fn left_utf16(s: &str, max: usize) -> &str {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        n += c.len_utf16();
        if n > max {
            return &s[..i];
        }
    }
    s
}

fn indexed_files(files: &[String]) -> String {
    let mut text = String::new();
    let mut remaining = INDEXED_TEXT_LENGTH;
    for (i, file) in files.iter().enumerate() {
        if i != 0 {
            if remaining == 0 {
                break;
            }
            text.push('\n');
            remaining -= 1;
        }
        let part = left_utf16(file, remaining);
        text.push_str(part);
        remaining -= part.encode_utf16().count();
        if part.len() != file.len() {
            break;
        }
    }
    text
}

pub fn describe(payload: &ClipboardPayload) -> io::Result<Option<ClipboardEntry>> {
    validate_payload(payload)?;
    let mut entry = ClipboardEntry::default();
    let mut text = String::new();
    let mut files = Vec::new();
    let mut file_bytes = 0usize;
    let mut image_type = None;
    for (t, data) in payload {
        if t == URI_LIST {
            for line in strings::sanitized_utf8(data)
                .split('\n')
                .map(strings::trimmed)
            {
                if !line.is_empty()
                    && !line.starts_with('#')
                    && let Some(path) = url::to_local_file(line)
                {
                    let path = path.to_string_lossy().into_owned();
                    file_bytes = file_bytes
                        .checked_add(path.len())
                        .ok_or_else(|| invalid("clipboard file metadata too large"))?;
                    if files.len() == MAX_FILES || file_bytes > MAX_PAYLOAD_SIZE {
                        return Err(invalid("clipboard file metadata too large"));
                    }
                    files.push(path);
                }
            }
        } else if TEXT_TYPES.contains(&t.as_slice()) {
            if text.is_empty() {
                text = if t == b"STRING" {
                    strings::latin1_to_utf8(data)
                } else {
                    strings::sanitized_utf8(data).into_owned()
                };
            }
        } else if t.starts_with(b"image/") && !data.is_empty() {
            image_type = Some(t);
        }
    }
    if !files.is_empty() {
        entry.kind = Kind::Files;
        entry.text = indexed_files(&files);
        entry.files = files;
    } else if !strings::trimmed(&text).is_empty() {
        entry.text = left_utf16(&text, INDEXED_TEXT_LENGTH).into();
    } else if let Some(t) = image_type {
        entry.kind = Kind::Image;
        entry.image_type = strings::sanitized_utf8(t).into_owned();
    } else {
        return Ok(None);
    }
    entry.key = key_for(payload);
    Ok(Some(entry))
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 255
        && key != INDEX_NAME
        && !key.starts_with('.')
        && !key.contains(['/', '\\'])
        && !key.bytes().any(|b| b.is_ascii_control())
}

pub fn hash_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn validate_entry(entry: &ClipboardEntry) -> io::Result<()> {
    if !valid_key(&entry.key)
        || entry.text.len() > INDEXED_TEXT_LENGTH * 4
        || entry.text.encode_utf16().count() > INDEXED_TEXT_LENGTH
        || entry.files.len() > MAX_FILES
        || entry.image_type.len() > MAX_MIME_BYTES * 3
    {
        return Err(invalid("invalid clipboard index entry"));
    }
    if entry
        .files
        .iter()
        .try_fold(0usize, |n, p| n.checked_add(p.len()))
        .is_none_or(|n| n > MAX_PAYLOAD_SIZE)
    {
        return Err(invalid("clipboard file metadata too large"));
    }
    Ok(())
}

fn entry_to_json(entry: &ClipboardEntry) -> Value {
    let mut v = Value::object(vec![
        ("key".into(), Value::String(entry.key.clone())),
        ("kind".into(), Value::Number(entry.kind as u8 as f64)),
    ]);
    if let Some(ms) = entry.copied {
        v.insert("copied".into(), Value::Number(ms as f64));
    }
    v.insert("text".into(), Value::String(entry.text.clone()));
    v.insert(
        "files".into(),
        Value::Array(entry.files.iter().cloned().map(Value::String).collect()),
    );
    v.insert("imageType".into(), Value::String(entry.image_type.clone()));
    v
}

fn entry_from_json(v: &Value) -> io::Result<ClipboardEntry> {
    if !matches!(v, Value::Object(_)) {
        return Err(invalid("malformed clipboard index entry"));
    }
    let key = v["key"].as_str("");
    let text = v["text"].as_str("");
    let image_type = v["imageType"].as_str("");
    let files = v["files"].to_array();
    if !valid_key(key)
        || text.encode_utf16().count() > INDEXED_TEXT_LENGTH
        || image_type.len() > MAX_MIME_BYTES * 3
        || files.len() > MAX_FILES
        || (v.contains("files") && !matches!(v["files"], Value::Array(_)))
        || files.iter().any(|x| !matches!(x, Value::String(_)))
        || files
            .iter()
            .try_fold(0usize, |n, x| n.checked_add(x.as_str("").len()))
            .is_none_or(|n| n > MAX_PAYLOAD_SIZE)
    {
        return Err(invalid("invalid clipboard index entry"));
    }
    let entry = ClipboardEntry {
        key: key.into(),
        kind: match v["kind"].to_int(-1) {
            0 => Kind::Text,
            1 => Kind::Image,
            2 => Kind::Files,
            _ => return Err(invalid("invalid clipboard index kind")),
        },
        copied: matches!(v["copied"], Value::Number(_)).then(|| v["copied"].to_int(0)),
        text: text.into(),
        files: files.iter().map(|x| x.as_str("").into()).collect(),
        image_type: image_type.into(),
    };
    validate_entry(&entry)?;
    Ok(entry)
}

// Resource preflight only: the Toolkit remains the actual JSON parser.
// Bound nesting and punctuation outside strings before constructing a
// potentially huge array/object tree from a malformed local index.
fn validate_json_budget(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(invalid("clipboard index too large"));
    }
    let (mut depth, mut tokens) = (0usize, 0usize);
    let (mut string, mut escape) = (false, false);
    for &b in bytes {
        if string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        match b {
            b'"' => string = true,
            b'[' | b'{' => {
                depth += 1;
                tokens += 1;
                if depth > 8 {
                    return Err(invalid("clipboard index nesting exceeded"));
                }
            }
            b']' | b'}' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| invalid("malformed clipboard index"))?
            }
            b',' | b':' => tokens += 1,
            _ => {}
        }
        if tokens > MAX_INDEX_TOKENS {
            return Err(invalid("clipboard index token budget exceeded"));
        }
    }
    if string || depth != 0 {
        return Err(invalid("malformed clipboard index"));
    }
    Ok(())
}

pub fn decode_index(bytes: &[u8], limit: usize) -> io::Result<Vec<ClipboardEntry>> {
    if limit == 0 || limit > DEFAULT_LIMIT {
        return Err(invalid("invalid clipboard history limit"));
    }
    validate_json_budget(bytes)?;
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid clipboard index UTF-8"))?;
    let Some(Value::Array(values)) = Value::parse(text) else {
        return Err(invalid("malformed clipboard index"));
    };
    if values.len() > MAX_INDEX_RECORDS {
        return Err(invalid("clipboard index record bound exceeded"));
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for v in &values {
        let item = entry_from_json(v)?;
        if !seen.insert(item.key.clone()) {
            return Err(invalid("duplicate clipboard index key"));
        }
        if entries.len() < limit {
            entries.push(item);
        }
    }
    Ok(entries)
}

pub fn encode_index(entries: &[ClipboardEntry]) -> io::Result<Vec<u8>> {
    if entries.len() > DEFAULT_LIMIT {
        return Err(invalid("clipboard index record bound exceeded"));
    }
    let mut seen = BTreeSet::new();
    // Count a conservative upper bound for escaped strings and structural
    // overhead before allocating either the Toolkit Value tree or JSON text.
    let mut encoded_bound = 2usize;
    for entry in entries {
        validate_entry(entry)?;
        if !seen.insert(&entry.key) {
            return Err(invalid("duplicate clipboard index key"));
        }
        encoded_bound = encoded_bound
            .checked_add(256)
            .ok_or_else(|| invalid("clipboard index too large"))?;
        for s in [&entry.key, &entry.text, &entry.image_type]
            .into_iter()
            .chain(entry.files.iter())
        {
            let string_bound = s
                .bytes()
                .try_fold(3usize, |n, b| {
                    n.checked_add(match b {
                        0..=31 => 6,
                        b'"' | b'\\' => 2,
                        _ => 1,
                    })
                })
                .ok_or_else(|| invalid("clipboard index too large"))?;
            encoded_bound = encoded_bound
                .checked_add(string_bound)
                .ok_or_else(|| invalid("clipboard index too large"))?;
        }
        if encoded_bound > MAX_INDEX_BYTES {
            return Err(invalid("clipboard index too large"));
        }
    }
    let bytes = Value::Array(entries.iter().map(entry_to_json).collect())
        .serialize(true)
        .into_bytes();
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(invalid("clipboard index too large"));
    }
    Ok(bytes)
}

pub fn encode_body(payload: &ClipboardPayload) -> io::Result<Vec<u8>> {
    validate_payload(payload)?;
    let mut body = Vec::new();
    for (t, d) in payload {
        body.extend(t);
        body.push(b'\n');
        body.extend(d.len().to_string().bytes());
        body.push(b'\n');
        body.extend(d);
    }
    Ok(body)
}

pub fn decode_body(mut bytes: &[u8]) -> io::Result<ClipboardPayload> {
    if bytes.is_empty() || bytes.len() > MAX_BODY_BYTES {
        return Err(invalid("invalid clipboard body size"));
    }
    let mut result = Vec::new();
    let mut total = 0usize;
    while !bytes.is_empty() {
        if result.len() == MAX_FORMAT_RECORDS {
            return Err(invalid("clipboard body record bound exceeded"));
        }
        let split = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| invalid("malformed clipboard body format"))?;
        let mime = &bytes[..split];
        if !valid_mime(mime) || mime == PASSWORD_HINT || mime == ENTRY_TYPE {
            return Err(invalid("invalid or excluded clipboard body format"));
        }
        bytes = &bytes[split + 1..];
        let split = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| invalid("malformed clipboard body length"))?;
        let length = &bytes[..split];
        if length.is_empty() || length.len() > 20 || !length.iter().all(u8::is_ascii_digit) {
            return Err(invalid("invalid clipboard body length"));
        }
        let n = std::str::from_utf8(length)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| invalid("invalid clipboard body length"))?;
        bytes = &bytes[split + 1..];
        total = total
            .checked_add(n)
            .ok_or_else(|| invalid("clipboard body too large"))?;
        if total > MAX_PAYLOAD_SIZE || n > bytes.len() {
            return Err(invalid("truncated or oversized clipboard body"));
        }
        result.push((mime.to_vec(), bytes[..n].to_vec()));
        bytes = &bytes[n..];
    }
    Ok(result)
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
