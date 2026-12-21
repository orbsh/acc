//! Random top-level field access over schema-driven rows.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Field, Spec, Value, decode_field, decode_value_with_spec, encode_value_with_spec, field_span,
    remove_field, replace_field, write_field_in_place,
};

fn field(name: &str, ty: Spec, optional: bool) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional,
    }
}

fn schema() -> Spec {
    Spec::Struct(vec![
        field("id", Spec::Bytes(Some(4)), false),
        field("label", Spec::Str, false),
        field("note", Spec::Str, true),
        field("body", Spec::Dynamic, true),
    ])
}

fn map(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn row() -> Value {
    map(vec![
        ("id", Value::Bytes(vec![1, 2, 3, 4])),
        ("label", Value::Str("hi".into())),
        (
            "body",
            map(vec![("k", Value::Uint(7)), ("n", Value::Str("v".into()))]),
        ),
    ])
}

#[test]
fn field_spans_expose_the_row_layout() {
    let spec = schema();
    let bytes = encode_value_with_spec(&spec, &row(), None).expect("encode");
    // bits (body present = bit 1) | id 4 raw bytes | label varint 2 + "hi" | body
    assert_eq!(bytes[0], 0x02);
    assert_eq!(
        field_span(&spec, &bytes, "id").expect("span"),
        Some(acc::FieldSpan { offset: 1, len: 4 })
    );
    assert_eq!(
        field_span(&spec, &bytes, "label").expect("span"),
        Some(acc::FieldSpan { offset: 5, len: 3 })
    );
    assert_eq!(field_span(&spec, &bytes, "note").expect("span"), None);
    let body = field_span(&spec, &bytes, "body")
        .expect("span")
        .expect("body");
    assert_eq!(body.end(), bytes.len());
    assert!(field_span(&spec, &bytes, "missing").is_err());

    // Required-only struct has no bitmap and starts at byte 0.
    let plain = Spec::Struct(vec![field("id", Spec::Bytes(Some(2)), false)]);
    let bytes = encode_value_with_spec(&plain, &map(vec![("id", Value::Bytes(vec![9, 8]))]), None)
        .expect("encode");
    assert_eq!(
        field_span(&plain, &bytes, "id").expect("span"),
        Some(acc::FieldSpan { offset: 0, len: 2 })
    );
}

#[test]
fn decode_one_field_without_decoding_siblings() {
    let spec = schema();
    let bytes = encode_value_with_spec(&spec, &row(), None).expect("encode");
    assert_eq!(
        decode_field(&spec, &bytes, "id", None).expect("decode"),
        Some(Value::Bytes(vec![1, 2, 3, 4]))
    );
    assert_eq!(
        decode_field(&spec, &bytes, "label", None).expect("decode"),
        Some(Value::Str("hi".into()))
    );
    assert_eq!(
        decode_field(&spec, &bytes, "note", None).expect("decode"),
        None
    );
    assert_eq!(
        decode_field(&spec, &bytes, "body", None).expect("decode"),
        Some(map(vec![
            ("k", Value::Uint(7)),
            ("n", Value::Str("v".into()))
        ]))
    );
}

#[test]
fn replace_field_splices_only_that_field() {
    let spec = schema();
    let bytes = encode_value_with_spec(&spec, &row(), None).expect("encode");

    let patched = replace_field(
        &spec,
        &bytes,
        "label",
        &Value::Str("longer label".into()),
        None,
    )
    .expect("replace");
    let decoded = decode_value_with_spec(&spec, &patched, None).expect("decode");
    assert_eq!(
        decoded.get("label"),
        Some(&Value::Str("longer label".into()))
    );
    assert_eq!(decoded.get("id"), Some(&Value::Bytes(vec![1, 2, 3, 4])));
    assert_eq!(decoded.get("body").map(|v| v.is_object()), Some(true));

    // Adding an absent optional field sets its presence bit and inserts it in field order.
    let added =
        replace_field(&spec, &bytes, "note", &Value::Str("x".into()), None).expect("add optional");
    assert_eq!(added[0], 0x03);
    let decoded = decode_value_with_spec(&spec, &added, None).expect("decode");
    assert_eq!(decoded.get("note"), Some(&Value::Str("x".into())));
    assert_eq!(decoded.get("label"), Some(&Value::Str("hi".into())));

    // Replacing a fixed bytes field keeps its span width.
    let id2 = replace_field(&spec, &bytes, "id", &Value::Bytes(vec![9, 9, 9, 9]), None)
        .expect("replace id");
    assert_eq!(id2.len(), bytes.len());
    assert_eq!(id2[1..5], [9, 9, 9, 9]);
}

#[test]
fn remove_optional_field_restores_the_previous_bytes() {
    let spec = schema();
    let bytes = encode_value_with_spec(&spec, &row(), None).expect("encode");
    let added =
        replace_field(&spec, &bytes, "note", &Value::Str("x".into()), None).expect("add optional");
    let removed = remove_field(&spec, &added, "note")
        .expect("remove")
        .expect("was present");
    assert_eq!(removed, bytes);
    let without_body = remove_field(&spec, &added, "body")
        .expect("remove body")
        .expect("body was present");
    let decoded = decode_value_with_spec(&spec, &without_body, None).expect("decode");
    assert!(decoded.get("body").is_none());
    assert_eq!(decoded.get("note"), Some(&Value::Str("x".into())));
    assert!(remove_field(&spec, &added, "id").is_err());
    // Removing an already-absent optional is a no-op.
    assert_eq!(remove_field(&spec, &bytes, "note").expect("absent"), None);
}

#[test]
fn write_field_in_place_only_when_the_width_matches() {
    let spec = schema();
    let mut bytes = encode_value_with_spec(&spec, &row(), None).expect("encode");
    let before = bytes.clone();
    assert!(
        write_field_in_place(
            &spec,
            &mut bytes,
            "id",
            &Value::Bytes(vec![5, 6, 7, 8]),
            None
        )
        .expect("patch")
    );
    assert_eq!(&bytes[1..5], &[5, 6, 7, 8]);
    assert_eq!(&bytes[..1], &before[..1]);
    assert_eq!(&bytes[5..], &before[5..]);

    let mut fixed = bytes.clone();
    // A fixed-width cell refuses a short value at encode time.
    assert!(
        write_field_in_place(&spec, &mut fixed, "id", &Value::Bytes(vec![1, 2, 3]), None)
            .is_err()
    );
    assert_eq!(fixed, bytes);
    // Variable-length label cannot be patched in place when its width changes.
    assert!(
        !write_field_in_place(
            &spec,
            &mut fixed,
            "label",
            &Value::Str("a much longer label".into()),
            None
        )
        .expect("width mismatch")
    );
    assert_eq!(fixed, bytes);
    assert!(
        !write_field_in_place(&spec, &mut fixed, "note", &Value::Str("x".into()), None)
            .expect("absent")
    );
}
