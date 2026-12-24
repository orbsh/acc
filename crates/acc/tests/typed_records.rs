//! Schema-bearing typed records: schema-as-acc, tag-free cells, presence bitmaps (v10).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Decode, Encode, Field, Records, Spec, TypedRecords, Value, Writer};
use serde_json::json;

mod common;
use common::{parse_with, to_acc};

fn field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: false,
    }
}

fn opt_field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: true,
    }
}

fn st(fields: Vec<Field>) -> Spec {
    Spec::Struct {
        fields,
        open: false,
    }
}

fn encode<T: Encode>(value: &T) -> Vec<u8> {
    let mut w = Writer::new();
    value.encode(&mut w).expect("encode");
    w.into_vec()
}

#[test]
fn spec_round_trips_through_the_json_form_and_the_compact_wire_form() {
    let spec = st(vec![
        field("slot", Spec::Str),
        opt_field("price", Spec::U64),
        field(
            "tags",
            Spec::List(Box::new(Spec::Map(Box::new(st(vec![field(
                "k",
                Spec::Bool,
            )]))))),
        ),
    ]);
    let value = spec.to_value().expect("to value");
    assert_eq!(
        value,
        to_acc(json!({
            "struct": [
                {"name": "slot", "type": "str"},
                {"name": "price", "type": "u64", "optional": true},
                {"name": "tags", "type": {"list": {"map": {"struct": [{"name": "k", "type": "bool"}]}}}}
            ]
        }))
    );
    assert_eq!(Spec::from_value(&value).expect("from value"), spec);

    let bytes = encode(&spec);
    assert_eq!(bytes[0], 0, "the schema tag is 0");
    let mut r = acc::Reader::new(&bytes);
    let back = <Spec as acc::Decode>::decode(&mut r).expect("decode schema");
    assert_eq!(back, spec);
    r.finish().expect("no trailing bytes");
}

#[test]
fn schema_wire_is_tagged_compact_kinds() {
    let spec = st(vec![field("slot", Spec::Str), field("price", Spec::U64)]);
    let bytes = encode(&spec);
    assert_eq!(
        bytes,
        vec![
            0x00, 0x17, 0x02, 0x00, 0x04, b's', b'l', b'o', b't', 0x13, 0x05, b'p', b'r', b'i',
            b'c', b'e', 0x05,
        ]
    );

    let opt_list = st(vec![opt_field("x", Spec::List(Box::new(Spec::Str)))]);
    assert_eq!(
        encode(&opt_list),
        vec![0x00, 0x17, 0x01, 0x00, 0x01, b'x', 0x80 | 0x15, 0x13]
    );

    // Tag 0 is the schema value; the variant decoder refuses type nibble 0.
    let mut r = acc::Reader::new(&bytes);
    assert!(Value::decode(&mut r).is_err());
    // Missing schema tag and unknown kind ids are refused.
    for bad in [
        vec![0x10, 0x13],
        vec![0x00, 0x7f],
        vec![0x00, 0x80 | 0x13],
        vec![0x00, 0x17, 0x01, 0x00, 0x01, b'x'],
    ] {
        let mut r = acc::Reader::new(&bad);
        assert!(Spec::decode(&mut r).is_err(), "must refuse {bad:?}");
    }
}

#[test]
fn typed_records_round_trip_every_kind() {
    let spec = st(vec![
        field("s", Spec::Str),
        field("i", Spec::I64),
        field("u", Spec::U64),
        field("f", Spec::F64),
        field("b", Spec::Bool),
        field("n", Spec::Null),
        field("v", Spec::Variant),
        field("list", Spec::List(Box::new(Spec::I64))),
        field("map", Spec::Map(Box::new(Spec::Bool))),
        field(
            "nested",
            st(vec![field("x", Spec::Str), opt_field("y", Spec::U64)]),
        ),
        opt_field("maybe", Spec::Str),
    ]);
    let rows = vec![
        parse_with(
            &spec,
            r#"{"s":"price","i":-7,"u":42,"f":1.5,"b":true,"n":null,"v":{"k":[1,"x",null]},"list":[1,-2,3],"map":{"a":true,"b":false},"nested":{"x":"in","y":9},"maybe":"here"}"#,
        ),
        parse_with(
            &spec,
            r#"{"s":"","i":0,"u":0,"f":-0.25,"b":false,"n":null,"v":null,"list":[],"map":{},"nested":{"x":"absent-y"}}"#,
        ),
    ];
    let batch = TypedRecords {
        schema: spec.clone(),
        rows: rows.clone(),
    };
    let bytes = acc::encode_frame(&batch).expect("encode frame");
    let back: TypedRecords = acc::decode_frame(&bytes).expect("decode frame");
    assert_eq!(back.schema, spec);
    assert_eq!(back.rows, rows);
    assert!(back.rows[1].get("maybe").is_none());
}

