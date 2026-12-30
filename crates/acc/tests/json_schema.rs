//! JSON Schema interchange (ADR-0004): export shape, import conventions, refused keywords.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Field, Spec};
use serde_json::json;

mod common;
use common::{assert_json, parse, to_acc};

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
        children: None,
    }
}

fn sample_spec() -> Spec {
    st(vec![
        field("slot", Spec::Str),
        opt_field("price", Spec::U64),
        field("attrs", Spec::Variant),
        field(
            "nested",
            st(vec![opt_field("note", Spec::Str), field("ok", Spec::Bool)]),
        ),
        field("tags", Spec::List(Box::new(Spec::Str))),
        field("meta", Spec::Map(Box::new(Spec::I64))),
        field("amount", Spec::F64),
        field("maybe", Spec::Null),
    ])
}

#[test]
fn export_writes_the_documented_json_schema_shape() {
    let schema = sample_spec().to_json_schema().expect("export");
    assert_json(
        &schema,
        json!({
            "type": "object",
            "properties": {
                "slot": {"type": "string"},
                "price": {"type": "integer", "x-acc-kind": "uint"},
                "attrs": true,
                "nested": {
                    "type": "object",
                    "properties": {
                        "note": {"type": "string"},
                        "ok": {"type": "boolean"}
                    },
                    "required": ["ok"],
                    "additionalProperties": false,
                    "x-acc-order": ["note", "ok"]
                },
                "tags": {"type": "array", "items": {"type": "string"}},
                "meta": {"type": "object", "additionalProperties": {"type": "integer"}},
                "amount": {"type": "number"},
                "maybe": {"type": "null"}
            },
            "required": ["slot", "attrs", "nested", "tags", "meta", "amount", "maybe"],
            "additionalProperties": false,
            "x-acc-order": ["slot", "price", "attrs", "nested", "tags", "meta", "amount", "maybe"]
        }),
    );
}

#[test]
fn export_import_round_trips_nested_specs() {
    let spec = sample_spec();
    let schema = spec.to_json_schema().expect("export");
    let back = Spec::from_json_schema(&schema).expect("import");
    assert_eq!(back, spec);
}

#[test]
fn import_reads_order_required_and_optional_from_the_extensions() {
    let schema = to_acc(json!({
        "type": "object",
        "properties": {
            "b": {"type": "string"},
            "a": {"type": "integer", "x-acc-kind": "uint"},
            "d": true,
            "m": {"type": "object", "additionalProperties": {"type": "boolean"}},
            "l": {"type": "array", "items": {"type": "null"}}
        },
        "required": ["a", "d"],
        "x-acc-order": ["b", "a", "d", "m", "l"],
        "additionalProperties": false
    }));
    let spec = Spec::from_json_schema(&schema).expect("import");
    let Spec::Struct { fields, open, .. } = spec else {
        panic!("expected struct");
    };
    assert!(!open);
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["b", "a", "d", "m", "l"]);
    let opts: Vec<bool> = fields.iter().map(|f| f.optional).collect();
    assert_eq!(opts, [true, false, false, true, true]);
    assert_eq!(fields[1].ty, Spec::U64);
    assert_eq!(fields[2].ty, Spec::Variant);
    assert_eq!(fields[3].ty, Spec::Map(Box::new(Spec::Bool)));
    assert_eq!(fields[4].ty, Spec::List(Box::new(Spec::Null)));
}

#[test]
fn without_x_acc_order_properties_order_is_the_fallback() {
    // Raw JSON text keeps the written property order; serde_json::Value sorts object keys by
    // default and would erase what this test is checking.
    let schema = parse(
        r#"{"type":"object","properties":{"b":{"type":"string"},"a":{"type":"boolean"}},"required":["a","b"]}"#,
    );
    let Spec::Struct { fields, .. } = Spec::from_json_schema(&schema).expect("import") else {
        panic!("expected struct");
    };
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["b", "a"]);
}

#[test]
fn variant_accepts_true_empty_object_and_annotations_only() {
    for schema in [
        json!(true),
        json!({}),
        json!({"title": "anything"}),
        json!({"description": "d"}),
    ] {
        assert_eq!(
            Spec::from_json_schema(&to_acc(schema)).expect("import"),
            Spec::Variant
        );
    }
    assert_eq!(
        Spec::Variant.to_json_schema().expect("export"),
        acc::Value::Bool(true)
    );
}

#[test]
fn open_objects_and_unsupported_keywords_are_refused() {
    let open = to_acc(json!({
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "additionalProperties": true
    }));
    assert!(Spec::from_json_schema(&open).is_err());

    for schema in [
        json!({"type": "string", "pattern": "^x$"}),
        json!({"type": "string", "enum": ["a", "b"]}),
        json!({"$ref": "#/$defs/x"}),
        json!({"type": "array", "items": [{"type": "string"}]}),
        json!({"type": "integer", "x-acc-kind": "big"}),
        json!({"type": ["string", "null"]}),
        json!({"type": "array"}),
        json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["b"]}),
        json!({"type": "object", "properties": {"a": {"type": "string"}}, "x-acc-order": ["b"]}),
        json!({"type": "object", "properties": {"a": {"type": "string"}}, "x-acc-order": []}),
        json!({"properties": {"a": {"type": "string"}}}),
        json!(false),
    ] {
        assert!(
            Spec::from_json_schema(&to_acc(schema)).is_err(),
            "schema must be refused"
        );
    }
}

#[test]
fn nesting_beyond_the_depth_cap_is_refused_in_both_directions() {
    let mut spec = Spec::Str;
    for _ in 0..70 {
        spec = Spec::List(Box::new(spec));
    }
    assert!(spec.to_json_schema().is_err());

    // The text boundary refuses deeper trees too, so wrap the schema value directly.
    let mut schema = acc::Value::Map(vec![("type".into(), acc::Value::Str("string".into()))]);
    for _ in 0..70 {
        schema = acc::Value::Map(vec![
            ("type".into(), acc::Value::Str("array".into())),
            ("items".into(), schema),
        ]);
    }
    assert!(Spec::from_json_schema(&schema).is_err());
}
