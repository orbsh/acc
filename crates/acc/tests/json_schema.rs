//! JSON Schema interchange (ADR-0004): export shape, import conventions, refused keywords.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Field, Spec};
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

fn sample_spec() -> Spec {
    Spec::Struct(vec![
        field("slot", Spec::Str),
        opt_field("price", Spec::Uint),
        field("attrs", Spec::Dynamic),
        field(
            "nested",
            Spec::Struct(vec![opt_field("note", Spec::Str), field("ok", Spec::Bool)]),
        ),
        field("tags", Spec::List(Box::new(Spec::Str))),
        field("meta", Spec::Map(Box::new(Spec::Int))),
        field("amount", Spec::Float),
        field("maybe", Spec::Null),
    ])
}

#[test]
fn export_writes_the_documented_json_schema_shape() {
    let schema = sample_spec().to_json_schema().expect("export");
    assert_eq!(
        schema,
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
        })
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
    let schema = json!({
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
    });
    let spec = Spec::from_json_schema(&schema).expect("import");
    let Spec::Struct(fields) = spec else {
        panic!("expected struct");
    };
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["b", "a", "d", "m", "l"]);
    let opts: Vec<bool> = fields.iter().map(|f| f.optional).collect();
    assert_eq!(opts, [true, false, false, true, true]);
    assert_eq!(fields[1].ty, Spec::Uint);
    assert_eq!(fields[2].ty, Spec::Dynamic);
    assert_eq!(fields[3].ty, Spec::Map(Box::new(Spec::Bool)));
    assert_eq!(fields[4].ty, Spec::List(Box::new(Spec::Null)));
}

#[test]
fn without_x_acc_order_properties_order_is_the_fallback() {
    let schema = json!({
        "type": "object",
        "properties": {
            "b": {"type": "string"},
            "a": {"type": "boolean"}
        },
        "required": ["a", "b"]
    });
    let Spec::Struct(fields) = Spec::from_json_schema(&schema).expect("import") else {
        panic!("expected struct");
    };
    // JSON object order is the fallback: with `serde_json` preserve_order enabled
    // the properties map keeps the order the JSON document wrote.
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["b", "a"]);
}

#[test]
fn dynamic_accepts_true_empty_object_and_annotations_only() {
    for schema in [
        json!(true),
        json!({}),
        json!({"title": "anything"}),
        json!({"description": "d"}),
    ] {
        assert_eq!(
            Spec::from_json_schema(&schema).expect("import"),
            Spec::Dynamic,
            "schema {schema}"
        );
    }
    assert_eq!(
        Spec::Dynamic.to_json_schema().expect("export"),
        Value::Bool(true)
    );
}

#[test]
fn open_objects_and_unsupported_keywords_are_refused() {
    let open = json!({
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "additionalProperties": true
    });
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
            Spec::from_json_schema(&schema).is_err(),
            "schema must be refused: {schema}"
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

    let mut schema = json!({"type": "string"});
    for _ in 0..70 {
        schema = json!({"type": "array", "items": schema});
    }
    assert!(Spec::from_json_schema(&schema).is_err());
}
