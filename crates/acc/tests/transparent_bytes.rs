//! Transparent bytes, ordered maps, native `Value` codec, and out-of-band schema rows (v10).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, Field, Reader, Spec, Value, Vocab, VocabId, Writer,
    decode_value_with_spec, decode_with_spec, encode_value_with_spec, encode_with_spec,
};
use serde_json::json;

fn field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: false,
    }
}

fn st(fields: Vec<Field>) -> Spec {
    Spec::Struct {
        fields,
        open: false,
    }
}

fn map(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

#[test]
fn bytes_keep_fixed_width_and_variable_prefix() {
    let spec = st(vec![
        field("fixed", Spec::FixedBytes(4)),
        field("var", Spec::Bytes),
    ]);
    let value = map(vec![
        ("fixed", Value::Bytes(vec![1, 2, 3, 4])),
        ("var", Value::Bytes(b"hello".to_vec())),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).expect("encode");
    // No optionals and no variables? `var` is a variable field -> flags byte follows fixed bytes.
    // fixed's 4 raw bytes, flags 0x02 (variable present, no optional/root variant), then var len 5.
    assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
    assert_eq!(bytes[4], 0x02);
    assert_eq!(bytes[5], 5);
    assert_eq!(&bytes[6..], b"hello");
    let back = decode_value_with_spec(&spec, &bytes, None).expect("decode");
    assert_eq!(back, value);

    let bad = map(vec![
        ("fixed", Value::Bytes(vec![1, 2, 3])),
        ("var", Value::Bytes(Vec::new())),
    ]);
    assert!(encode_value_with_spec(&spec, &bad, None).is_err());
}

#[test]
fn schema_carries_bytes_width_and_kind_ids() {
    let variable = Spec::Bytes;
    let mut w = Writer::new();
    variable.encode(&mut w).expect("encode var schema");
    assert_eq!(w.into_vec(), vec![0x00, 20]);

    let fixed = Spec::FixedBytes(4);
    let mut w = Writer::new();
    fixed.encode(&mut w).expect("encode fixed schema");
    assert_eq!(w.into_vec(), vec![0x00, 12, 0x04]);

    let mut r = Reader::new(&[0x00, 12, 0x04]);
    assert_eq!(Spec::decode(&mut r).expect("decode fixed schema"), fixed);
}

#[test]
fn native_ints_preserve_sign_and_zero() {
    let spec = st(vec![
        field("signed", Spec::I64),
        field("unsigned", Spec::U64),
    ]);
    let value = map(vec![
        ("signed", Value::Int(0)),
        ("unsigned", Value::Uint(0)),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).expect("encode");
    assert_eq!(
        decode_value_with_spec(&spec, &bytes, None).expect("decode"),
        value
    );

    let variant_spec = Spec::Variant;
    for v in [
        Value::Int(0),
        Value::Uint(0),
        Value::Int(-5),
        Value::Uint(5),
    ] {
        let bytes = encode_value_with_spec(&variant_spec, &v, None).expect("encode variant");
        assert_eq!(
            decode_value_with_spec(&variant_spec, &bytes, None).expect("decode variant"),
            v
        );
    }
}

#[test]
fn json_boundary_uses_base64_and_tagged_strings() {
    let spec = st(vec![field("raw", Spec::FixedBytes(4))]);
    let value = json!({"raw": "AQIDBA=="});
    let bytes = encode_with_spec(&spec, &value, None).expect("json encode");
    // fixed required 4 bytes followed by flags 0x00 (flexible? no: no optional/variable/open).
    assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
    assert_eq!(
        decode_with_spec(&spec, &bytes, None).expect("json decode"),
        value
    );

    let variant_spec = st(vec![field("dyn", Spec::Variant)]);
    let value = json!({"dyn": {"raw": "acc:bytes:3q2+7w==", "text": "hello"}});
    let bytes = encode_with_spec(&variant_spec, &value, None).expect("json encode variant");
    assert_eq!(
        decode_with_spec(&variant_spec, &bytes, None).expect("json decode variant"),
        value
    );
}

#[test]
fn maps_keep_insertion_order_on_the_wire() {
    let spec = Spec::Map(Box::new(Spec::U64));
    let value = map(vec![
        ("z", Value::Uint(1)),
        ("a", Value::Uint(2)),
        ("m", Value::Uint(3)),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, None).expect("encode");
    let back = decode_value_with_spec(&spec, &bytes, None).expect("decode");
    let Value::Map(pairs) = &back else {
        panic!("expected map");
    };
    let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["z", "a", "m"]);
    assert_eq!(
        encode_value_with_spec(&spec, &back, None).expect("re-encode"),
        bytes
    );
}

#[test]
fn out_of_band_row_uses_map_vocabulary_without_schema_bytes() {
    let spec = st(vec![
        field("id", Spec::FixedBytes(4)),
        field("body", Spec::Variant),
    ]);
    let mut table = Vocab::new(VocabId(1));
    for name in ["name", "nested", "k"] {
        table.intern(name);
    }
    let mut vocabs = acc::Vocabs::new();
    vocabs.insert(table);
    let value = map(vec![
        ("id", Value::Bytes(vec![1, 2, 3, 4])),
        (
            "body",
            map(vec![
                ("name", Value::Str("x".into())),
                ("nested", map(vec![("k", Value::Bool(true))])),
            ]),
        ),
    ]);
    let bytes = encode_value_with_spec(&spec, &value, vocabs.get(VocabId(1))).expect("encode");
    assert_ne!(bytes.first(), Some(&0x00));
    let back =
        decode_value_with_spec(&spec, &bytes, vocabs.get(VocabId(1))).expect("decode");
    assert_eq!(back, value);
}
