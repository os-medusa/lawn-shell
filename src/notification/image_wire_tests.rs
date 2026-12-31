// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use zbus::zvariant::{self, OwnedValue, Value, serialized::Context};

fn owned(value: impl Into<Value<'static>>) -> OwnedValue {
    OwnedValue::try_from(value.into()).unwrap()
}
fn rgb(r: u8, g: u8, b: u8) -> ImageData {
    (1, 1, 3, false, 8, 3, vec![r, g, b])
}
fn hints(key: &str, value: impl Into<Value<'static>>) -> Hints {
    Hints::from([(key.into(), owned(value))])
}
fn roundtrip(hints: &Hints) -> Hints {
    let data = zvariant::to_bytes(Context::new_dbus(zvariant::LE, 0), hints).unwrap();
    let (decoded, _) = data.deserialize::<Hints>().unwrap();
    decoded
}
fn pixel(hints: &mut Hints) -> u32 {
    take_inline_image(hints).unwrap().to_bitmap().pixel(0, 0)
}

#[test]
fn actual_variant_wire_rgb_and_rgba_with_row_padding() {
    // Exact D-Bus tuple, including row padding between rows and no mandatory
    // padding after last row, matching the pinned ImageHint contract.
    let mut decoded = roundtrip(&hints(
        "image-data",
        (
            1i32,
            2i32,
            4i32,
            false,
            8i32,
            3i32,
            vec![10u8, 20, 30, 77, 40, 50, 60],
        ),
    ));
    let image = take_inline_image(&mut decoded).unwrap().to_bitmap();
    assert_eq!((image.width(), image.height()), (1, 2));
    assert_eq!(image.pixel(0, 0), 0xff0a141e);
    assert_eq!(image.pixel(0, 1), 0xff28323c);
    assert!(decoded.is_empty());
    let mut decoded = roundtrip(&hints(
        "image-data",
        (
            1i32,
            1i32,
            4i32,
            true,
            8i32,
            4i32,
            vec![200u8, 100, 50, 128],
        ),
    ));
    assert_eq!(pixel(&mut decoded), 0x80643219);
}

#[test]
fn source_alias_order_discards_lower_priority_values() {
    let mut decoded = roundtrip(&Hints::from([
        ("image-data".into(), owned(rgb(1, 2, 3))),
        ("image_data".into(), owned(rgb(4, 5, 6))),
        ("icon_data".into(), owned(rgb(7, 8, 9))),
        ("other".into(), OwnedValue::from(42i32)),
    ]));
    assert_eq!(pixel(&mut decoded), 0xff010203);
    assert_eq!(decoded.len(), 1);
    assert_eq!(i32::try_from(&decoded["other"]).unwrap(), 42);
    let mut deprecated = Hints::from([
        ("image_data".into(), owned(rgb(4, 5, 6))),
        ("icon_data".into(), owned(rgb(7, 8, 9))),
    ]);
    assert_eq!(pixel(&mut deprecated), 0xff040506);
    assert!(deprecated.is_empty());
    let mut icon = hints("icon_data", rgb(7, 8, 9));
    assert_eq!(pixel(&mut icon), 0xff070809);
    assert!(icon.is_empty());
}

#[test]
fn invalid_first_present_alias_never_falls_through() {
    let mut mixed = Hints::from([
        ("image-data".into(), OwnedValue::from(123i32)),
        ("image_data".into(), owned(rgb(4, 5, 6))),
        ("icon_data".into(), owned(rgb(7, 8, 9))),
    ]);
    assert!(take_inline_image(&mut mixed).is_none());
    assert!(mixed.is_empty());
    let mut deprecated = Hints::from([
        ("image_data".into(), OwnedValue::from(false)),
        ("icon_data".into(), owned(rgb(7, 8, 9))),
    ]);
    assert!(take_inline_image(&mut deprecated).is_none());
    assert!(deprecated.is_empty());
}

