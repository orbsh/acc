//! JSON Schema interchange for `Spec` (ADR-0004), over the ADR-0014 schema kinds.
//! JSON Schema remains an interchange subset, never the wire schema; unsupported keywords are
//! refused instead of dropped.

use serde_json::{Map, Value};

use super::{Error, Field, MAX_DEPTH, Spec};
use crate::typed::check_fields;

const ANNOTATIONS: &[&str] = &[
    "$schema",
    "$id",
    "$comment",
    "title",
    "description",
    "examples",
    "default",
    "readOnly",
    "writeOnly",
    "deprecated",
    "format",
];

fn unsupported(key: &str) -> Error {
    Error::Value(format!(
        "json schema: unsupported keyword {key:?} (acc schemas are structural)"
    ))
}

impl Spec {
    pub fn to_json_schema(&self) -> Result<Value, Error> {
        schema_of(self, 1)
    }

    pub fn from_json_schema(schema: &Value) -> Result<Spec, Error> {
        spec_from_schema(schema, 1)
    }
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in entries {
        map.insert(k.to_string(), v);
    }
    Value::Object(map)
}

fn schema_of(spec: &Spec, depth: usize) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "json schema: nesting exceeds {MAX_DEPTH}"
        )));
    }
    Ok(match spec {
        Spec::Null => object(vec![("type", Value::String("null".into()))]),
        Spec::Bool => object(vec![("type", Value::String("boolean".into()))]),
        Spec::U8 | Spec::U16 | Spec::U32 => object(vec![
            ("type", Value::String("integer".into())),
            (
                "x-acc-kind",
                Value::String(format!("{spec:?}").to_lowercase()),
            ),
        ]),
        Spec::U64 => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("uint".into())),
        ]),
        Spec::I8 | Spec::I16 | Spec::I32 => object(vec![
            ("type", Value::String("integer".into())),
            (
                "x-acc-kind",
                Value::String(format!("{spec:?}").to_lowercase()),
            ),
        ]),
        Spec::I64 => object(vec![("type", Value::String("integer".into()))]),
        Spec::F32 => object(vec![
            ("type", Value::String("number".into())),
            ("x-acc-kind", Value::String("f32".into())),
        ]),
        Spec::F64 => object(vec![("type", Value::String("number".into()))]),
        Spec::FixedBytes(n) => object(vec![
            ("type", Value::String("string".into())),
            ("x-acc-kind", Value::String("bytes".into())),
            ("x-acc-len", Value::Number((*n as u64).into())),
        ]),
        Spec::Bytes => object(vec![
            ("type", Value::String("string".into())),
            ("x-acc-kind", Value::String("bytes".into())),
        ]),
        Spec::Uuid4 => object(vec![
            ("type", Value::String("string".into())),
            ("x-acc-kind", Value::String("uuid4".into())),
        ]),
        Spec::Uuid7 => object(vec![
            ("type", Value::String("string".into())),
            ("x-acc-kind", Value::String("uuid7".into())),
        ]),
        Spec::Vocab(w) => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("vocab".into())),
            ("x-acc-len", Value::Number((*w as u64).into())),
        ]),
        Spec::Quant(p) => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("quant".into())),
            ("x-acc-len", Value::Number((*p as u64).into())),
        ]),
        Spec::Offset(base) => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("offset".into())),
            ("x-acc-base", Value::Number((*base).into())),
        ]),
        Spec::Vint(w) => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("vint".into())),
            ("x-acc-len", Value::Number((*w as u64).into())),
        ]),
        Spec::Str => object(vec![("type", Value::String("string".into()))]),
        Spec::Variant => Value::Bool(true),
        Spec::List(inner) => object(vec![
            ("type", Value::String("array".into())),
            ("items", schema_of(inner, depth + 1)?),
        ]),
        Spec::Map(inner) => object(vec![
            ("type", Value::String("object".into())),
            ("additionalProperties", schema_of(inner, depth + 1)?),
        ]),
        Spec::Struct { fields, open } => {
            if *open {
                return Err(Error::Value(
                    "json schema: an open struct (root variant half) has no closed JSON Schema form"
                        .into(),
                ));
            }
            check_fields(fields)?;
            let mut props = Map::new();
            let mut order = Vec::with_capacity(fields.len());
            let mut required = Vec::new();
            for f in fields {
                props.insert(f.name.clone(), schema_of(&f.ty, depth + 1)?);
                order.push(Value::String(f.name.clone()));
                if !f.optional {
                    required.push(Value::String(f.name.clone()));
                }
            }
            object(vec![
                ("type", Value::String("object".into())),
                ("properties", Value::Object(props)),
                ("required", Value::Array(required)),
                ("additionalProperties", Value::Bool(false)),
                ("x-acc-order", Value::Array(order)),
            ])
        }
    })
}

