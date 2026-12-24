//! acc's native value carrier.
//!
//! The schema-driven codec should not force values through a JSON tree: JSON has no binary type,
//! no signed/unsigned distinction in numbers, and its object wrapper is a display concern.
//! `Value` is the in-memory tree both codecs spend; JSON is a boundary conversion (the text
//! converters in `json_text`, and the optional `serde` feature).
//!
//! Maps are an insertion-ordered `Vec<(String, Value)>`: the wire order is the caller's order,
//! duplicate keys are rejected by the encoder, and `Value::PartialEq` compares them as written.

/// A native acc value: the tree the schema-driven and generic codecs consume.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// Signed integer; fixed schema kinds and `quant`/`offset` use it natively, and the variant
    /// layer writes it as a ZigZag vint.
    Int(i64),
    /// Unsigned integer; fixed unsigned kinds, `vint<W>` and `vocab<W>` use it natively, and the
    /// variant layer writes it as a plain vint.
    Uint(u64),
    /// IEEE 754 f64 (big-endian on the wire).
    Float(f64),
    /// UTF-8 string (length-delimited in the variant layer and str cells).
    Str(String),
    /// Raw bytes (fixed or variable schema cells; variant payload).
    Bytes(Vec<u8>),
    List(Vec<Value>),
    /// Insertion-ordered object; duplicates are an encode error.
    Map(Vec<(String, Value)>),
}

/// The empty value of a container default is `Null`, so `Default` needs no choice at call sites.
impl Default for Value {
    fn default() -> Self {
        Value::Null
    }
}

impl Value {
    /// The member named `name` of a map value, first hit.
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Map(pairs) => pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The member named `name` of a map value, first hit (mutable).
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        match self {
            Value::Map(pairs) => pairs
                .iter_mut()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn is_object(&self) -> bool {
        matches!(self, Value::Map(_))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// A signed integer view: `Int`, or a `Uint` that fits in `i64` (the JSON number reading
    /// rule the format's JSON boundary uses).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Uint(u) => i64::try_from(*u).ok(),
            _ => None,
        }
    }

    /// An unsigned integer view: `Uint`, or a non-negative `Int`.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Uint(u) => Some(*u),
            Value::Int(i) => u64::try_from(*i).ok(),
            _ => None,
        }
    }

    /// A finite float view: `Float`, or either integer kind widened.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(f) => f.is_finite().then_some(*f),
            Value::Int(i) => Some(*i as f64),
            Value::Uint(u) => Some(*u as f64),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Map(pairs) => Some(pairs),
            _ => None,
        }
    }
}
