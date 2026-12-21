//! JSON Schema interchange for `Spec` (ADR-0004).
//!
//! JSON Schema is an interchange representation, not the definition: the acc schema tree is the
//! primary form. Export writes the declaration order as `x-acc-order` (JSON Schema objects carry
//! no order) and marks unsigned integers with `x-acc-kind: "uint"`; import understands that
//! subset, treats closed objects as structs, `additionalProperties` objects as maps and `true`
//! (or `{}`) as `dynamic`, and rejects keywords it cannot honour instead of dropping them.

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
    /// Export this schema tree as a JSON Schema value (draft 2020-12 shapes; no `$schema` key is
    /// added — the caller owns the envelope).
    pub fn to_json_schema(&self) -> Result<Value, Error> {
        schema_of(self, 1)
    }

    /// Import a JSON Schema value into a schema tree. Only the structural subset acc models is
    /// accepted; unsupported keywords are errors, never silently dropped.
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
        Spec::Int => object(vec![("type", Value::String("integer".into()))]),
        Spec::Uint => object(vec![
            ("type", Value::String("integer".into())),
            ("x-acc-kind", Value::String("uint".into())),
        ]),
        Spec::Float => object(vec![("type", Value::String("number".into()))]),
        Spec::Str => object(vec![("type", Value::String("string".into()))]),
        Spec::Bytes(width) => {
            let mut entries = vec![
                ("type", Value::String("string".into())),
                ("x-acc-kind", Value::String("bytes".into())),
            ];
            if let Some(n) = width {
                entries.push(("x-acc-len", Value::Number((*n as u64).into())));
            }
            object(entries)
        }
        Spec::Dynamic => Value::Bool(true),
        Spec::List(inner) => object(vec![
            ("type", Value::String("array".into())),
            ("items", schema_of(inner, depth + 1)?),
        ]),
        Spec::Map(inner) => object(vec![
            ("type", Value::String("object".into())),
            ("additionalProperties", schema_of(inner, depth + 1)?),
        ]),
        Spec::Struct(fields) => {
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
        Value::Bool(true) => Ok(Spec::Dynamic),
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
        ) {
            return Err(unsupported(k));
        }
    }
    Ok(())
}

fn spec_from_object(map: &Map<String, Value>, depth: usize) -> Result<Spec, Error> {
    check_allowed_keys(map)?;
    let Some(ty) = map.get("type") else {
        // `{}` (no structural keyword) accepts any value: it is `dynamic`.
        if map.keys().all(|k| ANNOTATIONS.contains(&k.as_str())) {
            return Ok(Spec::Dynamic);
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
            check_keys(map, &["x-acc-kind"])?;
            match map.get("x-acc-kind").and_then(Value::as_str) {
                None | Some("int") => Ok(Spec::Int),
                Some("uint") => Ok(Spec::Uint),
                Some(other) => Err(Error::Value(format!(
                    "json schema: unknown x-acc-kind {other:?}"
                ))),
            }
        }
        "number" => {
            check_keys(map, &[])?;
            Ok(Spec::Float)
        }
        "string" => {
            check_keys(map, &["x-acc-kind", "x-acc-len"])?;
            match map.get("x-acc-kind").and_then(Value::as_str) {
                None | Some("str") => {
                    if map.contains_key("x-acc-len") {
                        return Err(Error::Value(
                            "json schema: x-acc-len is only valid with x-acc-kind bytes".into(),
                        ));
                    }
                    Ok(Spec::Str)
                }
                Some("bytes") => {
                    let width = match map.get("x-acc-len") {
                        None => None,
                        Some(v) => {
                            let n = v.as_u64().ok_or_else(|| {
                                Error::Value("json schema: x-acc-len must be an unsigned integer".into())
                            })?;
                            Some(usize::try_from(n).map_err(|_| {
                                Error::Value("json schema: x-acc-len overflows usize".into())
                            })?)
                        }
                    };
                    Ok(Spec::Bytes(width))
                }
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
        // A closed object with declared fields: an acc struct.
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
        return Ok(Spec::Struct(fields));
    }

    // No declared fields: a map (or an open object with no fixed schema).
    check_keys(map, &["additionalProperties"])?;
    if let Some(ap) = map.get("additionalProperties") {
        return match ap {
            Value::Bool(true) => Ok(Spec::Map(Box::new(Spec::Dynamic))),
            Value::Bool(false) => Err(Error::Value(
                "json schema: an object with no properties and additionalProperties false accepts nothing".into(),
            )),
            other => Ok(Spec::Map(Box::new(spec_from_schema(other, depth + 1)?))),
        };
    }
    Ok(Spec::Map(Box::new(Spec::Dynamic)))
}