fn spec_from_schema(schema: &Value, depth: usize) -> Result<Spec, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "json schema: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match schema {
        Value::Bool(true) => Ok(Spec::Variant),
        Value::Bool(false) => Err(Error::Value(
            "json schema: the false schema (accepts nothing) has no acc type".into(),
        )),
        Value::Object(map) => spec_from_object(map, depth),
        _ => Err(Error::Value(
            "json schema: a schema is an object or a boolean".into(),
        )),
    }
}

fn is_structural(key: &str) -> bool {
    matches!(
        key,
        "properties"
            | "required"
            | "additionalProperties"
            | "items"
            | "x-acc-order"
            | "x-acc-kind"
            | "x-acc-len"
            | "x-acc-base"
    )
}

fn check_keys(map: &Map<String, Value>, structural: &[&str]) -> Result<(), Error> {
    for k in map.keys() {
        if is_structural(k) && !structural.contains(&k.as_str()) {
            return Err(Error::Value(format!(
                "json schema: keyword {k:?} is not valid for this type"
            )));
        }
    }
    Ok(())
}

fn check_allowed_keys(map: &Map<String, Value>) -> Result<(), Error> {
    for k in map.keys() {
        if ANNOTATIONS.contains(&k.as_str()) {
            continue;
        }
        if !matches!(
            k.as_str(),
            "type"
                | "properties"
                | "required"
                | "additionalProperties"
                | "items"
                | "x-acc-order"
                | "x-acc-kind"
                | "x-acc-len"
                | "x-acc-base"
        ) {
            return Err(unsupported(k));
        }
    }
    Ok(())
}

fn unsigned_param(map: &Map<String, Value>, key: &str) -> Result<Option<u8>, Error> {
    match map.get(key) {
        None => Ok(None),
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| Error::Value(format!("json schema: {key} must be unsigned")))?;
            Ok(Some(u8::try_from(n).map_err(|_| {
                Error::Value(format!("json schema: {key} overflows u8"))
            })?))
        }
    }
}

fn spec_from_object(map: &Map<String, Value>, depth: usize) -> Result<Spec, Error> {
    check_allowed_keys(map)?;
    let Some(ty) = map.get("type") else {
        if map.keys().all(|k| ANNOTATIONS.contains(&k.as_str())) {
            return Ok(Spec::Variant);
        }
        return Err(Error::Value(
            "json schema: an object schema needs a \"type\"".into(),
        ));
    };
    let Value::String(ty) = ty else {
        return Err(Error::Value(
            "json schema: \"type\" must be a string (union types are unsupported)".into(),
        ));
    };
    match ty.as_str() {
        "null" => {
            check_keys(map, &[])?;
            Ok(Spec::Null)
        }
        "boolean" => {
            check_keys(map, &[])?;
            Ok(Spec::Bool)
        }
        "integer" => {
            check_keys(map, &["x-acc-kind", "x-acc-len", "x-acc-base"])?;
            match map.get("x-acc-kind").and_then(Value::as_str) {
                None | Some("int") | Some("i64") => Ok(Spec::I64),
                Some("uint") | Some("u64") => Ok(Spec::U64),
                Some("u8") => Ok(Spec::U8),
                Some("u16") => Ok(Spec::U16),
                Some("u32") => Ok(Spec::U32),
                Some("i8") => Ok(Spec::I8),
                Some("i16") => Ok(Spec::I16),
                Some("i32") => Ok(Spec::I32),
                Some("vocab") => Ok(Spec::Vocab(unsigned_param(map, "x-acc-len")?.unwrap_or(2))),
                Some("quant") => Ok(Spec::Quant(unsigned_param(map, "x-acc-len")?.unwrap_or(0))),
                Some("vint") => Ok(Spec::Vint(unsigned_param(map, "x-acc-len")?.unwrap_or(8))),
                Some("offset") => {
                    let base = map
                        .get("x-acc-base")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| {
                            Error::Value("json schema: offset needs an integer x-acc-base".into())
                        })?;
                    Ok(Spec::Offset(base))
                }
                Some(other) => Err(Error::Value(format!(
                    "json schema: unknown x-acc-kind {other:?}"
                ))),
            }
        }
        "number" => {
            check_keys(map, &["x-acc-kind"])?;
            match map.get("x-acc-kind").and_then(Value::as_str) {
                Some("f32") => Ok(Spec::F32),
                None | Some("f64") => Ok(Spec::F64),
                Some(other) => Err(Error::Value(format!(
                    "json schema: unknown x-acc-kind {other:?}"
                ))),
            }
        }
        "string" => {
            check_keys(map, &["x-acc-kind", "x-acc-len"])?;
            match map.get("x-acc-kind").and_then(Value::as_str) {
                None | Some("str") => {
                    if map.contains_key("x-acc-len") {
                        return Err(Error::Value(
                            "json schema: x-acc-len is only valid with bytes".into(),
                        ));
                    }
                    Ok(Spec::Str)
                }
                Some("bytes") => {
                    let width = match map.get("x-acc-len") {
                        None => None,
                        Some(v) => {
                            let n = v.as_u64().ok_or_else(|| {
                                Error::Value("json schema: x-acc-len must be unsigned".into())
                            })?;
                            Some(usize::try_from(n).map_err(|_| {
                                Error::Value("json schema: x-acc-len overflows usize".into())
                            })?)
                        }
                    };
                    Ok(match width {
                        None => Spec::Bytes,
                        Some(n) => Spec::FixedBytes(n),
                    })
                }
                Some("uuid4") => Ok(Spec::Uuid4),
                Some("uuid7") => Ok(Spec::Uuid7),
                Some(other) => Err(Error::Value(format!(
                    "json schema: unknown x-acc-kind {other:?}"
                ))),
            }
        }
        "array" => {
            check_keys(map, &["items"])?;
            let items = map.get("items").ok_or_else(|| {
                Error::Value("json schema: an array schema needs \"items\"".into())
            })?;
            if items.is_array() {
                return Err(Error::Value(
                    "json schema: tuple items (prefixItems) are unsupported".into(),
                ));
            }
            Ok(Spec::List(Box::new(spec_from_schema(items, depth + 1)?)))
        }
        "object" => spec_from_object_schema(map, depth),
        other => Err(Error::Value(format!("json schema: unknown type {other:?}"))),
    }
}

