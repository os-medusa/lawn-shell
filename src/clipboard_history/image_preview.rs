// SPDX-License-Identifier: GPL-3.0-only
// Source-informed: lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
// src/shell/clipboard/clipboard_picker_images.rs. Original source notice:
// Copyright 2026 Reion Wong; see LICENSES/Cutefish-BSD-3-Clause.txt.
//! Source image preview geometry and bounded selected-body decoder. Run one
//! item at a time on the existing serial Shell worker, after the host has
//! admitted the current frame, seat/session and exact store incarnation.
//! No directory scan, arbitrary file URI, network, clipboard or window I/O.
//! The first source image MIME must match indexed image metadata. Only PNG
//! currently has an explicitly bounded decoder in this module; other legacy
//! image formats stay inert until their own safe bounds are established.
use super::{
    content::{self, Kind},
    store::ClipboardStore,
};
use lawn_toolkit::{
    base::geometry::Size,
    ui::bitmap::{Bitmap, Format, Scaling, scaled_size},
};
use std::io::{self, Cursor};

const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: usize = 8 * 1024 * 1024; // covers ordinary 3840×2160 screenshots
const MAX_RGBA: usize = MAX_PIXELS * 4;
const MAX_DECODER: usize = 32 * 1024 * 1024;
const MAX_CHUNKS: usize = 4096;
const THUMBNAIL_SIDE: i32 = 48;
const MAX_PREVIEW_SIDE: u32 = 2048;
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewBox {
    width: u32,
    height: u32,
}
impl PreviewBox {
    /// Physical pixel pane size from the existing configured host geometry.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0 && width <= MAX_PREVIEW_SIDE && height <= MAX_PREVIEW_SIDE)
            .then_some(Self { width, height })
    }
    fn size(self) -> Size {
        Size::new(self.width as i32, self.height as i32)
    }
}

