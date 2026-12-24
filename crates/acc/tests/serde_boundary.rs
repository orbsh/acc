//! The optional `serde` feature: `acc::Value` through serde_json under the JSON-boundary
//! conventions (variant bytes as `acc:<base64>`, integers beyond the safe range as decimal text).
#![cfg(feature = "serde")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::Value;
use serde_json::json;

fn round_trip(value: &Value) -> Value {
    let text = serde_json::to_string(value).expect("serialize");
    serde_json::from_str(&text).expect("deserialize")
}

#[test]
fn scalars_and_containers_round_trip() {
    let value = Value::Map(vec![
        ("null".into(), Value::Null),
        ("bool".into(), Value::Bool(true)),
        ("int".into(), Value::Int(-7)),
        ("uint".into(), Value::Uint(u64::MAX)),
        ("float".into(), Value::Float(1.5)),
        ("str".into(), Value::Str("hé".into())),
        (
            "list".into(),
            Value::List(vec![Value::Int(1), Value::Str("x".into())]),
        ),
    ]);
    assert_eq!(round_trip(&value), value);
}

#[test]
fn boundary_conventions_apply_on_both_sides() {
    // Bytes are `acc:<base64>` in JSON text and come back as bytes.
    let bytes = Value::Bytes(vec![1, 2, 3]);
    assert_eq!(
        serde_json::to_string(&bytes).unwrap(),
        r#""acc:AQID""#
    );
    assert_eq!(round_trip(&bytes), bytes);
    assert_eq!(
        serde_json::from_str::<Value>(r#""acc:bytes:AQID""#).unwrap(),
        bytes
    );
    // A malformed `acc:bytes:` payload is an error; a malformed shorthand stays a string.
    assert!(serde_json::from_str::<Value>(r#""acc:bytes:!!""#).is_err());
    assert_eq!(
        serde_json::from_str::<Value>(r#""acc:!""#).unwrap(),
        Value::Str("acc:!".into())
    );

    // Large integers are decimal text literals in both directions.
    assert_eq!(
        serde_json::to_string(&Value::Uint(u64::MAX)).unwrap(),
        r#""18446744073709551615""#
    );
    assert_eq!(
        serde_json::from_str::<Value>(r#""18446744073709551615""#).unwrap(),
        Value::Uint(u64::MAX)
    );
    assert_eq!(
        serde_json::from_str::<Value>("9007199254740992").unwrap(),
        Value::Int(9007199254740992)
    );
    // Integers inside the safe range stay JSON numbers.
    assert_eq!(
        serde_json::to_string(&Value::Int(9007199254740991)).unwrap(),
        "9007199254740991"
    );
    // A plain JSON literal parses to the same value the text converters see: small
    // non-negative integers are `Int`, because JSON numbers do not name a signedness.
    assert_eq!(
        serde_json::from_value::<Value>(json!({"a": 1})).unwrap(),
        Value::Map(vec![("a".into(), Value::Int(1))])
    );
    assert_eq!(round_trip(&Value::Uint(42)), Value::Int(42));
}

#[test]
fn duplicate_keys_and_non_finite_floats_are_refused() {
    assert!(serde_json::from_str::<Value>(r#"{"a":1,"a":2}"#).is_err());
    assert!(serde_json::to_string(&Value::Float(f64::NAN)).is_err());
    let dup = Value::Map(vec![
        ("a".into(), Value::Int(1)),
        ("a".into(), Value::Int(2)),
    ]);
    assert!(serde_json::to_string(&dup).is_err());
}
