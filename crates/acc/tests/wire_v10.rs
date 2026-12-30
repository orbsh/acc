//! v10 wire-format examples and the ADR-0014 type kinds (docs/internals/wire-format.md).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, Field, Reader, Spec, Value, Vocab, VocabId, Writer, decode_value_with_spec,
    encode_value_with_spec,
};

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

fn map(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn schema_bytes(spec: &Spec) -> Vec<u8> {
    let mut w = Writer::new();
    spec.encode(&mut w).expect("encode schema");
    w.into_vec()
}

#[test]
fn variant_examples_match_the_wire_reference() {
    // {"a": 1}: map head 0x59 = payload_len 5 << 4 | Map(9).
    let bytes = acc::encode_value_bytes(&map(vec![("a", Value::Int(1))])).expect("encode");
    assert_eq!(bytes, vec![0x59, 0x00, 0x01, 0x61, 0x12, 0x02]);

    // Int -1 zigzags to 1: head 0x12 (len 1, Int 2), payload 0x01.
    let bytes = encode_value_with_spec(&Spec::Variant, &Value::Int(-1), None).expect("encode");
    assert_eq!(bytes, vec![0x12, 0x01]);
    // Uint 5: head 0x11 (len 1, UInt 1), payload 0x05.
    let bytes = encode_value_with_spec(&Spec::Variant, &Value::Uint(5), None).expect("encode");
    assert_eq!(bytes, vec![0x11, 0x05]);
    // Bool true: head 0x14 (len 1, Bool 4), payload 01; Null: head 0x05.
    assert_eq!(
        encode_value_with_spec(&Spec::Variant, &Value::Bool(true), None).unwrap(),
        vec![0x14, 0x01]
    );
    assert_eq!(
        encode_value_with_spec(&Spec::Variant, &Value::Null, None).unwrap(),
        vec![0x05]
    );
    // String "hello": head 0x56 (len 5, Str 6) + raw UTF-8, no inner length.
    let bytes = encode_value_with_spec(&Spec::Variant, &Value::Str("hello".into()), None).unwrap();
    assert_eq!(bytes, vec![0x56, b'h', b'e', b'l', b'l', b'o']);
    // 15-byte string escapes: head 0xF6, then vint len 15, then raw bytes.
    let s = "x".repeat(15);
    let bytes = encode_value_with_spec(&Spec::Variant, &Value::Str(s), None).unwrap();
    assert_eq!(bytes[0], 0xf6);
    assert_eq!(bytes[1], 15);
    assert_eq!(bytes.len(), 17);
    // F64 1.0: head 0x83 (len 8, F64 3) + IEEE big-endian bytes.
    let bytes = encode_value_with_spec(&Spec::Variant, &Value::Float(1.0), None).unwrap();
    assert_eq!(
        bytes,
        vec![0x83, 0x3f, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
    );
}

#[test]
fn variant_array_has_no_count_and_skips_unknown_nibbles() {
    let value = Value::List(vec![Value::Uint(1), Value::Null]);
    let bytes = encode_value_with_spec(&Spec::Variant, &value, None).unwrap();
    // payload: 11 01 (Uint 1), 05 (Null) -> len 3, head 0x38 (Array 8)
    assert_eq!(bytes, vec![0x38, 0x11, 0x01, 0x05]);
    let back = decode_value_with_spec(&Spec::Variant, &bytes, None).unwrap();
    assert_eq!(back, value);
    // Unknown type nibble is refused by whole-value decode.
    let bad = [0x1a, 0x00];
    assert!(decode_value_with_spec(&Spec::Variant, &bad, None).is_err());
}

#[test]
fn map_keys_are_per_entry_inline_or_vocab_id() {
    let mut vocabs = acc::Vocabs::new();
    vocabs.insert(Vocab::from_names(VocabId(1), ["a"]).expect("vocab"));
    let value = map(vec![("a", Value::Int(1)), ("b", Value::Int(2))]);
    let bytes = acc::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(1)).unwrap();
    // The key "a" is id 1; "b" is inline: 0x00 len 1 'b'.
    assert!(!bytes.windows(1).any(|w| w == b"a"));
    assert!(bytes.windows(3).any(|w| w == [0x00, 0x01, b'b']));
    assert_eq!(
        acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(1)).unwrap(),
        value
    );
    assert!(acc::decode_value_bytes(&bytes).is_err());
}