fn spec_from_object_schema(map: &Map<String, Value>, depth: usize) -> Result<Spec, Error> {
    if map.contains_key("properties") {
        check_keys(
            map,
            &[
                "properties",
                "required",
                "additionalProperties",
                "x-acc-order",
            ],
        )?;
        if let Some(ap) = map.get("additionalProperties")
            && !matches!(ap, Value::Bool(false))
        {
            return Err(Error::Value(
                "json schema: an open object (additionalProperties not false) has no acc type"
                    .into(),
            ));
        }
        let props = map
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::Value("json schema: \"properties\" must be an object".into()))?;
        let mut required = Vec::new();
        if let Some(req) = map.get("required") {
            let arr = req
                .as_array()
                .ok_or_else(|| Error::Value("json schema: \"required\" must be an array".into()))?;
            for item in arr {
                let name = item.as_str().ok_or_else(|| {
                    Error::Value("json schema: \"required\" entries must be strings".into())
                })?;
                if !props.contains_key(name) {
                    return Err(Error::Value(format!(
                        "json schema: required field {name:?} is not in properties"
                    )));
                }
                if required.iter().any(|r: &String| r == name) {
                    return Err(Error::Value(format!(
                        "json schema: duplicate required field {name:?}"
                    )));
                }
                required.push(name.to_string());
            }
        }
        let order: Vec<String> = match map.get("x-acc-order") {
            Some(v) => {
                let arr = v.as_array().ok_or_else(|| {
                    Error::Value("json schema: \"x-acc-order\" must be an array".into())
                })?;
                let mut names = Vec::with_capacity(arr.len());
                for item in arr {
                    let name = item.as_str().ok_or_else(|| {
                        Error::Value("json schema: \"x-acc-order\" entries must be strings".into())
                    })?;
                    if names.iter().any(|n: &String| n == name) {
                        return Err(Error::Value(format!(
                            "json schema: duplicate x-acc-order entry {name:?}"
                        )));
                    }
                    if !props.contains_key(name) {
                        return Err(Error::Value(format!(
                            "json schema: x-acc-order names unknown field {name:?}"
                        )));
                    }
                    names.push(name.to_string());
                }
                if names.len() != props.len() {
                    return Err(Error::Value(
                        "json schema: x-acc-order must name every property once".into(),
                    ));
                }
                names
            }
            None => props.keys().cloned().collect(),
        };
        let mut fields = Vec::with_capacity(order.len());
        for name in order {
            let prop = props
                .get(&name)
                .ok_or_else(|| Error::Value(format!("json schema: unknown field {name:?}")))?;
            let ty = spec_from_schema(prop, depth + 1)?;
            fields.push(Field {
                optional: !required.contains(&name),
                name,
                ty,
            });
        }
        check_fields(&fields)?;
        if fields.is_empty() {
            return Err(Error::Value(
                "json schema: an empty struct has no acc type; use true/variant".into(),
            ));
        }
        return Ok(Spec::Struct {
            fields,
            open: false,
        });
    }
    check_keys(map, &["additionalProperties"])?;
    if let Some(ap) = map.get("additionalProperties") {
        return match ap {
            Value::Bool(true) => Ok(Spec::Map(Box::new(Spec::Variant))),
            Value::Bool(false) => Err(Error::Value(
                "json schema: an object with no properties and additionalProperties false accepts nothing".into(),
            )),
            other => Ok(Spec::Map(Box::new(spec_from_schema(other, depth + 1)?))),
        };
    }
    Ok(Spec::Map(Box::new(Spec::Variant)))
}
