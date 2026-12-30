//! The closed `enum` schema kind: schema bytes, tag widths, document placement,
//! JSON surfaces and the `AccTyped` derive (ADR-0019, wire 11).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, EnumVariant, Field, Reader, SchemaVocab, SchemaVocabs, Spec, TypedCell, Value,
    VocabId, Writer, decode_field, decode_typed_bytes, decode_value_with_spec, encode_typed_bytes,
    encode_value_with_spec, field_span,
};

fn field(name: &str, ty: Spec, optional: bool) -> Field {
    Field {
        name: name.into(),
        ty,
        optional,
    }
}

fn small_enum() -> Spec {
    Spec::Enum {
        variants: vec![
            EnumVariant {
                name: "Unit".into(),
                ty: Spec::Null,
            },
            EnumVariant {
                name: "Value".into(),
                ty: Spec::U32,
            },
        ],
    }
}

fn numbered_enum(count: usize) -> Spec {
    Spec::Enum {
        variants: (0..count)
            .map(|i| EnumVariant {
                name: format!("v{i}"),
                ty: Spec::Null,
            })
            .collect(),
    }
}

#[test]
fn a_schema_with_an_enum_round_trips_with_kind_24() {
    let spec = Spec::Struct {
        fields: vec![
            field("fixed", Spec::U8, false),
            field("kind", small_enum(), false),
            field("maybe", small_enum(), true),
        ],
        open: false,
        children: None,
    };
    let mut w = Writer::new();
    spec.encode(&mut w).unwrap();
    let bytes = w.into_vec();
    assert_eq!(bytes[0], 0x00); // TAG_SCHEMA
    assert_eq!(bytes[1], 23); // struct
    // kind 24 appears as the kind byte of the second field (no optional bit).
    assert!(bytes.windows(2).any(|pair| pair == [24u8, 2]));
    let mut r = Reader::new(&bytes);
    assert_eq!(Spec::decode(&mut r).unwrap(), spec);
    r.finish().unwrap();
    assert_eq!(Spec::from_value(&spec.to_value().unwrap()).unwrap(), spec);
}

#[test]
fn a_root_enum_is_tag_plus_payload_with_no_flags_or_bitmap() {
    let spec = small_enum();
    let unit = Value::Map(vec![("Unit".into(), Value::Null)]);
    assert_eq!(encode_value_with_spec(&spec, &unit, None).unwrap(), vec![0]);
    assert_eq!(decode_value_with_spec(&spec, &[0], None).unwrap(), unit);

    let value = Value::Map(vec![("Value".into(), Value::Uint(7))]);
    assert_eq!(
        encode_value_with_spec(&spec, &value, None).unwrap(),
        vec![1, 0, 0, 0, 7]
    );
    assert_eq!(
        decode_value_with_spec(&spec, &[1, 0, 0, 0, 7], None).unwrap(),
        value
    );

    // Tag >= variant count is refused.
    assert!(decode_value_with_spec(&spec, &[2, 0, 0, 0, 7], None).is_err());
    // A value object must carry exactly one variant key.
    let two = Value::Map(vec![
        ("Unit".into(), Value::Null),
        ("Value".into(), Value::Uint(1)),
    ]);
    assert!(encode_value_with_spec(&spec, &two, None).is_err());
    let unknown = Value::Map(vec![("Nope".into(), Value::Null)]);
    assert!(encode_value_with_spec(&spec, &unknown, None).is_err());
}

#[test]
fn the_tag_width_switches_at_256_variants() {
    let at_256 = numbered_enum(256);
    let last = Value::Map(vec![("v255".into(), Value::Null)]);
    assert_eq!(
        encode_value_with_spec(&at_256, &last, None).unwrap(),
        vec![255]
    );
    assert_eq!(decode_value_with_spec(&at_256, &[255], None).unwrap(), last);

    let at_257 = numbered_enum(257);
    let first = Value::Map(vec![("v0".into(), Value::Null)]);
    let last = Value::Map(vec![("v256".into(), Value::Null)]);
    assert_eq!(
        encode_value_with_spec(&at_257, &first, None).unwrap(),
        vec![0, 0]
    );
    assert_eq!(
        encode_value_with_spec(&at_257, &last, None).unwrap(),
        vec![1, 0]
    );
    assert_eq!(
        decode_value_with_spec(&at_257, &[1, 0], None).unwrap(),
        last
    );
    // 257 (0x0101) is out of range for 257 variants (0..=256).
    assert!(decode_value_with_spec(&at_257, &[1, 1], None).is_err());
}

