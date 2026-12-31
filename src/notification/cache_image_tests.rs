// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::storage::{ImageHint, Storage, StoragePaths};
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

fn fixture() -> (TemporaryDirectory, PathBuf) {
    let tmp = TemporaryDirectory::new().unwrap();
    let dir = tmp.path().join("notification-images");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    (tmp, dir)
}

fn uuid_path(dir: &Path) -> PathBuf {
    dir.join(format!("{}.png", Uuid::generate()))
}

fn png_bytes(width: u32, height: u32, polyglot_text: bool, animated: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        if polyglot_text {
            // Toolkit's generic image decoder probes XBM text before PNG.
            // The dedicated PNG decoder must never interpret these dimensions.
            encoder
                .add_text_chunk(
                    "Comment".into(),
                    "\n#define injected_width 8000\n#define injected_height 8000\nmetadata-only\n"
                        .into(),
                )
                .unwrap();
            encoder
                .add_ztxt_chunk("Description".into(), "compressed metadata".repeat(1024))
                .unwrap();
        }
        if animated {
            encoder.set_animated(1, 0).unwrap();
        }
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[20u8, 40, 60].repeat((width * height) as usize))
            .unwrap();
        writer.finish().unwrap();
    }
    bytes
}

fn write_png(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn actual_storage_writer_and_loader_roundtrip_verified_thumbnail() {
    let (tmp, dir) = fixture();
    let paths = StoragePaths {
        settings: tmp.path().join("shell.conf"),
        history: tmp.path().join("notification-history.json"),
        images: dir.clone(),
    };
    let (mut storage, _) = Storage::open(paths).unwrap();
    let bytes = [128u8, 64, 32, 128].repeat(300 * 200);
    let hint = ImageHint::from_data((300, 200, 1200, true, 8, 4, bytes)).unwrap();
    let path = storage.save_image(&hint).unwrap();
    let source = fs::read(&path).unwrap();
    let verified = load_cache_image(&dir, &path).unwrap().unwrap();
    assert_eq!(
        (verified.bitmap().width(), verified.bitmap().height()),
        (132, 132)
    );
    assert_eq!(verified.bitmap().pixel(0, 0), 0x80402010);
    let normalized = Bitmap::decode(verified.normalized_png());
    assert_eq!(normalized.pixel(0, 0), 0x80402010);
    assert_eq!(fs::read(path).unwrap(), source);
}

#[test]
fn png_only_decoder_ignores_polyglot_and_compressed_metadata_then_normalizes() {
    let (_tmp, dir) = fixture();
    let path = uuid_path(&dir);
    let encoded = png_bytes(2, 2, true, false);
    write_png(&path, &encoded);
    let verified = load_cache_image(&dir, &path).unwrap().unwrap();
    assert_eq!(
        (verified.bitmap().width(), verified.bitmap().height()),
        (2, 2)
    );
    assert_eq!(verified.bitmap().pixel(1, 1), 0xff14283c);
    assert!(
        !verified
            .normalized_png()
            .windows(13)
            .any(|w| w == b"metadata-only")
    );
    assert!(
        !verified
            .normalized_png()
            .windows(4)
            .any(|w| w == b"zTXt" || w == b"tEXt")
    );
    assert_eq!(
        Bitmap::decode(verified.normalized_png()).pixel(1, 1),
        0xff14283c
    );
    assert_eq!(fs::read(path).unwrap(), encoded);
}

#[test]
fn candidate_must_be_exact_direct_uuid_png_in_configured_directory() {
    let (tmp, dir) = fixture();
    let source = png_bytes(1, 1, false, false);
    let external = uuid_path(tmp.path());
    write_png(&external, &source);
    let unrecognized = dir.join("not-a-uuid.png");
    write_png(&unrecognized, &source);
    let exact = uuid_path(&dir);
    write_png(&exact, &source);
    assert!(load_cache_image(&dir, &exact).unwrap().is_some());
    for rejected in [
        external,
        unrecognized,
        PathBuf::from(exact.file_name().unwrap()),
        dir.join("..")
            .join("notification-images")
            .join(exact.file_name().unwrap()),
        dir.join(".").join(exact.file_name().unwrap()),
        dir.join("nested").join(exact.file_name().unwrap()),
    ] {
        assert!(load_cache_image(&dir, &rejected).unwrap().is_none());
    }
    assert!(load_cache_image(&dir, &uuid_path(&dir)).unwrap().is_none());
    let absent = tmp.path().join("absent");
    assert!(
        load_cache_image(&absent, &uuid_path(&absent))
            .unwrap()
            .is_none()
    );
    assert!(!absent.exists());
}

#[test]
fn symlink_hardlink_fifo_and_insecure_modes_rejected() {
    let (tmp, dir) = fixture();
    let source = png_bytes(1, 1, false, false);
    let external = uuid_path(tmp.path());
    write_png(&external, &source);
    let link = uuid_path(&dir);
    symlink(&external, &link).unwrap();
    assert!(load_cache_image(&dir, &link).is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&external, &link).unwrap();
    assert!(load_cache_image(&dir, &link).is_err());
    assert_eq!(fs::read(&external).unwrap(), source);
    let fifo = uuid_path(&dir);
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    assert!(load_cache_image(&dir, &fifo).is_err()); // static FIFO never opened or blocked
    let linked_dir = tmp.path().join("linked");
    symlink(&dir, &linked_dir).unwrap();
    assert!(load_cache_image(&linked_dir, &linked_dir.join(link.file_name().unwrap())).is_err());
    let writable = uuid_path(&dir);
    write_png(&writable, &source);
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(load_cache_image(&dir, &writable).is_err());
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(load_cache_image(&dir, &writable).is_err());
}

#[test]
fn invalid_signature_dimensions_animation_trailing_crc_and_truncation_rejected() {
    let (_tmp, dir) = fixture();
    let file = uuid_path(&dir);
    let valid = png_bytes(1, 1, false, false);
    let mut huge_header = valid.clone();
    huge_header[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    huge_header[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut trailing = valid.clone();
    trailing.extend_from_slice(b"untrusted bytes");
    let mut bad_crc = valid.clone();
    let end = bad_crc.len() - 1;
    bad_crc[end] ^= 1;
    for bad in [
        b"not a PNG".to_vec(),
        huge_header,
        png_bytes(133, 133, false, false),
        png_bytes(2, 1, false, false),
        png_bytes(1, 1, false, true),
        trailing,
        bad_crc,
        valid[..valid.len() - 2].to_vec(),
    ] {
        write_png(&file, &bad);
        assert!(load_cache_image(&dir, &file).is_err());
        assert_eq!(fs::read(&file).unwrap(), bad);
    }
}

#[test]
fn sparse_oversize_file_rejected_before_decode() {
    let (_tmp, dir) = fixture();
    let path = uuid_path(&dir);
    let file = fs::File::create(&path).unwrap();
    file.set_len(MAX_INPUT_BYTES + 1).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let err = load_cache_image(&dir, &path)
        .err()
        .expect("oversize cache must be rejected");
    assert_eq!(err.to_string(), "notification cache image too large");
    assert_eq!(fs::metadata(&path).unwrap().len(), MAX_INPUT_BYTES + 1);
}

#[test]
fn ignored_ancillary_metadata_still_requires_valid_chunk_crc() {
    let (_tmp, dir) = fixture();
    let file = uuid_path(&dir);
    let mut encoded = png_bytes(1, 1, true, false);
    let kind = encoded.windows(4).position(|w| w == b"tEXt").unwrap();
    let length = u32::from_be_bytes(encoded[kind - 4..kind].try_into().unwrap()) as usize;
    encoded[kind + 4 + length + 3] ^= 1;
    write_png(&file, &encoded);
    assert!(load_cache_image(&dir, &file).is_err());
}
