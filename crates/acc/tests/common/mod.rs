//! Helpers shared by the integration tests: JSON text <-> native `acc::Value` through the
//! JSON-boundary conventions the format defines.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use acc::{Spec, Value};

/// Parse JSON text into a native `acc::Value` (variant boundary conventions: `acc:` bytes,
/// large integers as decimal text literals).
pub fn parse(text: &str) -> Value {
    let bytes = acc::encode_value_json(text).expect("encode json text");
    acc::decode_value_bytes(&bytes).expect("decode value")
}

/// Convert a `serde_json::Value` literal fixture into an `acc::Value` through its JSON text,
/// preserving key order.
pub fn to_acc(value: serde_json::Value) -> Value {
    parse(&serde_json::to_string(&value).expect("json text"))
}

/// Parse JSON text under `spec` into the native value the typed codec produces (bytes as
/// `bytes:`/`fixed_bytes:`, hyphenated uuids, quant decimals).
pub fn parse_with(spec: &Spec, text: &str) -> Value {
    let bytes = acc::encode_json_with_spec(spec, text, None).expect("encode json text");
    acc::decode_value_with_spec(spec, &bytes, None).expect("decode value")
}

/// Render a native value as JSON text through the variant boundary.
pub fn text(value: &Value) -> String {
    let bytes = acc::encode_value_bytes(value).expect("encode value");
    acc::decode_value_json(&bytes).expect("decode json text")
}

/// Compare a native value with a `serde_json` literal fixture as JSON text (key order ignored).
pub fn assert_json(value: &Value, expected: serde_json::Value) {
    let actual: serde_json::Value =
        serde_json::from_str(&text(value)).expect("parse rendered text");
    assert_eq!(actual, expected);
}
