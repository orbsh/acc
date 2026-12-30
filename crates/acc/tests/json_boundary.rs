//! JSON boundary conventions (v10): safe-range numbers, logical wrapper numbers, uuid text,
//! typed bytes prefixes, and transparent variant bytes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Field, Spec, decode_json_with_spec, encode_json_with_spec};
use serde_json::{Value, json};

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
        children: None,
    }
}

fn round_trip(spec: &Spec, value: Value) -> Value {
    let text = serde_json::to_string(&value).expect("json text");
    let bytes = encode_json_with_spec(spec, text.as_str(), None).expect("json encode");
    let out = decode_json_with_spec(spec, &bytes, None).expect("json decode");
    serde_json::from_str(&out).expect("json decode text")
}

#[test]
fn integers_exceed_json_safe_range_are_text_literals() {
    let spec = st(vec![
        field("u", Spec::U64),
        field("i", Spec::I64),
        field("v", Spec::Vint(8)),
    ]);
    let big = json!({
        "u": "18446744073709551615",
        "i": "-9223372036854775808",
        "v": "9007199254740992",
    });
    assert_eq!(round_trip(&spec, big.clone()), big);

    let small = json!({
        "u": 42,
        "i": -7,
        "v": 9007199254740991u64,
    });
    assert_eq!(round_trip(&spec, small.clone()), small);

    // Exactly the f64 safe-integer boundary: 2^53 - 1 is a number, 2^53 is text.
    let boundary = st(vec![field("u", Spec::U64), field("i", Spec::I64)]);
    let out = round_trip(
        &boundary,
        json!({"u": "9007199254740992", "i": "9007199254740992"}),
    );
    assert_eq!(
        out,
        json!({"u": "9007199254740992", "i": "9007199254740992"})
    );
    let out = round_trip(
        &boundary,
        json!({"u": 9007199254740991u64, "i": -9007199254740991i64}),
    );
    assert_eq!(
        out,
        json!({"u": 9007199254740991u64, "i": -9007199254740991i64})
    );
}

#[test]
fn numeric_wrappers_convert_to_their_logical_number_first() {
    let spec = st(vec![
        field("off", Spec::Offset(10_000_000_000_000_000)),
        field("q", Spec::Quant(2)),
        field("qbig", Spec::Quant(2)),
        field("vq16", Spec::Vocab(16)),
        field("vq4", Spec::Vocab(4)),
    ]);
    let value = json!({
        "off": "10000000000000005",
        "q": 123.45,
        "qbig": "12345678901234567.89",
        "vq16": "340282366920938463463374607431768211455",
        "vq4": 7,
    });
    assert_eq!(round_trip(&spec, value.clone()), value);
}

#[test]
fn uuid_uses_hyphenated_text() {
    let spec = st(vec![field("u4", Spec::Uuid4), field("u7", Spec::Uuid7)]);
    let value = json!({
        "u4": "01020304-0506-0708-090a-0b0c0d0e0f10",
        "u7": "01900000-0000-7000-8000-000000000001",
    });
    assert_eq!(round_trip(&spec, value.clone()), value);
    // Input accepts the undashed and uppercase spelling too; output is canonical lowercase.
    let parsed = round_trip(
        &st(vec![field("u", Spec::Uuid4)]),
        json!({"u": "0102030405060708090A0B0C0D0E0F10"}),
    );
    assert_eq!(parsed, json!({"u": "01020304-0506-0708-090a-0b0c0d0e0f10"}));
}

#[test]
fn binary_uses_kind_prefixed_base64_and_variant_bytes_use_acc_prefix() {
    let spec = st(vec![
        field("b", Spec::Bytes),
        field("f", Spec::FixedBytes(4)),
        field("v", Spec::Variant),
    ]);
    let value = json!({
        "b": "bytes:aGVsbG8=",
        "f": "fixed_bytes:AQIDBA==",
        "v": {"raw": "acc:3q2+7w==", "text": "hello"},
    });
    assert_eq!(round_trip(&spec, value.clone()), value);
}

#[test]
fn variant_large_integers_round_trip_through_text_literals() {
    let value = json!({
        "uint": "18446744073709551615",
        "int": "-9223372036854775808",
        "small": 5,
        "small_text": "123",
    });
    assert_eq!(round_trip(&Spec::Variant, value.clone()), value);
}

#[test]
fn quant_text_literal_parses_back_exactly() {
    let spec = st(vec![field("q", Spec::Quant(2))]);
    let value = json!({"q": "-12345678901234567.89"});
    assert_eq!(round_trip(&spec, value.clone()), value);
    let value = json!({"q": 120});
    assert_eq!(round_trip(&spec, value.clone()), value);
}
