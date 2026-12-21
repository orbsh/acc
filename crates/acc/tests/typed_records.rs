//! Schema-bearing typed records: schema-as-acc, tag-free cells, presence bitmaps.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Decode, Encode, Field, Records, Spec, TypedRecords, Writer};
use serde_json::{Value, json};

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

fn encode<T: Encode>(value: &T) -> Vec<u8> {
    let mut w = Writer::new();
    value.encode(&mut w).expect("encode");
    w.into_vec()
}

#[test]
fn spec_round_trips_through_the_json_form_and_the_compact_wire_form() {
    let spec = Spec::Struct(vec![
        field("slot", Spec::Str),
        opt_field("price", Spec::Uint),
        field(
            "tags",
            Spec::List(Box::new(Spec::Map(Box::new(Spec::Struct(vec![field(
                "k",
                Spec::Bool,
            )]))))),
        ),
    ]);
    let value = spec.to_value().expect("to value");
    assert_eq!(
        value,
        json!({
            "struct": [
                {"name": "slot", "type": "str"},
                {"name": "price", "type": "uint", "optional": true},
                {"name": "tags", "type": {"list": {"map": {"struct": [{"name": "k", "type": "bool"}]}}}}
            ]
        })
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
    let spec = Spec::Struct(vec![field("slot", Spec::Str), field("price", Spec::Uint)]);
    let bytes = encode(&spec);
    assert_eq!(
        bytes,
        vec![
            0x00, 0x09, 0x02, 0x04, b's', b'l', b'o', b't', 0x05, 0x05, b'p', b'r', b'i',
            b'c', b'e', 0x03,
        ]
    );

    let opt_list = Spec::Struct(vec![opt_field("x", Spec::List(Box::new(Spec::Str)))]);
    assert_eq!(
        encode(&opt_list),
        vec![0x00, 0x09, 0x01, 0x01, b'x', 0x80 | 0x07, 0x05]
    );

    // A schema is a first-class value, not a generic JSON-shaped one: the generic decoder refuses tag 0.
    let mut r = acc::Reader::new(&bytes);
    assert!(Value::decode(&mut r).is_err());
    // Missing schema tag and unknown kind id are refused.
    for bad in [vec![0x07, 0x05], vec![0x00, 0x7f], vec![0x00, 0x80 | 0x05], vec![0x00, 0x09, 0x01, 0x01, b'x']] {
        let mut r = acc::Reader::new(&bad);
        assert!(Spec::decode(&mut r).is_err(), "must refuse {bad:?}");
    }
}

#[test]
fn typed_records_round_trip_every_kind() {
    let spec = Spec::Struct(vec![
        field("s", Spec::Str),
        field("i", Spec::Int),
        field("u", Spec::Uint),
        field("f", Spec::Float),
        field("b", Spec::Bool),
        field("n", Spec::Null),
        field("d", Spec::Dynamic),
        field("list", Spec::List(Box::new(Spec::Int))),
        field("map", Spec::Map(Box::new(Spec::Bool))),
        field(
            "nested",
            Spec::Struct(vec![field("x", Spec::Str), opt_field("y", Spec::Uint)]),
        ),
        opt_field("maybe", Spec::Str),
    ]);
    let rows = vec![
        json!({
            "s": "price", "i": -7, "u": 42, "f": 1.5, "b": true, "n": null,
            "d": {"k": [1, "x", null]},
            "list": [1, -2, 3],
            "map": {"a": true, "b": false},
            "nested": {"x": "in", "y": 9},
            "maybe": "here"
        }),
        json!({
            "s": "", "i": 0, "u": 0, "f": -0.25, "b": false, "n": null,
            "d": null,
            "list": [],
            "map": {},
            "nested": {"x": "absent-y"}
        }),
    ];
    let batch = TypedRecords {
        schema: spec.clone(),
        rows: rows.clone(),
    };
    let bytes = acc::encode_frame(&batch).expect("encode frame");
    let back: TypedRecords = acc::decode_frame(&bytes).expect("decode frame");
    assert_eq!(back.schema, spec);
    assert_eq!(back.rows, rows);
    // Absent optional keys stay omitted (the second row has no "maybe").
    assert!(!back.rows[1].as_object().unwrap().contains_key("maybe"));
}

#[test]
fn typed_rows_drop_the_per_cell_type_tags() {
    let spec = Spec::Struct(vec![field("slot", Spec::Str), field("price", Spec::Str)]);
    let rows: Vec<Value> = (0..87)
        .map(|i| json!({"slot": format!("xmh.price.card.{i}"), "price": format!("￥{}.{}", 10 + i % 90, i % 100)}))
        .collect();
    let typed = TypedRecords {
        schema: spec,
        rows: rows.clone(),
    };
    let typed_bytes = encode(&typed);

    let keys = vec!["slot".to_string(), "price".to_string()];
    let untyped = Records {
        keys,
        rows: rows
            .iter()
            .map(|row| vec![row["slot"].clone(), row["price"].clone()])
            .collect(),
    };
    let untyped_bytes = encode(&untyped);
    assert!(
        typed_bytes.len() < untyped_bytes.len(),
        "typed {} should be smaller than untyped {}",
        typed_bytes.len(),
        untyped_bytes.len()
    );
    // Two string cells per row: the untyped form pays one tag byte per cell that the typed
    // form does not; after the compact schema header (16 B vs 12 B of keys) the typed form is
    // 2 346 B against 2 516 B.
    assert_eq!(untyped_bytes.len(), 2516);
    assert_eq!(typed_bytes.len(), 2346);
    assert!(
        untyped_bytes.len() - typed_bytes.len() > 87,
        "typed {} vs untyped {}",
        typed_bytes.len(),
        untyped_bytes.len()
    );

    let mut r = acc::Reader::new(&typed_bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
}

#[test]
fn nested_structs_in_lists_and_maps_keep_their_presence_bits() {
    let inner = Spec::Struct(vec![field("a", Spec::Int), opt_field("b", Spec::Bool)]);
    let spec = Spec::Struct(vec![
        field("items", Spec::List(Box::new(inner.clone()))),
        field("by_name", Spec::Map(Box::new(inner))),
    ]);
    let rows = vec![json!({
        "items": [{"a": 1}, {"a": 2, "b": true}],
        "by_name": {"x": {"a": 3}, "y": {"a": 4, "b": false}}
    })];
    let bytes = encode(&TypedRecords {
        schema: spec,
        rows: rows.clone(),
    });
    let mut r = acc::Reader::new(&bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
}

#[test]
fn optional_dynamic_field_distinguishes_absent_from_present_null() {
    let spec = Spec::Struct(vec![opt_field("v", Spec::Dynamic)]);
    let rows = vec![json!({}), json!({"v": null}), json!({"v": 5})];
    let bytes = encode(&TypedRecords {
        schema: spec,
        rows: rows.clone(),
    });
    let mut r = acc::Reader::new(&bytes);
    let back = TypedRecords::decode(&mut r).expect("decode");
    assert_eq!(back.rows, rows);
    assert!(!back.rows[0].as_object().unwrap().contains_key("v"));
    assert!(back.rows[1].as_object().unwrap().contains_key("v"));
}

#[test]
fn bad_schemas_and_rows_are_refused() {
    // Schema must be a struct at the top.
    let not_struct = TypedRecords {
        schema: Spec::Str,
        rows: vec![],
    };
    let mut w = Writer::new();
    assert!(not_struct.encode(&mut w).is_err());

    // Missing schema tag / unknown kind in a schema value.
    let mut r = acc::Reader::new(&[0x00, 0x7f]);
    assert!(Spec::decode(&mut r).is_err());

    // Duplicate fields.
    let dup = Spec::Struct(vec![field("a", Spec::Str), field("a", Spec::Int)]);
    assert!(dup.to_value().is_err());

    // Duplicate from value.
    let v = json!({"struct": [{"name": "a", "type": "str"}, {"name": "a", "type": "int"}]});
    assert!(Spec::from_value(&v).is_err());

    let spec = Spec::Struct(vec![field("a", Spec::Str), opt_field("b", Spec::Uint)]);
    // Wrong cell kind.
    let bad = TypedRecords {
        schema: spec.clone(),
        rows: vec![json!({"a": 1})],
    };
    let mut w = Writer::new();
    assert!(bad.encode(&mut w).is_err());
    // Missing required field.
    let missing = TypedRecords {
        schema: spec.clone(),
        rows: vec![json!({"b": 1})],
    };
    let mut w = Writer::new();
    assert!(missing.encode(&mut w).is_err());
    // Unknown field.
    let unknown = TypedRecords {
        schema: spec.clone(),
        rows: vec![json!({"a": "s", "c": 1})],
    };
    let mut w = Writer::new();
    assert!(unknown.encode(&mut w).is_err());
    // Required field with null is not allowed for non-null/non-dynamic kinds.
    let null_required = TypedRecords {
        schema: spec,
        rows: vec![json!({"a": null})],
    };
    let mut w = Writer::new();
    assert!(null_required.encode(&mut w).is_err());
}

#[test]
fn truncated_typed_records_are_a_decode_error() {
    let spec = Spec::Struct(vec![field("a", Spec::Str)]);
    let batch = TypedRecords {
        schema: spec,
        rows: vec![json!({"a": "hello"})],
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
