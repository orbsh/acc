//! Transparent `Bytes`, ordered maps, and out-of-band schema rows (acc v2 branch).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, Field, Reader, Spec, TypedRecords, Vocab, Writer, decode_with_spec,
    encode_with_spec,
};
use serde_json::{Map, Value, json};

fn field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: false,
    }
}

#[test]
fn bytes_keep_fixed_width_and_variable_prefix() {
    let spec = Spec::Struct(vec![
        field("fixed", Spec::Bytes(Some(4))),
        field("var", Spec::Bytes(None)),
    ]);
    let value = json!({
        "fixed": "AQIDBA==", // [1, 2, 3, 4]
        "var": "aGVsbG8=",   // b"hello"
    });
    let bytes = encode_with_spec(&spec, &value, None).expect("encode");
    // field order: fixed's 4 raw bytes, then var's length (5) + b"hello".
    assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
    assert_eq!(bytes[4], 5);
    assert_eq!(&bytes[5..], b"hello");
    let back = decode_with_spec(&spec, &bytes, None).expect("decode");
    assert_eq!(back, value);

    // fixed width is checked on encode.
    let bad = json!({"fixed": "AQID", "var": ""});
    assert!(encode_with_spec(&spec, &bad, None).is_err());
}

#[test]
fn schema_carries_bytes_width() {
    let variable = Spec::Bytes(None);
    let mut w = Writer::new();
    variable.encode(&mut w).expect("encode var schema");
    assert_eq!(w.into_vec(), vec![0x00, 11, 0x00]);

    let fixed = Spec::Bytes(Some(4));
    let mut w = Writer::new();
    fixed.encode(&mut w).expect("encode fixed schema");
    assert_eq!(w.into_vec(), vec![0x00, 11, 0x05]);

    let mut r = Reader::new(&[0x00, 11, 0x05]);
    assert_eq!(Spec::decode(&mut r).expect("decode fixed schema"), fixed);
}

#[test]
fn dynamic_values_carry_bytes_with_the_tagged_string_form() {
    let spec = Spec::Struct(vec![field("dyn", Spec::Dynamic)]);
    let value = json!({
        "dyn": {
            "raw": "acc:bytes:3q2+7w==", // ff fe ef
            "text": "hello",
            "nested": {"a": 1}
        }
    });
    let bytes = encode_with_spec(&spec, &value, None).expect("encode");
    let back = decode_with_spec(&spec, &bytes, None).expect("decode");
    assert_eq!(back, value);
}

#[test]
fn maps_keep_insertion_order_on_the_wire() {
    let mut map = Map::new();
    map.insert("z".into(), json!(1));
    map.insert("a".into(), json!(2));
    map.insert("m".into(), json!(3));
    let spec = Spec::Map(Box::new(Spec::Uint));
    let bytes = encode_with_spec(&spec, &Value::Object(map.clone()), None).expect("encode");
    let back = decode_with_spec(&spec, &bytes, None).expect("decode");
    let Value::Object(back_map) = back else {
        panic!("expected map");
    };
    let keys: Vec<&str> = back_map.keys().map(String::as_str).collect();
    assert_eq!(keys, ["z", "a", "m"]);

    // The same bytes encoded again after decode are identical (order survives the round trip).
    assert_eq!(
        encode_with_spec(&spec, &Value::Object(back_map), None).expect("re-encode"),
        bytes
    );
}

#[test]
fn out_of_band_row_uses_map_vocabulary_without_schema_bytes() {
    let spec = Spec::Struct(vec![
        field("id", Spec::Bytes(Some(4))),
        field("body", Spec::Dynamic),
    ]);
    let mut vocab = Vocab::new(acc::VocabId(1));
    let value = json!({
        "id": "AQIDBA==",
        "body": {"name": "x", "nested": {"k": true}}
    });
    let bytes = encode_with_spec(&spec, &value, Some(&mut vocab)).expect("encode");
    // No TAG_SCHEMA in the output: out-of-band schema rows start directly with the row.
    assert_ne!(bytes.first(), Some(&0x00));
    let back = decode_with_spec(&spec, &bytes, Some(&vocab)).expect("decode");
    assert_eq!(back, value);
    let mut w = Writer::new();
    spec.encode(&mut w).expect("schema");
    let framed = acc::encode_frame(
        &TypedRecords {
            schema: spec.clone(),
            rows: vec![value.clone()],
        },
    )
    .expect("frame");
    assert_ne!(bytes, framed);
}