#[test]
fn exact_tuple_type_not_string_array_or_nested_variants() {
    for wrong in [
        OwnedValue::from(1i32),
        owned((1u32, 1i32, 3i32, false, 8i32, 3i32, vec![1u8, 2, 3])),
        owned((1i32, 1i32, 3i32, 0u8, 8i32, 3i32, vec![1u8, 2, 3])),
        owned((1i32, 1i32, 3i32, false, 8i32, 3i32, vec![1u16, 2, 3])),
        owned((1i32, 1i32, 3i32, false, 8i32, 3i32, vec![1u8, 2, 3], 99i32)),
        owned((1i32, 1i32, 3i32, false, 8i32, 3i32)),
        owned(Value::Value(Box::new(Value::from(rgb(1, 2, 3))))),
    ] {
        let mut input = Hints::from([("image-data".into(), wrong)]);
        assert!(take_inline_image(&mut input).is_none());
        assert!(input.is_empty());
    }
}

#[test]
fn storage_geometry_validation_preserved() {
    let invalid: [ImageData; 10] = [
        (0, 1, 3, false, 8, 3, vec![1, 2, 3]),
        (-1, 1, 3, false, 8, 3, vec![1, 2, 3]),
        (1, 0, 3, false, 8, 3, vec![1, 2, 3]),
        (4097, 1, 12291, false, 8, 3, vec![1, 2, 3]),
        (1, 1, 2, false, 8, 3, vec![1, 2, 3]),
        (1, 1, -1, false, 8, 3, vec![1, 2, 3]),
        (1, 1, 3, true, 8, 3, vec![1, 2, 3]),
        (1, 1, 4, false, 8, 4, vec![1, 2, 3, 4]),
        (1, 1, 3, false, 16, 3, vec![1, 2, 3]),
        (1, 2, i32::MAX, false, 8, 3, vec![1, 2, 3]),
    ];
    for tuple in invalid {
        let mut input = hints("image-data", tuple);
        assert!(take_inline_image(&mut input).is_none());
    }
    let mut short = hints(
        "image-data",
        (
            1i32,
            2i32,
            4i32,
            false,
            8i32,
            3i32,
            vec![1u8, 2, 3, 0, 4, 5],
        ),
    );
    assert!(take_inline_image(&mut short).is_none());
}

#[test]
fn one_mib_bound_accepts_exact_rejects_one_more_and_discards_alias() {
    // Source allows extra trailing bytes; retaining at most the wire cap
    // keeps even this unusual valid 1x1 request bounded.
    let mut exact = hints(
        "image-data",
        (
            1i32,
            1i32,
            3i32,
            false,
            8i32,
            3i32,
            vec![0u8; MAX_INLINE_IMAGE_BYTES],
        ),
    );
    assert!(take_inline_image(&mut exact).is_some());
    let mut too_big = Hints::from([
        (
            "image-data".into(),
            owned((
                1i32,
                1i32,
                3i32,
                false,
                8i32,
                3i32,
                vec![0u8; MAX_INLINE_IMAGE_BYTES + 1],
            )),
        ),
        ("icon_data".into(), owned(rgb(1, 2, 3))),
    ]);
    assert!(take_inline_image(&mut too_big).is_none());
    assert!(too_big.is_empty());
}

#[test]
fn absent_inline_data_never_interprets_path_or_unrelated_hints() {
    let mut input = Hints::from([
        (
            "image-path".into(),
            OwnedValue::from(zvariant::Str::from("file:///fixture/not-read")),
        ),
        (
            "image_path".into(),
            OwnedValue::from(zvariant::Str::from("/fixture/not-read")),
        ),
        (
            "appIcon".into(),
            OwnedValue::from(zvariant::Str::from("../fixture/not-read")),
        ),
    ]);
    assert!(take_inline_image(&mut input).is_none());
    assert_eq!(input.len(), 3);
}