#[test]
fn schema_and_document_examples_match_the_wire_reference() {
    let spec = Spec::Struct {
        fields: vec![field("a", Spec::U32), opt_field("b", Spec::Str)],
        open: true,
        children: None,
    };
    assert_eq!(
        schema_bytes(&spec),
        vec![0x00, 0x17, 0x02, 0x01, 0x01, b'a', 0x04, 0x01, b'b', 0x93]
    );

    let value = map(vec![("a", Value::Uint(1)), ("b", Value::Str("x".into()))]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    // fixed u32 1 | flags 0x03 (optional present, variable non-empty) | bitmap 0x01 |
    // variable cell b: len 1 + "x".
    assert_eq!(bytes, vec![0x00, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, b'x']);

    // Hand-written document with flags 0x07 and a root variant Null (0x05) decodes cleanly.
    let wire = [0x00, 0x00, 0x00, 0x01, 0x07, 0x01, 0x05, 0x01, b'x'];
    assert_eq!(decode_value_with_spec(&spec, &wire, None).unwrap(), value);

    // b absent and open half absent: flags 0x00, no bitmap.
    let value = map(vec![("a", Value::Uint(1))]);
    assert_eq!(
        encode_value_with_spec(&spec, &value, None).unwrap(),
        vec![0x00, 0x00, 0x00, 0x01, 0x00]
    );
}

#[test]
fn open_root_half_round_trips_through_the_variant_map() {
    let spec = Spec::Struct {
        fields: vec![field("a", Spec::U32)],
        open: true,
        children: None,
    };
    let value = map(vec![("a", Value::Uint(1)), ("x", Value::Str("y".into()))]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    // fixed 1 | flags 0x04 (root variant present) | variant map {"x":"y"}:
    // 0x59 00 01 78 16 79.
    assert_eq!(
        bytes,
        vec![
            0x00, 0x00, 0x00, 0x01, 0x04, 0x59, 0x00, 0x01, b'x', 0x16, b'y'
        ]
    );
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}

#[test]
fn typed_list_and_map_cells_match_the_wire_reference() {
    let list = Spec::List(Box::new(Spec::U32));
    let value = Value::List(vec![Value::Uint(1), Value::Uint(2)]);
    let bytes = encode_value_with_spec(&list, &value, None).unwrap();
    assert_eq!(
        bytes,
        vec![0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02]
    );
    assert_eq!(decode_value_with_spec(&list, &bytes, None).unwrap(), value);

    let map_spec = Spec::Map(Box::new(Spec::U32));
    let value = map(vec![("k", Value::Uint(1))]);
    let bytes = encode_value_with_spec(&map_spec, &value, None).unwrap();
    assert_eq!(bytes, vec![0x07, 0x00, 0x01, b'k', 0x00, 0x00, 0x00, 0x01]);
    assert_eq!(
        decode_value_with_spec(&map_spec, &bytes, None).unwrap(),
        value
    );
}

#[test]
fn fixed_width_cells_are_big_endian_and_wrappers_round_trip() {
    let spec = Spec::Struct {
        fields: vec![
            field("u16", Spec::U16),
            field("i16", Spec::I16),
            field("f32", Spec::F32),
            field("f64", Spec::F64),
            field("off", Spec::Offset(100)),
            field("q", Spec::Quant(2)),
            field("v", Spec::Vocab(2)),
            field("b", Spec::FixedBytes(2)),
            field("u", Spec::Uuid4),
        ],
        open: false,
        children: None,
    };
    let uuid = vec![7u8; 16];
    let value = map(vec![
        ("u16", Value::Uint(0x0102)),
        ("i16", Value::Int(-2)),
        ("f32", Value::Float(1.0)),
        ("f64", Value::Float(1.0)),
        ("off", Value::Int(105)),
        ("q", Value::Int(-2)),
        ("v", Value::Uint(0x0102)),
        ("b", Value::Bytes(vec![0xaa, 0xbb])),
        ("u", Value::Bytes(uuid.clone())),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    // no optional/variable/open fields: no flags byte; fixed cells follow each other.
    assert_eq!(&bytes[..4], &[0x01, 0x02, 0xff, 0xfe]);
    assert_eq!(&bytes[4..8], &[0x3f, 0x80, 0x00, 0x00]);
    assert_eq!(
        &bytes[8..16],
        &[0x3f, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(&bytes[16..20], &[0x00, 0x00, 0x00, 0x05]);
    assert_eq!(
        &bytes[20..28],
        &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe]
    );
    assert_eq!(&bytes[28..30], &[0x01, 0x02]);
    assert_eq!(&bytes[30..32], &[0xaa, 0xbb]);
    assert_eq!(&bytes[32..48], &uuid[..]);
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}

#[test]
fn schema_kinds_round_trip_every_v10_kind() {
    let specs = [
        Spec::Null,
        Spec::Bool,
        Spec::U8,
        Spec::U16,
        Spec::U32,
        Spec::U64,
        Spec::I8,
        Spec::I16,
        Spec::I32,
        Spec::I64,
        Spec::F32,
        Spec::F64,
        Spec::FixedBytes(7),
        Spec::Uuid4,
        Spec::Uuid7,
        Spec::Vocab(4),
        Spec::Quant(3),
        Spec::Offset(-50),
        Spec::Vint(4),
        Spec::Str,
        Spec::Bytes,
        Spec::List(Box::new(Spec::U16)),
        Spec::Map(Box::new(Spec::Str)),
        Spec::Struct {
            fields: vec![field("x", Spec::Variant)],
            open: true,
            children: None,
        },
        Spec::Variant,
    ];
    for spec in specs {
        let bytes = schema_bytes(&spec);
        assert_eq!(bytes[0], 0x00);
        let mut r = Reader::new(&bytes);
        let back = Spec::decode(&mut r).expect("decode schema");
        r.finish().expect("exact schema");
        assert_eq!(back, spec);
    }
}

#[test]
fn vint_schema_cell_round_trips_and_bounds_the_width() {
    let spec = Spec::Struct {
        fields: vec![field("v", Spec::Vint(2))],
        open: false,
        children: None,
    };
    let value = map(vec![("v", Value::Uint(300))]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    assert_eq!(bytes, vec![0x02, 0x81, 0x2c]);
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
    let too_big = map(vec![("v", Value::Uint(70000))]);
    assert!(encode_value_with_spec(&spec, &too_big, None).is_err());
}

#[test]
fn null_and_empty_struct_rules_are_enforced() {
    let empty = Spec::Struct {
        fields: vec![],
        open: false,
        children: None,
    };
    assert!(schema_bytes_with_validation(&empty).is_err());
    // list<null> has no per-element width to count elements.
    let bad = Spec::List(Box::new(Spec::Null));
    assert!(schema_bytes_with_validation(&bad).is_err());
}

fn schema_bytes_with_validation(spec: &Spec) -> Result<Vec<u8>, acc::Error> {
    let mut w = Writer::new();
    spec.encode(&mut w)?;
    Ok(w.into_vec())
}

#[test]
fn json_boundary_round_trips_wrappers() {
    let spec = Spec::Struct {
        fields: vec![
            field("s", Spec::Str),
            field("v", Spec::Variant),
            field("b", Spec::FixedBytes(2)),
        ],
        open: false,
        children: None,
    };
    let value = map(vec![
        ("s", Value::Str("hi".into())),
        (
            "v",
            map(vec![(
                "k",
                Value::List(vec![Value::Int(1), Value::Bool(true)]),
            )]),
        ),
        ("b", Value::Bytes(vec![0xaa, 0xbb])),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).unwrap();
    assert_eq!(decode_value_with_spec(&spec, &bytes, None).unwrap(), value);
}
