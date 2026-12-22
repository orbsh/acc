//! `AccTyped`: Rust structs write the v10 typed document layout directly, with optimistic
//! `payload_len` backfill and no JSON / `acc::Value` tree in between.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    TypedDocument, decode_typed_bytes, decode_with_spec, encode_typed_bytes, encode_with_spec,
};
use serde_json::{Map, Value as JsonValue, json};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
struct Inner {
    code: u32,
    label: String,
}

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
struct Row {
    id: u64,
    name: String,
    active: bool,
    score: f64,
    note: Option<String>,
    tags: Vec<String>,
    meta: BTreeMap<String, u32>,
    inner: Inner,
}

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
struct OptionalFixed {
    a: u32,
    b: Option<u16>,
}

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
struct Big {
    data: Vec<u32>,
    text: String,
}

fn inner_json(code: u32, label: &str) -> JsonValue {
    JsonValue::Object(Map::from_iter([
        ("code".to_string(), json!(code)),
        ("label".to_string(), JsonValue::String(label.to_string())),
    ]))
}

fn row_json(note: Option<&str>) -> JsonValue {
    let mut meta = Map::new();
    for (k, v) in [("alpha", 1u32), ("beta", 2u32)] {
        meta.insert(k.to_string(), json!(v));
    }
    let mut row = Map::new();
    row.insert("id".to_string(), json!(1000u64));
    row.insert("name".to_string(), json!("user-0000"));
    row.insert("active".to_string(), json!(true));
    row.insert("score".to_string(), json!(12.5));
    if let Some(note) = note {
        row.insert("note".to_string(), json!(note));
    }
    row.insert("tags".to_string(), json!(["alpha", "common"]));
    row.insert("meta".to_string(), JsonValue::Object(meta));
    row.insert("inner".to_string(), inner_json(7, "nested"));
    JsonValue::Object(row)
}

#[test]
fn typed_derive_wire_matches_schema_document() {
    let mut meta = BTreeMap::new();
    meta.insert("alpha".to_string(), 1u32);
    meta.insert("beta".to_string(), 2u32);
    let row = Row {
        id: 1000,
        name: "user-0000".to_string(),
        active: true,
        score: 12.5,
        note: Some("t0".to_string()),
        tags: vec!["alpha".to_string(), "common".to_string()],
        meta,
        inner: Inner {
            code: 7,
            label: "nested".to_string(),
        },
    };
    let spec = Row::typed_spec();
    let direct = encode_typed_bytes(&row).unwrap();
    let via_schema = encode_with_spec(&spec, &row_json(Some("t0")), None).unwrap();
    assert_eq!(direct, via_schema);
    assert_eq!(decode_typed_bytes::<Row>(&via_schema).unwrap(), row);
    assert_eq!(
        decode_with_spec(&spec, &direct, None).unwrap(),
        row_json(Some("t0"))
    );
}

#[test]
fn typed_derive_optional_absent_and_present() {
    let mut meta = BTreeMap::new();
    meta.insert("alpha".to_string(), 1u32);
    meta.insert("beta".to_string(), 2u32);
    let row = Row {
        id: 1000,
        name: "user-0000".to_string(),
        active: true,
        score: 12.5,
        note: None,
        tags: vec!["alpha".to_string(), "common".to_string()],
        meta,
        inner: Inner {
            code: 7,
            label: "nested".to_string(),
        },
    };
    let bytes = encode_typed_bytes(&row).unwrap();
    assert_eq!(
        bytes,
        encode_with_spec(&Row::typed_spec(), &row_json(None), None).unwrap()
    );
    assert_eq!(decode_typed_bytes::<Row>(&bytes).unwrap(), row);
}

#[test]
fn typed_derive_optional_fixed_fields() {
    let row = OptionalFixed {
        a: 9,
        b: Some(4242),
    };
    let json = json!({"a": 9, "b": 4242});
    let bytes = encode_typed_bytes(&row).unwrap();
    assert_eq!(
        bytes,
        encode_with_spec(&OptionalFixed::typed_spec(), &json, None).unwrap()
    );
    assert_eq!(decode_typed_bytes::<OptionalFixed>(&bytes).unwrap(), row);

    let absent = OptionalFixed { a: 9, b: None };
    let bytes = encode_typed_bytes(&absent).unwrap();
    assert_eq!(
        bytes,
        encode_with_spec(&OptionalFixed::typed_spec(), &json!({"a": 9}), None).unwrap()
    );
    assert_eq!(decode_typed_bytes::<OptionalFixed>(&bytes).unwrap(), absent);
}

#[test]
fn typed_derive_widens_payload_len_with_in_place_shift() {
    let data: Vec<u32> = (0..100).collect();
    let big = Big {
        data,
        text: "x".repeat(40),
    };
    let mut j = Map::new();
    j.insert("data".to_string(), json!(big.data));
    j.insert("text".to_string(), json!("x".repeat(40)));
    let json = JsonValue::Object(j);
    let bytes = encode_typed_bytes(&big).unwrap();
    assert_eq!(
        bytes,
        encode_with_spec(&Big::typed_spec(), &json, None).unwrap()
    );
    assert_eq!(decode_typed_bytes::<Big>(&bytes).unwrap(), big);
}

#[test]
fn nested_struct_cell_uses_payload_len_and_roundtrips() {
    let inner = Inner {
        code: 0xdead_beef,
        label: "y".repeat(200),
    };
    let bytes = encode_typed_bytes(&inner).unwrap();
    assert_eq!(decode_typed_bytes::<Inner>(&bytes).unwrap(), inner);
}