/// A local result correlation token, not trusted session/frame authentication.
/// The owning view must mint a nonreused serial for each selected/current
/// visible image request and reject a response on retirement/rebind/change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRequest {
    frame: u64,
    serial: u64,
    view_revision: u64,
    generation: u64,
    key: String,
    pane: PreviewBox,
}
impl PreviewRequest {
    pub fn new(
        frame: u64,
        serial: u64,
        view_revision: u64,
        generation: u64,
        key: &str,
        pane: PreviewBox,
    ) -> Option<Self> {
        (frame != 0
            && frame != u64::MAX
            && serial != 0
            && serial != u64::MAX
            && view_revision != 0
            && view_revision != u64::MAX
            && generation != u64::MAX
            && content::valid_key(key))
        .then(|| Self {
            frame,
            serial,
            view_revision,
            generation,
            key: key.into(),
            pane,
        })
    }
    pub fn frame(&self) -> u64 {
        self.frame
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn view_revision(&self) -> u64 {
        self.view_revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn pane(&self) -> PreviewBox {
        self.pane
    }
}

/// Only bounded premultiplied Toolkit pixels, never original bytes or a path.
/// Reject stale correlation before exposing either thumbnail or full preview.
#[derive(Clone)]
pub struct PreviewPixels {
    request: PreviewRequest,
    thumbnail: Bitmap<'static>,
    preview: Bitmap<'static>,
}
impl PreviewPixels {
    pub fn request(&self) -> &PreviewRequest {
        &self.request
    }
    pub fn thumbnail(&self) -> &Bitmap<'static> {
        &self.thumbnail
    }
    pub fn preview(&self) -> &Bitmap<'static> {
        &self.preview
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Worker-only selected body read with exact current indexed key and generation.
/// `ClipboardStore::payload` already checks fd-relative path, revision, bounded
/// body and full native-endian digest where the legacy key is a content hash.
/// A short legacy key is never treated as a digest, but still needs its exact
/// checked indexed body and revision. Unknown/mismatched MIME stays inert.
pub fn load_preview(
    store: &ClipboardStore,
    request: PreviewRequest,
) -> io::Result<Option<PreviewPixels>> {
    if store.is_faulted() {
        return Err(invalid("clipboard storage unavailable"));
    }
    if request.generation != store.generation() {
        return Ok(None);
    }
    let Some(entry) = store
        .entries()
        .iter()
        .find(|e| e.key == request.key && e.kind == Kind::Image && e.image_type == "image/png")
    else {
        return Ok(None);
    };
    let Some(payload) = store.payload(&entry.key, request.generation)? else {
        return Ok(None);
    };
    let Some((mime, bytes)) = payload.iter().find(|(mime, _)| mime.starts_with(b"image/")) else {
        return Ok(None);
    };
    if mime != b"image/png" {
        return Ok(None);
    }
    let bitmap = decode_png(bytes)?;
    // Release the body before the two bounded Toolkit resize operations.
    drop(payload);
    let thumbnail = shrink(&bitmap, Size::new(THUMBNAIL_SIDE, THUMBNAIL_SIDE))?;
    let preview = shrink(&bitmap, request.pane.size())?;
    Ok(Some(PreviewPixels {
        request,
        thumbnail,
        preview,
    }))
}

fn shrink(bitmap: &Bitmap<'static>, area: Size) -> io::Result<Bitmap<'static>> {
    if bitmap.is_null() {
        return Err(invalid("invalid image preview bitmap"));
    }
    if bitmap.width() <= area.width && bitmap.height() <= area.height {
        return Ok(bitmap.clone());
    }
    let fit = scaled_size(bitmap.size(), area, Scaling::Fit);
    if fit.is_empty() {
        return Err(invalid("image preview too narrow for pane"));
    }
    let result = bitmap.scaled(fit.width, fit.height, true);
    if result.is_null() {
        return Err(invalid("clipboard image preview scaling failed"));
    }
    Ok(result)
}

/// Fixed PNG signature, IHDR and bounded chunk traversal prior to decoder.
/// PNG reader verifies CRC/stream; reject animation and post-IEND bytes.
fn inspect_png(bytes: &[u8]) -> io::Result<(u32, u32)> {
    if bytes.len() < 33 || bytes.len() > content::MAX_PAYLOAD_SIZE || !bytes.starts_with(SIGNATURE)
    {
        return Err(invalid("invalid clipboard PNG size or signature"));
    }
    let be = |slice: &[u8]| u32::from_be_bytes(slice.try_into().expect("four checked bytes"));
    if be(&bytes[8..12]) != 13 || &bytes[12..16] != b"IHDR" {
        return Err(invalid("invalid clipboard PNG header"));
    }
    let w = be(&bytes[16..20]);
    let h = be(&bytes[20..24]);
    if w == 0
        || h == 0
        || w > MAX_SIDE
        || h > MAX_SIDE
        || (w as usize)
            .checked_mul(h as usize)
            .is_none_or(|n| n > MAX_PIXELS)
    {
        return Err(invalid("clipboard PNG dimensions exceed preview bounds"));
    }
    let mut at = 8usize;
    let mut count = 0;
    let mut idat = false;
    while at < bytes.len() {
        count += 1;
        if count > MAX_CHUNKS || bytes.len() - at < 12 {
            return Err(invalid("invalid clipboard PNG chunk sequence"));
        }
        let len = be(&bytes[at..at + 4]) as usize;
        let kind = &bytes[at + 4..at + 8];
        let end = at
            .checked_add(12)
            .and_then(|x| x.checked_add(len))
            .filter(|x| *x <= bytes.len())
            .ok_or_else(|| invalid("truncated clipboard PNG chunk"))?;
        match kind {
            b"IHDR" if count != 1 => return Err(invalid("duplicate clipboard PNG header")),
            b"acTL" | b"fcTL" | b"fdAT" => {
                return Err(invalid("animated clipboard PNG unavailable"));
            }
            b"IDAT" => idat = true,
            b"IEND" => {
                if len == 0 && idat && end == bytes.len() {
                    return Ok((w, h));
                }
                return Err(invalid("invalid clipboard PNG ending"));
            }
            _ => {}
        }
        at = end;
    }
    Err(invalid("missing clipboard PNG ending"))
}

fn decode_png(bytes: &[u8]) -> io::Result<Bitmap<'static>> {
    let (w, h) = inspect_png(bytes)?;
    // Dedicated existing locked PNG decoder, no generic sniff or alternate
    // native codec. Never expand compressed text/profile metadata.
    let mut options = png::DecodeOptions::default();
    options.set_skip_ancillary_crc_failures(false);
    options.set_ignore_checksums(false);
    options.set_ignore_text_chunk(true);
    options.set_ignore_iccp_chunk(true);
    let mut decoder = png::Decoder::new_with_options(Cursor::new(bytes), options);
    decoder.set_limits(png::Limits { bytes: MAX_DECODER });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|_| invalid("invalid clipboard PNG data"))?;
    if reader.info().width != w
        || reader.info().height != h
        || reader.info().animation_control.is_some()
    {
        return Err(invalid("invalid clipboard PNG dimensions"));
    }
    let n = reader
        .output_buffer_size()
        .filter(|n| *n > 0 && *n <= MAX_RGBA)
        .ok_or_else(|| invalid("clipboard PNG raster too large"))?;
    let mut pixels = vec![0; n];
    let output = reader
        .next_frame(&mut pixels)
        .map_err(|_| invalid("invalid clipboard PNG pixels"))?;
    reader
        .finish()
        .map_err(|_| invalid("invalid clipboard PNG ending"))?;
    let channels = match output.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(invalid("unexpanded clipboard PNG palette")),
    };
    if output.width != w
        || output.height != h
        || output.bit_depth != png::BitDepth::Eight
        || output.line_size != w as usize * channels
        || output.buffer_size() != w as usize * h as usize * channels
        || output.buffer_size() > pixels.len()
    {
        return Err(invalid("invalid clipboard PNG raster"));
    }
    let mut bitmap = Bitmap::new(w as i32, h as i32, Format::Argb32Premultiplied);
    if bitmap.is_null() {
        return Err(invalid("clipboard image pixel allocation failed"));
    }
    for (i, p) in pixels[..output.buffer_size()]
        .chunks_exact(channels)
        .enumerate()
    {
        let (r, g, b, a) = match channels {
            1 => (p[0], p[0], p[0], 255),
            2 => (p[0], p[0], p[0], p[1]),
            3 => (p[0], p[1], p[2], 255),
            _ => (p[0], p[1], p[2], p[3]),
        };
        let alpha = u32::from(a);
        let premul = |v: u8| (u32::from(v) * alpha + 127) / 255;
        bitmap.set_pixel(
            (i % w as usize) as i32,
            (i / w as usize) as i32,
            (alpha << 24) | (premul(r) << 16) | (premul(g) << 8) | premul(b),
        );
    }
    Ok(bitmap)
}

#[cfg(test)]
#[path = "image_preview_tests.rs"]
mod tests;
