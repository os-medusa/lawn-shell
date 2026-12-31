// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn payload(pairs: &[(&[u8], &[u8])]) -> ClipboardPayload {
    pairs
        .iter()
        .map(|(m, d)| (m.to_vec(), d.to_vec()))
        .collect()
}
fn formats(values: &[&str]) -> Vec<Vec<u8>> {
    values.iter().map(|s| s.as_bytes().to_vec()).collect()
}

#[test]
fn source_format_precedence_password_and_own_marker_exclusions() {
    for (offered, expected) in [
        (vec!["text/plain", "x-kde-passwordManagerHint"], vec![]),
        (
            vec!["application/x-cutefish-clipboard-history", "text/plain"],
            vec![],
        ),
        (
            vec![
                "text/html",
                "UTF8_STRING",
                "text/plain",
                "text/uri-list",
                "image/png",
            ],
            vec!["text/uri-list", "text/plain"],
        ),
        (vec!["image/jpeg", "image/png"], vec!["image/png"]),
        (vec!["image/webp"], vec!["image/webp"]),
    ] {
        assert_eq!(formats_to_keep(&formats(&offered)), formats(&expected));
    }
    assert!(
        describe(&payload(&[
            (b"text/plain", b"secret"),
            (PASSWORD_HINT, b"1")
        ]))
        .is_err()
    );
    assert!(encode_body(&payload(&[(b"text/plain", b"secret"), (ENTRY_TYPE, b"id")])).is_err());
    assert!(validate_capture(&payload(&[(b"text/html", b"not selected")])).is_err());
}

#[test]
fn source_local_uri_metadata_latin1_and_utf16_preview_no_dereference() {
    let entry = describe(&payload(&[(b"text/uri-list", b"# comment\r\nfile:///nonexistent/a%20b\r\nhttp://remote/secret\r\nfile://server/private\r\n")])).unwrap().unwrap();
    assert_eq!(entry.kind, Kind::Files);
    assert_eq!(entry.files, ["/nonexistent/a b"]);
    assert_eq!(entry.text, "/nonexistent/a b");
    let entry = describe(&payload(&[(b"STRING", b"caf\xe9")]))
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, Kind::Text);
    assert_eq!(entry.text, "café");
    assert!(
        describe(&payload(&[(b"text/plain", b"   ")]))
            .unwrap()
            .is_none()
    );
    let entry = describe(&payload(&[(b"image/png", b"PNG")]))
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, Kind::Image);
    assert_eq!(entry.image_type, "image/png");
    let long = "x".repeat(INDEXED_TEXT_LENGTH - 1);
    let text = format!("{long}🍏x");
    assert_eq!(
        describe(&payload(&[(b"text/plain", text.as_bytes())]))
            .unwrap()
            .unwrap()
            .text,
        long
    );
}

#[test]
fn exact_legacy_body_bytes_and_native_endian_digest() {
    let legacy = payload(&[(b"text/plain", b"hello"), (b"image/png", b"\0\x01\xff")]);
    let encoded = b"text/plain\n5\nhelloimage/png\n3\n\0\x01\xff";
    assert_eq!(encode_body(&legacy).unwrap(), encoded);
    assert_eq!(decode_body(encoded).unwrap(), legacy);
    let first = payload(&[(b"text/plain", b"one")]);
    let mut hash_input = b"text/plain\0".to_vec();
    hash_input.extend(3u64.to_ne_bytes());
    hash_input.extend(b"one");
    let expected = CryptographicHash::hash_hex(&hash_input, Algorithm::Sha256);
    assert_eq!(key_for(&first), expected);
    assert_eq!(expected.len(), 64);
    assert_ne!(
        key_for(&first),
        key_for(&payload(&[(b"text/plain", b"two")]))
    );
    for malformed in [
        b"text/plain\n9\nshort".as_slice(),
        b"text/plain\n+1\na",
        b"text/plain\n\nx",
        b"x-kde-passwordManagerHint\n1\n1",
        b"text/plain\n0\n",
    ] {
        // Empty data is a valid record, but an uninterpretable capture is rejected separately.
        if malformed == b"text/plain\n0\n" {
            assert!(decode_body(malformed).is_ok());
        } else {
            assert!(decode_body(malformed).is_err());
        }
    }
}

