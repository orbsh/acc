//! Optional `serde` support for [`crate::Value`] (feature `serde`).
//!
//! The mapping follows the format's JSON-boundary conventions so a serde host (for example a
//! renderer whose JSON frame codec is serde_json) sees exactly what the JSON text converters see:
//! integers outside JSON's exact f64 range are decimal text literals on output and accepted as
//! either form on input; variant bytes are the `acc:<base64>` (or `acc:bytes:<base64>`) spelling;
//! small non-negative integers land as `Int` (the same rule the direct text parser uses).

use std::collections::BTreeSet;
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    JSON_SAFE_INT_MAX, Value, base64_decode, base64_encode, parse_large_int_text,
};

fn int_from_unsigned(u: u64) -> Value {
    // The text parser and the former JSON-tree path both try `i64` first, so small non-negative
    // integers are `Int`; only values beyond `i64::MAX` are `Uint`.
    match i64::try_from(u) {
        Ok(i) => Value::Int(i),
        Err(_) => Value::Uint(u),
    }
}

fn string_value(s: &str) -> Result<Value, String> {
    if let Some(encoded) = s.strip_prefix("acc:") {
        let payload = encoded.strip_prefix("bytes:").unwrap_or(encoded);
        match base64_decode(payload) {
            Ok(bytes) => return Ok(Value::Bytes(bytes)),
            Err(_) if s.starts_with("acc:bytes:") => {
                return Err("acc: invalid base64 bytes payload".to_owned());
            }
            Err(_) => {}
        }
    } else if s.len() >= 16
        && let Some(num) = parse_large_int_text(s)
    {
        return Ok(num);
    }
    Ok(Value::Str(s.to_owned()))
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::Null => serializer.serialize_unit(),
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Int(i) => {
                let wide = i128::from(*i);
                if (-JSON_SAFE_INT_MAX..=JSON_SAFE_INT_MAX).contains(&wide) {
                    serializer.serialize_i64(*i)
                } else {
                    serializer.serialize_str(&i.to_string())
                }
            }
            Value::Uint(u) => {
                if u128::from(*u) <= JSON_SAFE_INT_MAX as u128 {
                    serializer.serialize_u64(*u)
                } else {
                    serializer.serialize_str(&u.to_string())
                }
            }
            Value::Float(f) => {
                if !f.is_finite() {
                    return Err(serde::ser::Error::custom("variant: non-finite float"));
                }
                serializer.serialize_f64(*f)
            }
            Value::Str(s) => serializer.serialize_str(s),
            Value::Bytes(bytes) => {
                serializer.serialize_str(&format!("acc:{}", base64_encode(bytes)))
            }
            Value::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Value::Map(pairs) => {
                let mut seen = BTreeSet::new();
                for (k, _) in pairs {
                    if !seen.insert(k.as_str()) {
                        return Err(serde::ser::Error::custom(format!(
                            "variant: duplicate map key {k:?}"
                        )));
                    }
                }
                let mut map = serializer.serialize_map(Some(pairs.len()))?;
                for (k, v) in pairs {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any acc value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Int(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(int_from_unsigned(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        if !v.is_finite() {
            return Err(E::custom("variant: non-finite float"));
        }
        Ok(Value::Float(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        string_value(v).map_err(E::custom)
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        match string_value(&v).map_err(E::custom)? {
            Value::Str(_) => Ok(Value::Str(v)),
            other => Ok(other),
        }
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element::<Value>()? {
            items.push(item);
        }
        Ok(Value::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut pairs: Vec<(String, Value)> =
            Vec::with_capacity(map.size_hint().unwrap_or(0).min(4096));
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                return Err(de::Error::custom(format!(
                    "variant: duplicate map key {key:?}"
                )));
            }
            let value = map.next_value::<Value>()?;
            pairs.push((key, value));
        }
        Ok(Value::Map(pairs))
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor)
    }
}
