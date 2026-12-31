// SPDX-License-Identifier: GPL-3.0-only
use super::super::content::{ClipboardPayload, DEFAULT_LIMIT, key_for};
use super::*;
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{fs, os::unix::fs::PermissionsExt};

fn png_bytes(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&rgba.repeat((w * h) as usize))
            .unwrap();
    }
    out
}
fn request(key: &str, generation: u64, w: u32, h: u32) -> PreviewRequest {
    PreviewRequest::new(12, 7, 6, generation, key, PreviewBox::new(w, h).unwrap()).unwrap()
}
fn fixture() -> (TemporaryDirectory, ClipboardStore) {
    let tmp = TemporaryDirectory::new().unwrap();
    let store = ClipboardStore::open(tmp.path().join("history"), DEFAULT_LIMIT).unwrap();
    (tmp, store)
}
fn image_payload(mime: &[u8], bytes: Vec<u8>) -> ClipboardPayload {
    vec![(mime.to_vec(), bytes)]
}
#[test]
fn exact_stored_png_scales_source_aspect_without_enlarging_and_premultiplies() {
    let (_tmp, mut store) = fixture();
    let payload = image_payload(b"image/png", png_bytes(96, 48, [200, 100, 50, 128]));
    store.add(&payload, Some(1)).unwrap();
    let pin = request(&key_for(&payload), store.generation(), 32, 32);
    let result = load_preview(&store, pin.clone()).unwrap().unwrap();
    assert_eq!(result.request(), &pin);
    assert_eq!(
        (result.thumbnail().width(), result.thumbnail().height()),
        (48, 24)
    );
    assert_eq!(
        (result.preview().width(), result.preview().height()),
        (32, 16)
    );
    assert_eq!(result.preview().pixel(0, 0), 0x80643219);
    let tiny = image_payload(b"image/png", png_bytes(2, 3, [10, 20, 30, 255]));
    store.add(&tiny, Some(2)).unwrap();
    let result = load_preview(
        &store,
        request(&key_for(&tiny), store.generation(), 900, 700),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (result.thumbnail().width(), result.thumbnail().height()),
        (2, 3)
    );
    assert_eq!(
        (result.preview().width(), result.preview().height()),
        (2, 3)
    );
    assert_eq!(result.preview().pixel(1, 2), 0xff0a141e);
}
#[test]
fn malformed_oversized_and_animated_png_rejected_without_arbitrary_decoder() {
    let clean = png_bytes(3, 2, [1, 2, 3, 255]);
    let mut trailing = clean.clone();
    trailing.extend(b"other data");
    assert!(decode_png(&trailing).is_err());
    let mut oversized = clean.clone();
    oversized[16..20].copy_from_slice(&4097u32.to_be_bytes());
    assert!(decode_png(&oversized).is_err());
    let mut pixel_bound = clean.clone();
    pixel_bound[16..20].copy_from_slice(&4096u32.to_be_bytes());
    pixel_bound[20..24].copy_from_slice(&4096u32.to_be_bytes());
    assert!(decode_png(&pixel_bound).is_err());
    let mut animated = clean.clone();
    animated.splice(33..33, [0, 0, 0, 0, b'a', b'c', b'T', b'L', 0, 0, 0, 0]);
    assert!(decode_png(&animated).is_err());
    let mut crc = clean.clone();
    crc[29] ^= 1;
    assert!(decode_png(&crc).is_err());
    assert!(decode_png(&clean[..clean.len() - 1]).is_err());
    assert!(PreviewBox::new(0, 100).is_none());
    assert!(PreviewBox::new(2049, 100).is_none());
}
#[test]
fn stale_generation_wrong_kind_unsupported_mime_and_replaced_body_fail_closed() {
    let (tmp, mut store) = fixture();
    let png = image_payload(b"image/png", png_bytes(2, 2, [1, 2, 3, 255]));
    store.add(&png, Some(1)).unwrap();
    let key = key_for(&png);
    let stale = request(&key, store.generation(), 48, 48);
    let text = vec![(
        b"text/plain".to_vec(),
        b"file:///fixture/never-read.png".to_vec(),
    )];
    store.add(&text, Some(2)).unwrap();
    fs::write(tmp.path().join("history").join(&key), b"replaced body").unwrap();
    assert!(load_preview(&store, stale).unwrap().is_none());
    assert!(load_preview(&store, request(&key, store.generation(), 48, 48)).is_err());
    assert!(
        load_preview(&store, request(&key_for(&text), store.generation(), 48, 48))
            .unwrap()
            .is_none()
    );
    let unknown = image_payload(b"image/jpeg", png_bytes(2, 2, [1, 2, 3, 255]));
    store.add(&unknown, Some(3)).unwrap();
    assert!(
        load_preview(
            &store,
            request(&key_for(&unknown), store.generation(), 48, 48)
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(
        fs::read(tmp.path().join("history").join(&key)).unwrap(),
        b"replaced body"
    );
    assert!(PreviewRequest::new(0, 7, 6, 8, "abc", PreviewBox::new(48, 48).unwrap()).is_none());
    assert!(PreviewRequest::new(12, 0, 6, 8, "abc", PreviewBox::new(48, 48).unwrap()).is_none());
    assert!(
        PreviewRequest::new(12, 7, 6, u64::MAX, "abc", PreviewBox::new(48, 48).unwrap()).is_none()
    );
    assert!(PreviewRequest::new(12, 7, 6, 8, "../bad", PreviewBox::new(48, 48).unwrap()).is_none());
}
#[test]
fn legacy_short_key_reads_only_exact_indexed_body_and_mime() {
    let tmp = TemporaryDirectory::new().unwrap();
    let directory = tmp.path().join("history");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let index = br#"[{"key":"legacyImg","kind":1,"text":"","files":[],"imageType":"image/png"}]"#;
    fs::write(directory.join("index.json"), index).unwrap();
    let payload = image_payload(b"image/png", png_bytes(3, 2, [20, 40, 60, 255]));
    fs::write(
        directory.join("legacyImg"),
        super::super::content::encode_body(&payload).unwrap(),
    )
    .unwrap();
    let store = ClipboardStore::open(directory.clone(), DEFAULT_LIMIT).unwrap();
    let result = load_preview(&store, request("legacyImg", store.generation(), 2, 2))
        .unwrap()
        .unwrap();
    assert_eq!(
        (result.preview().width(), result.preview().height()),
        (2, 1)
    );
    assert_eq!(fs::read(directory.join("index.json")).unwrap(), index);
}