#[test]
fn source_index_fields_short_keys_and_malformed_rejected() {
    let raw = br#"[{"key":"abc","kind":2,"copied":1760000000123,"text":"/a\n/b","files":["/a","/b"],"imageType":""}]"#;
    let items = decode_index(raw, DEFAULT_LIMIT).unwrap();
    assert_eq!(items[0].key, "abc");
    assert_eq!(items[0].kind, Kind::Files);
    assert_eq!(items[0].copied, Some(1760000000123));
    assert_eq!(items[0].files, ["/a", "/b"]);
    let encoded = encode_index(&items).unwrap();
    assert_eq!(decode_index(&encoded, DEFAULT_LIMIT).unwrap(), items);
    for bad in [
        b"{}".as_slice(),
        b"[42]",
        b"[{\"key\":\"../x\",\"kind\":0}]",
        b"[{\"key\":\"index.json\",\"kind\":0}]",
        b"[{\"key\":\"abc\",\"kind\":9}]",
        b"[{\"key\":\"abc\",\"kind\":0},{\"key\":\"abc\",\"kind\":0}]",
    ] {
        assert!(decode_index(bad, DEFAULT_LIMIT).is_err());
    }
}

#[test]
fn bounds_fail_closed_before_hash_or_decode_large_payload() {
    let data = vec![0; MAX_PAYLOAD_SIZE + 1];
    let p = vec![(b"text/plain".to_vec(), data)];
    assert!(describe(&p).is_err());
    assert!(encode_body(&p).is_err());
    let too_many = vec![(b"text/plain".to_vec(), vec![b'a']); MAX_FORMAT_RECORDS + 1];
    assert!(encode_body(&too_many).is_err());
    let mut oversize = b"text/plain\n9999999999999999999999999999999\n".to_vec();
    oversize.extend(b"short");
    assert!(decode_body(&oversize).is_err());
    assert!(encode_body(&payload(&[(b"text/plain\nmalicious", b"a")])).is_err());
}

#[test]
fn ambiguous_services_only_offer_is_suppressed_before_selecting_ordinary_data() {
    // The source advertises both own markers together. A services-only offer
    // is ambiguous, not evidence of an authentic owner or permission.
    assert!(formats_to_keep(&[SERVICES_TYPE.to_vec(), b"text/plain".to_vec()]).is_empty());
    assert!(formats_to_keep(&[b"image/png".to_vec(), SERVICES_TYPE.to_vec()]).is_empty());
    assert!(
        formats_to_keep(&[
            ENTRY_TYPE.to_vec(),
            SERVICES_TYPE.to_vec(),
            b"text/uri-list".to_vec()
        ])
        .is_empty()
    );
    assert!(formats_to_keep(&[PASSWORD_HINT.to_vec(), b"text/plain".to_vec()]).is_empty());
    assert!(
        validate_capture(&payload(&[
            (b"text/plain", b"fixture"),
            (SERVICES_TYPE, b"unverified")
        ]))
        .is_err()
    );
    // Only exact markers are refused. Ordinary selected MIME precedence
    // stays unchanged; a lookalike is not accepted as identity either.
    assert_eq!(
        formats_to_keep(&formats(&[
            "application/x-cutefish-clipboard-extra",
            "text/plain",
            "text/uri-list"
        ])),
        formats(&["text/uri-list", "text/plain"])
    );
    assert_eq!(
        formats_to_keep(&formats(&["image/jpeg", "image/png"])),
        formats(&["image/png"])
    );
    assert!(validate_capture(&payload(&[(b"text/plain", b"fixture")])).is_ok());
}
