//! Random top-level field access over schema-driven rows (v10 regions).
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
    Spec::Struct {
        fields: vec![
            field("id", Spec::FixedBytes(4), false),
            field("label", Spec::Str, false),
            field("note", Spec::Str, true),
            field("body", Spec::Variant, true),
        ],
        open: false,
        children: None,
    }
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
    // id fixed at 0..4 | flags at 4 (bit0 optional present, bit1 variable present) = 0x03 |
    // bitmap at 5 (body = bit 1) = 0x02 | label cell at 6, len 2 + "hi" | body variant.
    assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
    assert_eq!(bytes[4], 0x03);
    assert_eq!(bytes[5], 0x02);
    assert_eq!(
        field_span(&spec, &bytes, "id").expect("span"),
        Some(acc::FieldSpan { offset: 0, len: 4 })
    );
    assert_eq!(
        field_span(&spec, &bytes, "label").expect("span"),
        Some(acc::FieldSpan { offset: 6, len: 3 })
    );
    assert_eq!(field_span(&spec, &bytes, "note").expect("span"), None);
    let body = field_span(&spec, &bytes, "body")
        .expect("span")
        .expect("body");
    assert_eq!(body.end(), bytes.len());
    assert!(field_span(&spec, &bytes, "missing").is_err());

    // Required-only fixed struct: no flags byte and starts at byte 0.
    let plain = Spec::Struct {
        fields: vec![field("id", Spec::FixedBytes(2), false)],
        open: false,
        children: None,
    };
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

    let added =
        replace_field(&spec, &bytes, "note", &Value::Str("x".into()), None).expect("add optional");
    let decoded = decode_value_with_spec(&spec, &added, None).expect("decode");
    assert_eq!(decoded.get("note"), Some(&Value::Str("x".into())));
    assert_eq!(decoded.get("label"), Some(&Value::Str("hi".into())));

    let id2 = replace_field(&spec, &bytes, "id", &Value::Bytes(vec![9, 9, 9, 9]), None)
        .expect("replace id");
    assert_eq!(id2.len(), bytes.len());
    assert_eq!(id2[..4], [9, 9, 9, 9]);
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
    assert_eq!(&bytes[..4], &[5, 6, 7, 8]);
    assert_eq!(&bytes[4..], &before[4..]);

    let mut fixed = bytes.clone();
    assert!(
        write_field_in_place(&spec, &mut fixed, "id", &Value::Bytes(vec![1, 2, 3]), None).is_err()
    );
    assert_eq!(fixed, bytes);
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