#[test]
fn typed_rows_drop_the_per_cell_type_tags() {
    let spec = st(vec![
        field("slot", Spec::Str),
        field("price", Spec::Str),
        field("origin", Spec::Str),
    ]);
    let rows: Vec<Value> = (0..87)
        .map(|i| {
            let text = format!(
                r#"{{"slot":"xmh.price.card.{i}.long-value","price":"price-string-{}.{}","origin":"origin-value-with-more-than-fourteen-bytes-{i}"}}"#,
                10 + i % 90,
                i % 100
            );
            parse_with(&spec, &text)
        })
        .collect();
    let typed = TypedRecords {
        schema: spec,
        rows: rows.clone(),
    };
    let typed_bytes = encode(&typed);

    let keys = vec![
        "slot".to_string(),
        "price".to_string(),
        "origin".to_string(),
    ];
    let untyped = Records {
        keys,
        rows: rows
            .iter()
            .map(|row| {
                vec![
                    row.get("slot").unwrap().clone(),
                    row.get("price").unwrap().clone(),
                    row.get("origin").unwrap().clone(),
                ]
            })
            .collect(),
    };
    let untyped_bytes = encode(&untyped);
    assert!(
        typed_bytes.len() < untyped_bytes.len(),
        "typed {} should be smaller than untyped {}",
        typed_bytes.len(),
        untyped_bytes.len()
    );

    let mut r = acc::Reader::new(&typed_bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
}

#[test]
fn nested_structs_in_lists_and_maps_keep_their_presence_bits() {
    let inner = st(vec![field("a", Spec::I64), opt_field("b", Spec::Bool)]);
    let spec = st(vec![
        field("items", Spec::List(Box::new(inner.clone()))),
        field("by_name", Spec::Map(Box::new(inner))),
    ]);
    let rows = vec![parse_with(
        &spec,
        r#"{"items":[{"a":1},{"a":2,"b":true}],"by_name":{"x":{"a":3},"y":{"a":4,"b":false}}}"#,
    )];
    let bytes = encode(&TypedRecords {
        schema: spec,
        rows: rows.clone(),
    });
    let mut r = acc::Reader::new(&bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
}

#[test]
fn optional_variant_field_distinguishes_absent_from_present_null() {
    let spec = st(vec![opt_field("v", Spec::Variant)]);
    let rows = vec![
        parse_with(&spec, r#"{}"#),
        parse_with(&spec, r#"{"v":null}"#),
        parse_with(&spec, r#"{"v":5}"#),
    ];
    let bytes = encode(&TypedRecords {
        schema: spec,
        rows: rows.clone(),
    });
    let mut r = acc::Reader::new(&bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
    assert!(back.rows[0].get("v").is_none());
    assert!(back.rows[1].get("v").is_some());
}

#[test]
fn bad_schemas_and_rows_are_refused() {
    let not_struct = TypedRecords {
        schema: Spec::Str,
        rows: vec![],
    };
    let mut w = Writer::new();
    assert!(not_struct.encode(&mut w).is_err());

    let mut r = acc::Reader::new(&[0x00, 0x7f]);
    assert!(Spec::decode(&mut r).is_err());

    let dup = st(vec![field("a", Spec::Str), field("a", Spec::I64)]);
    assert!(dup.to_value().is_err());

    let v = to_acc(json!({"struct": [{"name": "a", "type": "str"}, {"name": "a", "type": "i64"}]}));
    assert!(Spec::from_value(&v).is_err());

    let spec = st(vec![field("a", Spec::Str), opt_field("b", Spec::U64)]);
    let bad = TypedRecords {
        schema: spec.clone(),
        rows: vec![Value::Map(vec![("a".into(), Value::Int(1))])],
    };
    let mut w = Writer::new();
    assert!(bad.encode(&mut w).is_err());
    let missing = TypedRecords {
        schema: spec.clone(),
        rows: vec![Value::Map(vec![("b".into(), Value::Uint(1))])],
    };
    let mut w = Writer::new();
    assert!(missing.encode(&mut w).is_err());
    let unknown = TypedRecords {
        schema: spec.clone(),
        rows: vec![Value::Map(vec![
            ("a".into(), Value::Str("s".into())),
            ("c".into(), Value::Int(1)),
        ])],
    };
    let mut w = Writer::new();
    assert!(unknown.encode(&mut w).is_err());
    let null_required = TypedRecords {
        schema: spec,
        rows: vec![Value::Map(vec![("a".into(), Value::Null)])],
    };
    let mut w = Writer::new();
    assert!(null_required.encode(&mut w).is_err());
}

#[test]
fn truncated_typed_records_are_a_decode_error() {
    let spec = st(vec![field("a", Spec::Str)]);
    let batch = TypedRecords {
        rows: vec![parse_with(&spec, r#"{"a":"hello"}"#)],
        schema: spec,
    };
    let bytes = encode(&batch);
    for cut in 0..bytes.len() {
        let mut r = acc::Reader::new(&bytes[..cut]);
        assert!(
            TypedRecords::decode(&mut r).is_err(),
            "prefix of length {cut} must not decode"
        );
    }
}