#[test]
fn field_level_enums_ride_flags_and_the_presence_bitmap() {
    let spec = Spec::Struct {
        fields: vec![
            field("id", Spec::U8, false),
            field("state", small_enum(), false),
            field("extra", small_enum(), true),
        ],
        open: false,
        children: None,
    };

    // Optional enum absent: fixed id, flags = bit1 (variable present), required enum cell.
    let value = Value::Map(vec![
        ("id".into(), Value::Uint(9)),
        (
            "state".into(),
            Value::Map(vec![("Unit".into(), Value::Null)]),
        ),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    // id=9, flags=0b10, state tag=0 (Unit). No bitmap: no optional present.
    assert_eq!(bytes, vec![9, 0b0000_0010, 0]);
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);

    // Optional enum present: flags = bit0 | bit1, bitmap 0b1, then both enum cells.
    let value = Value::Map(vec![
        ("id".into(), Value::Uint(9)),
        (
            "state".into(),
            Value::Map(vec![("Unit".into(), Value::Null)]),
        ),
        (
            "extra".into(),
            Value::Map(vec![("Value".into(), Value::Uint(1))]),
        ),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    assert_eq!(bytes, vec![9, 0b0000_0011, 0b0000_0001, 0, 1, 0, 0, 0, 1]);
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}

#[test]
fn a_struct_without_an_enum_field_keeps_the_degenerate_fixed_layout() {
    let spec = Spec::Struct {
        fields: vec![field("a", Spec::U8, false), field("b", Spec::U16, false)],
        open: false,
        children: None,
    };
    let value = Value::Map(vec![
        ("a".into(), Value::Uint(1)),
        ("b".into(), Value::Uint(258)),
    ]);
    assert_eq!(
        encode_value_with_spec(&spec, &value, None).unwrap(),
        vec![1, 0x01, 0x02]
    );
}

#[test]
fn a_variant_payload_struct_cell_round_trips() {
    let spec = Spec::Enum {
        variants: vec![
            EnumVariant {
                name: "Empty".into(),
                ty: Spec::Null,
            },
            EnumVariant {
                name: "Named".into(),
                ty: Spec::Struct {
                    fields: vec![
                        field("code", Spec::U32, false),
                        field("label", Spec::Str, false),
                    ],
                    open: false,
                    children: None,
                },
            },
        ],
    };
    let value = Value::Map(vec![(
        "Named".into(),
        Value::Map(vec![
            ("code".into(), Value::Uint(7)),
            ("label".into(), Value::Str("hi".into())),
        ]),
    )]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    // tag 1, payload_len 10 (4 code bytes + flags 1 + [len 2][hi] 3 = 8? see below)
    assert_eq!(bytes[0], 1);
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}

#[test]
fn json_text_and_json_schema_handle_enums() {
    let spec = small_enum();
    let text = r#"{"Value": 7}"#;
    let bytes = acc::encode_json_with_spec(&spec, text, None).unwrap();
    assert_eq!(bytes, vec![1, 0, 0, 0, 7]);
    assert_eq!(
        acc::decode_json_with_spec(&spec, &bytes, None).unwrap(),
        r#"{"Value":7}"#
    );

    let unit_bytes = acc::encode_json_with_spec(&spec, r#"{"Unit": null}"#, None).unwrap();
    assert_eq!(unit_bytes, vec![0]);
    assert_eq!(
        acc::decode_json_with_spec(&spec, &unit_bytes, None).unwrap(),
        r#"{"Unit":null}"#
    );

    assert!(acc::encode_json_with_spec(&spec, r#"{"Nope": null}"#, None).is_err());
    assert!(acc::encode_json_with_spec(&spec, r#"{"Unit": null, "Value": 1}"#, None).is_err());
    assert!(spec.to_json_schema().is_err());
}

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
enum Color {
    Red,
    Bright(u32),
    Named { x: u16, label: String },
    Tuple(u8, String),
}

#[derive(Debug, PartialEq, acc_derive::AccTyped)]
struct Painted {
    color: Color,
    maybe: Option<Color>,
}

#[test]
fn the_typed_derive_maps_enum_variants_to_an_enum_spec() {
    let Spec::Enum { variants } = <Color as TypedCell>::typed_spec(&acc::Options::default()) else {
        panic!("expected an enum spec");
    };
    let names: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, vec!["Red", "Bright", "Named", "Tuple"]);
    assert_eq!(variants[0].ty, Spec::Null);
    assert_eq!(variants[1].ty, Spec::Vint(4));
    let Spec::Struct {
        fields,
        open,
        children: _,
    } = &variants[2].ty
    else {
        panic!("named variant must carry a struct payload");
    };
    assert!(!open);
    assert_eq!(
        fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        vec!["x", "label"]
    );
    let Spec::Struct { fields, .. } = &variants[3].ty else {
        panic!("tuple variant must carry a struct payload");
    };
    assert_eq!(
        fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        vec!["f0", "f1"]
    );

    for color in [
        Color::Red,
        Color::Bright(42),
        Color::Named {
            x: 7,
            label: "hi".into(),
        },
        Color::Tuple(3, "tuple".into()),
    ] {
        let bytes = encode_typed_bytes(&color).unwrap();
        assert_eq!(decode_typed_bytes::<Color>(&bytes).unwrap(), color);
    }

    for painted in [
        Painted {
            color: Color::Red,
            maybe: None,
        },
        Painted {
            color: Color::Named {
                x: 1,
                label: "a".into(),
            },
            maybe: Some(Color::Tuple(2, "b".into())),
        },
    ] {
        let bytes = encode_typed_bytes(&painted).unwrap();
        assert_eq!(decode_typed_bytes::<Painted>(&bytes).unwrap(), painted);
    }
}

#[test]
fn an_enum_under_a_schema_vocab_ref_and_random_access_round_trips() {
    let spec = Spec::Struct {
        fields: vec![
            field("head", Spec::U8, false),
            field("left", small_enum(), false),
            field("right", small_enum(), false),
        ],
        open: false,
        children: None,
    };
    let enum_spec = small_enum();
    let mut schemas = SchemaVocabs::new();
    let vocab = SchemaVocab::from_specs(VocabId(1), vec![enum_spec.clone()]).unwrap();
    schemas.insert(vocab);
    let mut w = Writer::new();
    spec.encode_with_schema_vocab(&mut w, &schemas, VocabId(1))
        .unwrap();
    let schema_bytes = w.into_vec();
    // Both enum fields become refs (kind 26 = 0x1a) into the vocabulary.
    assert!(schema_bytes.windows(2).any(|pair| pair == [0x1a, 0x01]));
    let mut r = Reader::new(&schema_bytes);
    assert_eq!(
        Spec::decode_with_schema_vocab(&mut r, &schemas, VocabId(1)).unwrap(),
        spec
    );

    let value = Value::Map(vec![
        ("head".into(), Value::Uint(1)),
        (
            "left".into(),
            Value::Map(vec![("Unit".into(), Value::Null)]),
        ),
        (
            "right".into(),
            Value::Map(vec![("Value".into(), Value::Uint(5))]),
        ),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    let span = field_span(&spec, &bytes, "left").unwrap().unwrap();
    assert_eq!(span.len, 1);
    assert_eq!(
        decode_field(&spec, &bytes, "left", None).unwrap(),
        Some(Value::Map(vec![("Unit".into(), Value::Null)]))
    );
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}
