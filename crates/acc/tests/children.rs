//! The struct children block (wire 12): a self-recursive node schema whose child documents ride
//! in a dedicated region after the variable cells, keyed by a boundary name (default `children`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, Field, Reader, Spec, Value, decode_field, decode_json_with_spec,
    decode_value_with_spec, encode_json_with_spec, encode_value_with_spec, field_span,
};

fn field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: false,
    }
}

fn node(name: &str) -> Spec {
    Spec::Struct {
        fields: vec![field("label", Spec::Str)],
        open: false,
        children: Some(name.to_string()),
    }
}

fn text(v: &str) -> Value {
    Value::Str(v.to_string())
}

fn map(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

#[test]
fn schema_round_trips_with_the_children_flag_and_key() {
    let spec = node("children");
    let mut w = acc::Writer::new();
    spec.encode(&mut w).unwrap();
    let bytes = w.into_vec();
    assert_eq!(bytes[0], 0);
    // kind struct, field count 1, flags 0b10 (children), then key name "children"
    assert_eq!(bytes[1], 23);
    assert_eq!(bytes[2], 1);
    assert_eq!(bytes[3], 0b10);
    assert_eq!(bytes[4], 8);
    assert_eq!(&bytes[5..13], b"children");
    let mut r = Reader::new(&bytes);
    let back = Spec::decode(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(back, spec);
    assert_eq!(back.children_key(), Some("children"));

    let desc = spec.to_value().unwrap();
    let from = Spec::from_value(&desc).unwrap();
    assert_eq!(from, spec);
}

#[test]
fn the_boundary_key_must_not_collide_with_a_field_and_empty_nodes_need_children() {
    let collide = Spec::Struct {
        fields: vec![field("children", Spec::Str)],
        open: false,
        children: Some("children".into()),
    };
    let err =
        encode_value_with_spec(&collide, &map(vec![("children", text("x"))]), None).unwrap_err();
    assert!(err.to_string().contains("collides"), "{err}");

    let collision_only_at_validation = collide.to_value().unwrap_err();
    assert!(
        collision_only_at_validation
            .to_string()
            .contains("collides")
    );

    let bare = Spec::Struct {
        fields: vec![],
        open: false,
        children: None,
    };
    assert!(
        bare.to_value()
            .unwrap_err()
            .to_string()
            .contains("at least one")
    );
    let pure_node = Spec::Struct {
        fields: vec![],
        open: false,
        children: Some("children".into()),
    };
    assert_eq!(
        Spec::from_value(&pure_node.to_value().unwrap()).unwrap(),
        pure_node
    );
}

#[test]
fn a_node_document_carries_children_in_the_dedicated_region() {
    let spec = node("children");
    let value = map(vec![
        ("label", text("root")),
        (
            "children",
            Value::List(vec![
                map(vec![("label", text("a"))]),
                map(vec![
                    ("label", text("b")),
                    (
                        "children",
                        Value::List(vec![map(vec![("label", text("b1"))])]),
                    ),
                ]),
            ]),
        ),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    let back = decode_value_with_spec(&spec, &bytes, None).unwrap();
    assert_eq!(back, value);

    // flags: variable (label is str) | children present
    // fixed section empty; flags at byte 0; then the label str cell.
    assert_eq!(bytes[0], 0b10 | 0b1000);
    // field span / decode_field still reach the declared field (children region is last)
    let span = field_span(&spec, &bytes, "label").unwrap().unwrap();
    assert_eq!(span.offset, 1);
    let label = decode_field(&spec, &bytes, "label", None).unwrap().unwrap();
    assert_eq!(label, text("root"));

    // a leaf carries no children key back
    let leaf = map(vec![("label", text("solo"))]);
    let leaf_bytes = encode_value_with_spec(&spec, &leaf, None).unwrap();
    assert_eq!(leaf_bytes[0], 0b0000_0010);
    assert_eq!(
        decode_value_with_spec(&spec, &leaf_bytes, None).unwrap(),
        leaf
    );

    // an empty children list normalizes to absent
    let empty = map(vec![
        ("label", text("solo")),
        ("children", Value::List(vec![])),
    ]);
    assert_eq!(
        encode_value_with_spec(&spec, &empty, None).unwrap(),
        leaf_bytes
    );
}

#[test]
fn children_are_validated_and_wrong_shapes_are_refused() {
    let spec = node("children");
    let bad = map(vec![("label", text("x")), ("children", text("nope"))]);
    assert!(encode_value_with_spec(&spec, &bad, None).is_err());

    let bad_child = map(vec![
        ("label", text("x")),
        ("children", Value::List(vec![text("not a node")])),
    ]);
    assert!(encode_value_with_spec(&spec, &bad_child, None).is_err());

    let unknown = map(vec![
        ("label", text("x")),
        ("children", Value::List(vec![map(vec![("zzz", text("?"))])])),
    ]);
    assert!(encode_value_with_spec(&spec, &unknown, None).is_err());

    // flags bit 3 without a children-capable schema is refused
    let plain = Spec::structure(vec![field("label", Spec::Str)]);
    let bytes = [0b0000_1010u8, 1, b'x'];
    assert!(decode_value_with_spec(&plain, &bytes, None).is_err());
}

#[test]
fn json_text_round_trips_children_under_the_default_and_custom_key() {
    let spec = node("children");
    let json =
        r#"{"label":"root","children":[{"label":"a"},{"label":"b","children":[{"label":"b1"}]}]}"#;
    let bytes = encode_json_with_spec(&spec, json, None).unwrap();
    assert_eq!(decode_json_with_spec(&spec, &bytes, None).unwrap(), json);
    let value = decode_value_with_spec(&spec, &bytes, None).unwrap();
    assert_eq!(encode_value_with_spec(&spec, &value, None).unwrap(), bytes,);

    let kids = node("kids");
    let json2 = r#"{"label":"root","kids":[{"label":"a"}]}"#;
    let bytes2 = encode_json_with_spec(&kids, json2, None).unwrap();
    assert_eq!(decode_json_with_spec(&kids, &bytes2, None).unwrap(), json2);
    assert!(encode_json_with_spec(&kids, r#"{"label":"root","children":[]}"#, None).is_err());

    // a field may still be named `children` when the block key is something else
    let with_field = Spec::Struct {
        fields: vec![field("children", Spec::Str)],
        open: false,
        children: Some("kids".into()),
    };
    let j = r#"{"children":"data","kids":[{"children":"kid"}]}"#;
    let b = encode_json_with_spec(&with_field, j, None).unwrap();
    assert_eq!(decode_json_with_spec(&with_field, &b, None).unwrap(), j);
}

#[test]
fn the_recursion_is_bounded_by_max_depth() {
    let spec = node("children");
    let mut v = map(vec![("label", text("leaf"))]);
    for _ in 0..(acc::MAX_DEPTH + 2) {
        v = map(vec![
            ("label", text("n")),
            ("children", Value::List(vec![v])),
        ]);
    }
    assert!(encode_value_with_spec(&spec, &v, None).is_err());
}

#[test]
fn json_schema_refuses_a_recursive_children_struct() {
    let spec = node("children");
    let err = spec.to_json_schema().unwrap_err();
    assert!(err.to_string().contains("children"), "{err}");
}

#[test]
fn typed_records_carry_node_rows() {
    let spec = node("children");
    let batch = acc::TypedRecords {
        schema: spec.clone(),
        rows: vec![
            map(vec![
                ("label", text("a")),
                (
                    "children",
                    Value::List(vec![map(vec![("label", text("a1"))])]),
                ),
            ]),
            map(vec![("label", text("b"))]),
        ],
    };
    let bytes = acc::encode_frame(&batch).unwrap();
    let back = acc::decode_frame::<acc::TypedRecords>(&bytes).unwrap();
    assert_eq!(back, batch);
}
