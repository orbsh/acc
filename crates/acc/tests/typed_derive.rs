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
    IntEncoding, Options, Spec, TypedDocument, decode_typed_bytes, decode_typed_bytes_with,
    decode_with_spec, encode_typed_bytes, encode_typed_bytes_with, encode_with_spec,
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
    let spec = Row::typed_spec(&Options::default());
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
        encode_with_spec(&Row::typed_spec(&Options::default()), &row_json(None), None).unwrap()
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
        encode_with_spec(&OptionalFixed::typed_spec(&Options::default()), &json, None).unwrap()
    );
    assert_eq!(decode_typed_bytes::<OptionalFixed>(&bytes).unwrap(), row);

    let absent = OptionalFixed { a: 9, b: None };
    let bytes = encode_typed_bytes(&absent).unwrap();
    assert_eq!(
        bytes,
        encode_with_spec(
            &OptionalFixed::typed_spec(&Options::default()),
            &json!({"a": 9}),
            None
        )
        .unwrap()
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
        encode_with_spec(&Big::typed_spec(&Options::default()), &json, None).unwrap()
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

#[derive(Debug, PartialEq, Clone, acc_derive::AccTyped)]
struct OptionInner {
    code: u32,
    label: String,
}

#[derive(Debug, PartialEq, Clone, acc_derive::AccTyped)]
struct OptionRow {
    id: u64,
    count: u32,
    small: u16,
    name: String,
    active: bool,
    inner: OptionInner,
}

fn typed_field(name: &str, ty: Spec, optional: bool) -> acc::Field {
    acc::Field {
        name: name.to_string(),
        ty,
        optional,
    }
}

#[derive(Debug, PartialEq, Clone, acc_derive::AccTyped)]
#[acc(open)]
struct OpenRow {
    id: u64,
    name: String,
    note: Option<String>,
}

#[derive(Debug, PartialEq, Clone, acc_derive::AccTyped)]
struct HasOpen {
    id: u32,
    inner: (OpenRow, acc::Value),
}

fn open_extras() -> acc::Value {
    acc::Value::Map(vec![
        ("tag".to_string(), acc::Value::Str("x".to_string())),
        ("n".to_string(), acc::Value::Int(7)),
    ])
}

#[test]
fn typed_derive_open_document_roundtrips_with_extras_tuple() {
    let row = OpenRow {
        id: 1000,
        name: "user-0000".to_string(),
        note: Some("t0".to_string()),
    };
    let extras = open_extras();
    let spec = <OpenRow as acc::TypedOpenDocument>::typed_spec(&Options::default());
    assert!(matches!(spec, Spec::Struct { open: true, .. }));
    let pair = (row.clone(), extras.clone());
    let bytes = encode_typed_bytes(&pair).unwrap();
    let json = json!({
        "id": 1000u64,
        "name": "user-0000",
        "note": "t0",
        "tag": "x",
        "n": 7,
    });
    assert_eq!(bytes, encode_with_spec(&spec, &json, None).unwrap());
    assert_eq!(
        decode_typed_bytes::<(OpenRow, acc::Value)>(&bytes).unwrap(),
        pair
    );
    assert_eq!(decode_with_spec(&spec, &bytes, None).unwrap(), json);
}

#[test]
fn typed_derive_open_document_empty_extras_has_no_wire_segment() {
    let row = OpenRow {
        id: 1,
        name: "n".to_string(),
        note: None,
    };
    let spec = <OpenRow as acc::TypedOpenDocument>::typed_spec(&Options::default());
    let empty = (row.clone(), acc::Value::Map(Vec::new()));
    let bytes = encode_typed_bytes(&empty).unwrap();
    let json = json!({"id": 1u64, "name": "n"});
    assert_eq!(bytes, encode_with_spec(&spec, &json, None).unwrap());
    assert_eq!(
        decode_typed_bytes::<(OpenRow, acc::Value)>(&bytes).unwrap(),
        empty
    );
    let null_extras = (row.clone(), acc::Value::Null);
    let null_bytes = encode_typed_bytes(&null_extras).unwrap();
    assert_eq!(null_bytes, bytes);
    assert_eq!(
        decode_typed_bytes::<(OpenRow, acc::Value)>(&null_bytes).unwrap(),
        empty
    );
}

#[test]
fn typed_derive_open_document_refuses_bad_extras() {
    let row = OpenRow {
        id: 1,
        name: "n".to_string(),
        note: None,
    };
    assert!(encode_typed_bytes(&(row.clone(), acc::Value::Uint(1))).is_err());
    let collision = acc::Value::Map(vec![("id".to_string(), acc::Value::Uint(2))]);
    assert!(encode_typed_bytes(&(row.clone(), collision)).is_err());
    let dup = acc::Value::Map(vec![
        ("x".to_string(), acc::Value::Uint(1)),
        ("x".to_string(), acc::Value::Uint(2)),
    ]);
    assert!(encode_typed_bytes(&(row, dup)).is_err());
}

#[test]
fn typed_derive_nested_open_document_cell_roundtrips() {
    let row = OpenRow {
        id: 8,
        name: "inner".to_string(),
        note: None,
    };
    let extras = open_extras();
    let outer = HasOpen {
        id: 3,
        inner: (row, extras),
    };
    let bytes = encode_typed_bytes(&outer).unwrap();
    assert_eq!(decode_typed_bytes::<HasOpen>(&bytes).unwrap(), outer);
}

#[test]
fn runtime_options_select_fixed_and_vint_layouts() {
    let row = OptionRow {
        id: 5,
        count: 9,
        small: 7,
        name: "n".to_string(),
        active: true,
        inner: OptionInner {
            code: 3,
            label: "x".to_string(),
        },
    };
    let json = json!({
        "id": 5u64,
        "count": 9u32,
        "small": 7u16,
        "name": "n",
        "active": true,
        "inner": {"code": 3u32, "label": "x"},
    });

    let compact_inner = Spec::Struct {
        fields: vec![
            typed_field("code", Spec::Vint(4), false),
            typed_field("label", Spec::Str, false),
        ],
        open: false,
    };
    let expected_compact = Spec::Struct {
        fields: vec![
            typed_field("id", Spec::Vint(8), false),
            typed_field("count", Spec::Vint(4), false),
            typed_field("small", Spec::Vint(2), false),
            typed_field("name", Spec::Str, false),
            typed_field("active", Spec::Bool, false),
            typed_field("inner", compact_inner, false),
        ],
        open: false,
    };
    assert_eq!(OptionRow::typed_spec(&Options::COMPACT), expected_compact);

    let fixed_inner = Spec::Struct {
        fields: vec![
            typed_field("code", Spec::U32, false),
            typed_field("label", Spec::Str, false),
        ],
        open: false,
    };
    let expected_fixed = Spec::Struct {
        fields: vec![
            typed_field("id", Spec::U64, false),
            typed_field("count", Spec::U32, false),
            typed_field("small", Spec::U16, false),
            typed_field("name", Spec::Str, false),
            typed_field("active", Spec::Bool, false),
            typed_field("inner", fixed_inner, false),
        ],
        open: false,
    };
    assert_eq!(OptionRow::typed_spec(&Options::FIXED), expected_fixed);
    assert_eq!(OptionRow::typed_spec(&Options::default()), expected_compact);
    assert_eq!(Options::default(), Options::COMPACT);
    assert_eq!(Options::default().int_encoding(), IntEncoding::Vint);
    assert_eq!(Options::FIXED.int_encoding(), IntEncoding::Fixed);
    assert_eq!(
        Options::default().with_int_encoding(IntEncoding::Fixed),
        Options::FIXED
    );
    assert_eq!(
        Options::FIXED.with_int_encoding(IntEncoding::Vint),
        Options::COMPACT
    );

    let fixed = encode_typed_bytes_with(&row, &Options::FIXED).unwrap();
    let compact = encode_typed_bytes(&row).unwrap();
    assert_eq!(
        fixed,
        encode_with_spec(&expected_fixed, &json, None).unwrap()
    );
    assert_eq!(
        compact,
        encode_with_spec(&expected_compact, &json, None).unwrap()
    );
    assert!(compact.len() < fixed.len());
    assert_eq!(
        decode_typed_bytes_with::<OptionRow>(&fixed, &Options::FIXED).unwrap(),
        row
    );
    assert_eq!(decode_typed_bytes::<OptionRow>(&compact).unwrap(), row);
    assert_eq!(
        encode_typed_bytes_with(&row, &Options::COMPACT).unwrap(),
        compact
    );
    assert_eq!(
        encode_typed_bytes_with(
            &row,
            &Options::default().with_int_encoding(IntEncoding::Fixed)
        )
        .unwrap(),
        fixed
    );
    // Decoding with the other options must fail the layout check.
    assert!(decode_typed_bytes_with::<OptionRow>(&compact, &Options::FIXED).is_err());
}
