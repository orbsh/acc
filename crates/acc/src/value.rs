//! acc's native value carrier.
//!
//! The schema-driven codec should not force values through `serde_json::Value`: JSON has no
//! binary type, no signed/unsigned distinction in numbers, and its object wrapper is a display
//! concern. `Value` is the in-memory tree the native codec spends; JSON is a boundary conversion
//! (`TypedRecords` and friends keep their `serde_json` APIs for that boundary).
//!
//! Maps are an insertion-ordered `Vec<(String, Value)>`: the wire order is the caller's order,
//! duplicates are rejected by the encoder, and `Value::PartialEq` compares them as written.

/// A native acc value: the tree `encode_value_with_spec` / `decode_value_with_spec` consume.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// Signed integer: zigzag varint.
    Int(i64),
    /// Unsigned integer: prefix-monotonic varint (ADR-0011).
    Uint(u64),
    /// f64 little-endian.
    Float(f64),
    /// Length varint plus UTF-8 bytes.
    Str(String),
    /// Raw bytes, length-prefixed in the generic layer and fixed/variable in typed cells.
    Bytes(Vec<u8>),
    List(Vec<Value>),
    /// Insertion-ordered object; duplicates are an encode error.
    Map(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Map(pairs) => pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn is_object(&self) -> bool {
        matches!(self, Value::Map(_))
    }
}
