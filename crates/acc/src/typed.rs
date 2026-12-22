//! Schema-bearing documents and typed collections for the v10 storage-first value model.
//!
//! A schema is a first-class acc value: tag 0 (`TAG_SCHEMA`) followed by the compact schema
//! grammar (kinds 0..25, ADR-0014). A struct document is one byte string of ordered regions:
//! fixed fields, flags byte, presence bitmap, optional fixed fields, root variant segment, and
//! variable cells. A typed collection embeds its schema at the header and then the container
//! kind byte and data area (`TypedRecords` is the array case over a struct schema).

use serde_json::{Map, Number, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::schema_vocab::{SchemaVocab, SchemaVocabs};
use super::value::Value;
use super::{
    Decode, Encode, Error, JSON_SAFE_INT_MAX, MAX_DEPTH, Reader, TAG_SCHEMA, V_MAP, Vocab, VocabId,
    Vocabs, Writer, decode_map_key, decode_variant, decode_variant_json, encode_map_key,
    encode_variant, encode_variant_json, encode_variant_map_pairs, json_i64, json_to_variant_value,
    json_u64, json_u128, map_key_len, parse_json_f64, parse_json_i64, parse_json_u64,
    parse_json_u128, skip_variant, variant_head_len, variant_json_total_len, variant_total_len,
    variant_value_to_json, varint_len,
};

pub(crate) const KIND_NULL: u8 = 0;
pub(crate) const KIND_BOOL: u8 = 1;
pub(crate) const KIND_U8: u8 = 2;
pub(crate) const KIND_U16: u8 = 3;
pub(crate) const KIND_U32: u8 = 4;
pub(crate) const KIND_U64: u8 = 5;
pub(crate) const KIND_I8: u8 = 6;
pub(crate) const KIND_I16: u8 = 7;
pub(crate) const KIND_I32: u8 = 8;
pub(crate) const KIND_I64: u8 = 9;
pub(crate) const KIND_F32: u8 = 10;
pub(crate) const KIND_F64: u8 = 11;
pub(crate) const KIND_FIXED_BYTES: u8 = 12;
pub(crate) const KIND_UUID4: u8 = 13;
pub(crate) const KIND_UUID7: u8 = 14;
pub(crate) const KIND_VOCAB: u8 = 15;
pub(crate) const KIND_QUANT: u8 = 16;
pub(crate) const KIND_OFFSET: u8 = 17;
pub(crate) const KIND_VINT: u8 = 18;
pub(crate) const KIND_STR: u8 = 19;
pub(crate) const KIND_BYTES: u8 = 20;
pub(crate) const KIND_LIST: u8 = 21;
pub(crate) const KIND_MAP: u8 = 22;
pub(crate) const KIND_STRUCT: u8 = 23;
pub(crate) const KIND_VARIANT: u8 = 24;
pub(crate) const KIND_REF: u8 = 25;
/// Bit 7 of a struct field's kind byte marks the field optional; the low 7 bits are the kind id.
pub(crate) const OPTIONAL_BIT: u8 = 0x80;

/// Container kind byte of a typed collection.
const CONTAINER_ARRAY: u8 = 0x01;

/// One field of a struct: a name, a kind and whether it is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: Spec,
    pub optional: bool,
}

/// A runtime type descriptor (schema kind, ADR-0014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    Null,
    Bool,
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    FixedBytes(usize),
    Uuid4,
    Uuid7,
    Vocab(u8),
    Quant(u8),
    Offset(i64),
    Vint(u8),
    Str,
    Bytes,
    List(Box<Spec>),
    Map(Box<Spec>),
    /// Named fields; `open` allows a root variant segment (the open half of okm's documents).
    Struct {
        fields: Vec<Field>,
        open: bool,
    },
    /// Self-describing value layer (variant): schema-less value bytes.
    Variant,
}

impl Spec {
    /// A closed struct with no open root half.
    pub fn structure(fields: Vec<Field>) -> Spec {
        Spec::Struct {
            fields,
            open: false,
        }
    }

    /// Render the descriptor as a generic JSON value (display/interchange form, not wire).
    pub fn to_value(&self) -> Result<JsonValue, Error> {
        self.to_value_at(1)
    }

    fn to_value_at(&self, depth: usize) -> Result<JsonValue, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
        }
        Ok(match self {
            Spec::Null => JsonValue::String("null".into()),
            Spec::Bool => JsonValue::String("bool".into()),
            Spec::U8 => JsonValue::String("u8".into()),
            Spec::U16 => JsonValue::String("u16".into()),
            Spec::U32 => JsonValue::String("u32".into()),
            Spec::U64 => JsonValue::String("u64".into()),
            Spec::I8 => JsonValue::String("i8".into()),
            Spec::I16 => JsonValue::String("i16".into()),
            Spec::I32 => JsonValue::String("i32".into()),
            Spec::I64 => JsonValue::String("i64".into()),
            Spec::F32 => JsonValue::String("f32".into()),
            Spec::F64 => JsonValue::String("f64".into()),
            Spec::FixedBytes(n) => {
                let mut m = Map::new();
                m.insert(
                    "fixed_bytes".into(),
                    JsonValue::Number(Number::from(*n as u64)),
                );
                JsonValue::Object(m)
            }
            Spec::Uuid4 => JsonValue::String("uuid4".into()),
            Spec::Uuid7 => JsonValue::String("uuid7".into()),
            Spec::Vocab(w) => {
                let mut m = Map::new();
                m.insert("vocab".into(), JsonValue::Number(Number::from(*w)));
                JsonValue::Object(m)
            }
            Spec::Quant(p) => {
                let mut m = Map::new();
                m.insert("quant".into(), JsonValue::Number(Number::from(*p)));
                JsonValue::Object(m)
            }
            Spec::Offset(base) => {
                let mut m = Map::new();
                m.insert("offset".into(), JsonValue::Number(Number::from(*base)));
                JsonValue::Object(m)
            }
            Spec::Vint(w) => {
                let mut m = Map::new();
                m.insert("vint".into(), JsonValue::Number(Number::from(*w)));
                JsonValue::Object(m)
            }
            Spec::Str => JsonValue::String("str".into()),
            Spec::Bytes => JsonValue::String("bytes".into()),
            Spec::Variant => JsonValue::String("variant".into()),
            Spec::List(inner) => {
                let mut m = Map::new();
                m.insert("list".into(), inner.to_value_at(depth + 1)?);
                JsonValue::Object(m)
            }
            Spec::Map(inner) => {
                let mut m = Map::new();
                m.insert("map".into(), inner.to_value_at(depth + 1)?);
                JsonValue::Object(m)
            }
            Spec::Struct { fields, open } => {
                validate_struct(fields, *open)?;
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    let mut m = Map::new();
                    m.insert("name".into(), JsonValue::String(f.name.clone()));
                    m.insert("type".into(), f.ty.to_value_at(depth + 1)?);
                    if f.optional {
                        m.insert("optional".into(), JsonValue::Bool(true));
                    }
                    out.push(JsonValue::Object(m));
                }
                let mut root = Map::new();
                root.insert("struct".into(), JsonValue::Array(out));
                if *open {
                    root.insert("open".into(), JsonValue::Bool(true));
                }
                JsonValue::Object(root)
            }
        })
    }

    /// Read a descriptor from the JSON display form.
    pub fn from_value(v: &JsonValue) -> Result<Spec, Error> {
        Self::from_value_at(v, 1)
    }

    fn from_value_at(v: &JsonValue, depth: usize) -> Result<Spec, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
        }
        match v {
            JsonValue::String(s) => match s.as_str() {
                "null" => Ok(Spec::Null),
                "bool" => Ok(Spec::Bool),
                "u8" => Ok(Spec::U8),
                "u16" => Ok(Spec::U16),
                "u32" => Ok(Spec::U32),
                "u64" => Ok(Spec::U64),
                "uint" => Ok(Spec::U64),
                "i8" => Ok(Spec::I8),
                "i16" => Ok(Spec::I16),
                "i32" => Ok(Spec::I32),
                "i64" => Ok(Spec::I64),
                "int" => Ok(Spec::I64),
                "f32" => Ok(Spec::F32),
                "f64" => Ok(Spec::F64),
                "float" => Ok(Spec::F64),
                "uuid4" => Ok(Spec::Uuid4),
                "uuid7" => Ok(Spec::Uuid7),
                "str" => Ok(Spec::Str),
                "bytes" => Ok(Spec::Bytes),
                "variant" | "dyn" => Ok(Spec::Variant),
                other => Err(Error::Value(format!("schema: unknown type {other:?}"))),
            },
            JsonValue::Object(map) => {
                let open = match map.get("open") {
                    None => false,
                    Some(JsonValue::Bool(b)) => *b,
                    Some(_) => {
                        return Err(Error::Value("schema: \"open\" must be a boolean".into()));
                    }
                };
                let structural: Vec<(&String, &JsonValue)> =
                    map.iter().filter(|(k, _)| k.as_str() != "open").collect();
                if structural.len() != 1 {
                    return Err(Error::Value(
                        "schema: a compound descriptor names exactly one kind".into(),
                    ));
                }
                let Some((kind, body)) = structural.first().copied() else {
                    return Err(Error::Value("schema: empty descriptor".into()));
                };
                match kind.as_str() {
                    "list" => Ok(Spec::List(Box::new(Spec::from_value_at(body, depth + 1)?))),
                    "map" => Ok(Spec::Map(Box::new(Spec::from_value_at(body, depth + 1)?))),
                    "fixed_bytes" | "bytes" => {
                        let n = body.as_u64().ok_or_else(|| {
                            Error::Value("schema: bytes width must be an unsigned integer".into())
                        })?;
                        Ok(Spec::FixedBytes(usize::try_from(n).map_err(|_| {
                            Error::Value("schema: bytes width overflows usize".into())
                        })?))
                    }
                    "vocab" | "quant" | "vint" => {
                        let n = body.as_u64().ok_or_else(|| {
                            Error::Value(format!("schema: \"{kind}\" must be an unsigned integer"))
                        })?;
                        let n = u8::try_from(n).map_err(|_| {
                            Error::Value(format!("schema: \"{kind}\" parameter overflows u8"))
                        })?;
                        match kind.as_str() {
                            "vocab" => Ok(Spec::Vocab(n)),
                            "quant" => Ok(Spec::Quant(n)),
                            _ => Ok(Spec::Vint(n)),
                        }
                    }
                    "offset" => {
                        let base = body.as_i64().ok_or_else(|| {
                            Error::Value("schema: \"offset\" base must be a signed integer".into())
                        })?;
                        Ok(Spec::Offset(base))
                    }
                    "struct" => {
                        let arr = body.as_array().ok_or_else(|| {
                            Error::Value("schema: \"struct\" must be an array of fields".into())
                        })?;
                        let mut fields = Vec::with_capacity(arr.len());
                        for item in arr {
                            let obj = item.as_object().ok_or_else(|| {
                                Error::Value("schema: a struct field must be an object".into())
                            })?;
                            let mut name = None;
                            let mut ty = None;
                            let mut optional = false;
                            for (k, val) in obj {
                                match k.as_str() {
                                    "name" => {
                                        let s = val.as_str().ok_or_else(|| {
                                            Error::Value(
                                                "schema: a field name must be a string".into(),
                                            )
                                        })?;
                                        name = Some(s.to_string());
                                    }
                                    "type" => ty = Some(Spec::from_value_at(val, depth + 1)?),
                                    "optional" => {
                                        optional = val.as_bool().ok_or_else(|| {
                                            Error::Value(
                                                "schema: \"optional\" must be a boolean".into(),
                                            )
                                        })?;
                                    }
                                    other => {
                                        return Err(Error::Value(format!(
                                            "schema: unknown field key {other:?}"
                                        )));
                                    }
                                }
                            }
                            let name = name.ok_or_else(|| {
                                Error::Value("schema: a field is missing \"name\"".into())
                            })?;
                            let ty = ty.ok_or_else(|| {
                                Error::Value("schema: a field is missing \"type\"".into())
                            })?;
                            fields.push(Field { name, ty, optional });
                        }
                        let spec = Spec::Struct { fields, open };
                        validate_spec(&spec)?;
                        Ok(spec)
                    }
                    other => Err(Error::Value(format!(
                        "schema: unknown compound kind {other:?}"
                    ))),
                }
            }
            _ => Err(Error::Value(
                "schema: a descriptor is a string or an object".into(),
            )),
        }
    }
}

pub(crate) fn check_fields(fields: &[Field]) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    let mut optional = 0usize;
    for f in fields {
        if !seen.insert(f.name.as_str()) {
            return Err(Error::Value(format!(
                "schema: duplicate field name {:?}",
                f.name
            )));
        }
        if f.optional {
            optional += 1;
        }
    }
    if optional > 64 {
        return Err(Error::Value(
            "schema: a struct has at most 64 optional fields (the bitmap is a u64)".into(),
        ));
    }
    Ok(())
}

fn validate_struct(fields: &[Field], open: bool) -> Result<(), Error> {
    if fields.is_empty() {
        return Err(Error::Value(
            "schema: a struct needs at least one declared field; use variant for a schema-less root"
                .into(),
        ));
    }
    let _ = open;
    check_fields(fields)
}

pub(crate) fn validate_spec(spec: &Spec) -> Result<(), Error> {
    validate_spec_at(spec, 1)
}

fn validate_spec_at(spec: &Spec, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
    }
    match spec {
        Spec::FixedBytes(n) => {
            if *n == 0 {
                return Err(Error::Value(
                    "schema: fixed_bytes width must be at least 1".into(),
                ));
            }
            Ok(())
        }
        Spec::Vocab(w) => {
            if !matches!(w, 1 | 2 | 4 | 8 | 16) {
                return Err(Error::Value(format!(
                    "schema: vocab width must be one of 1, 2, 4, 8, 16 (got {w})"
                )));
            }
            Ok(())
        }
        Spec::Vint(w) => {
            if !matches!(w, 2 | 4 | 8) {
                return Err(Error::Value(format!(
                    "schema: vint width must be one of 2, 4, 8 (got {w})"
                )));
            }
            Ok(())
        }
        Spec::List(inner) | Spec::Map(inner) => {
            if matches!(spec, Spec::List(_)) && fixed_width(inner) == Some(0) {
                return Err(Error::Value(
                    "schema: list<null> has no per-element width to count elements".into(),
                ));
            }
            validate_spec_at(inner, depth + 1)
        }
        Spec::Struct { fields, open } => {
            validate_struct(fields, *open)?;
            for f in fields {
                validate_spec_at(&f.ty, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(crate) fn spec_depth(spec: &Spec) -> usize {
    match spec {
        Spec::List(inner) | Spec::Map(inner) => 1 + spec_depth(inner),
        Spec::Struct { fields, .. } => {
            1 + fields.iter().map(|f| spec_depth(&f.ty)).max().unwrap_or(0)
        }
        _ => 1,
    }
}

pub(crate) fn fixed_width(spec: &Spec) -> Option<usize> {
    match spec {
        Spec::Null => Some(0),
        Spec::Bool | Spec::U8 | Spec::I8 => Some(1),
        Spec::U16 | Spec::I16 => Some(2),
        Spec::U32 | Spec::I32 | Spec::F32 | Spec::Offset(_) => Some(4),
        Spec::U64 | Spec::I64 | Spec::F64 | Spec::Quant(_) => Some(8),
        Spec::FixedBytes(n) => Some(*n),
        Spec::Uuid4 | Spec::Uuid7 => Some(16),
        Spec::Vocab(w) => Some(*w as usize),
        Spec::Vint(_)
        | Spec::Str
        | Spec::Bytes
        | Spec::List(_)
        | Spec::Map(_)
        | Spec::Struct { .. }
        | Spec::Variant => None,
    }
}

pub(crate) fn is_variable(spec: &Spec) -> bool {
    fixed_width(spec).is_none()
}

fn kind_id(spec: &Spec) -> u8 {
    match spec {
        Spec::Null => KIND_NULL,
        Spec::Bool => KIND_BOOL,
        Spec::U8 => KIND_U8,
        Spec::U16 => KIND_U16,
        Spec::U32 => KIND_U32,
        Spec::U64 => KIND_U64,
        Spec::I8 => KIND_I8,
        Spec::I16 => KIND_I16,
        Spec::I32 => KIND_I32,
        Spec::I64 => KIND_I64,
        Spec::F32 => KIND_F32,
        Spec::F64 => KIND_F64,
        Spec::FixedBytes(_) => KIND_FIXED_BYTES,
        Spec::Uuid4 => KIND_UUID4,
        Spec::Uuid7 => KIND_UUID7,
        Spec::Vocab(_) => KIND_VOCAB,
        Spec::Quant(_) => KIND_QUANT,
        Spec::Offset(_) => KIND_OFFSET,
        Spec::Vint(_) => KIND_VINT,
        Spec::Str => KIND_STR,
        Spec::Bytes => KIND_BYTES,
        Spec::List(_) => KIND_LIST,
        Spec::Map(_) => KIND_MAP,
        Spec::Struct { .. } => KIND_STRUCT,
        Spec::Variant => KIND_VARIANT,
    }
}

fn is_compound(spec: &Spec) -> bool {
    matches!(spec, Spec::List(_) | Spec::Map(_) | Spec::Struct { .. })
}

impl Encode for Spec {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        validate_spec(self)?;
        w.put_u8(TAG_SCHEMA);
        write_spec(self, false, w, 1, None, false)
    }
}

impl Decode for Spec {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let tag = r.get_u8()?;
        if tag != TAG_SCHEMA {
            return Err(Error::Value(format!(
                "schema: expected the schema tag {TAG_SCHEMA:#04x}, got {tag:#04x}"
            )));
        }
        decode_schema_spec(r, 1, None)
    }
}

impl Spec {
    /// Encode the schema with its root inline and nested compound nodes referenced when they
    /// match a table entry of the declared schema-vocabulary scope (ADR-0007).
    pub fn encode_with_schema_vocab(
        &self,
        w: &mut Writer,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        validate_spec(self)?;
        let vocab = schemas
            .get(id)
            .ok_or_else(|| super::vocab::scope_error(id))?;
        w.put_u8(TAG_SCHEMA);
        write_spec(self, false, w, 1, Some(vocab), false)
    }

    /// Decode a schema that may contain references (kind 25), resolving them in the declared
    /// schema-vocabulary scope.
    pub fn decode_with_schema_vocab(
        r: &mut Reader<'_>,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<Self, Error> {
        let vocab = schemas
            .get(id)
            .ok_or_else(|| super::vocab::scope_error(id))?;
        let tag = r.get_u8()?;
        if tag != TAG_SCHEMA {
            return Err(Error::Value(format!(
                "schema: expected the schema tag {TAG_SCHEMA:#04x}, got {tag:#04x}"
            )));
        }
        decode_schema_spec(r, 1, Some(vocab))
    }
}

fn write_spec(
    spec: &Spec,
    optional: bool,
    w: &mut Writer,
    depth: usize,
    schemas: Option<&SchemaVocab>,
    allow_ref: bool,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
    }
    if allow_ref
        && is_compound(spec)
        && let Some(vocab) = schemas
        && let Some(id) = vocab.id_of(spec)
    {
        if depth + spec_depth(spec) - 1 > MAX_DEPTH {
            return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
        }
        let mut code = KIND_REF;
        if optional {
            code |= OPTIONAL_BIT;
        }
        w.put_u8(code);
        w.put_varint(id);
        return Ok(());
    }
    let mut code = kind_id(spec);
    if optional {
        code |= OPTIONAL_BIT;
    }
    w.put_u8(code);
    match spec {
        Spec::FixedBytes(n) => {
            w.put_usize(*n);
            Ok(())
        }
        Spec::Vocab(width) => {
            w.put_usize(usize::from(*width));
            Ok(())
        }
        Spec::Quant(p) => {
            w.put_usize(usize::from(*p));
            Ok(())
        }
        Spec::Offset(base) => {
            w.put_zigzag(*base);
            Ok(())
        }
        Spec::Vint(width) => {
            w.put_usize(usize::from(*width));
            Ok(())
        }
        Spec::List(inner) | Spec::Map(inner) => {
            write_spec(inner, false, w, depth + 1, schemas, true)
        }
        Spec::Struct { fields, open } => {
            let _ = open;
            w.put_usize(fields.len());
            w.put_u8(u8::from(*open));
            for f in fields {
                w.put_str(&f.name);
                write_spec(&f.ty, f.optional, w, depth + 1, schemas, true)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn decode_schema_spec(
    r: &mut Reader<'_>,
    depth: usize,
    schemas: Option<&SchemaVocab>,
) -> Result<Spec, Error> {
    let byte = r.get_u8()?;
    if byte & OPTIONAL_BIT != 0 {
        return Err(Error::Value(
            "schema: the optional flag is only valid on a struct field".into(),
        ));
    }
    decode_schema_kind(byte & !OPTIONAL_BIT, r, depth, schemas)
}

fn decode_schema_field_spec(
    r: &mut Reader<'_>,
    depth: usize,
    schemas: Option<&SchemaVocab>,
) -> Result<(Spec, bool), Error> {
    let byte = r.get_u8()?;
    let optional = byte & OPTIONAL_BIT != 0;
    Ok((
        decode_schema_kind(byte & !OPTIONAL_BIT, r, depth, schemas)?,
        optional,
    ))
}

fn decode_schema_kind(
    kind: u8,
    r: &mut Reader<'_>,
    depth: usize,
    schemas: Option<&SchemaVocab>,
) -> Result<Spec, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
    }
    let spec = match kind {
        KIND_NULL => Spec::Null,
        KIND_BOOL => Spec::Bool,
        KIND_U8 => Spec::U8,
        KIND_U16 => Spec::U16,
        KIND_U32 => Spec::U32,
        KIND_U64 => Spec::U64,
        KIND_I8 => Spec::I8,
        KIND_I16 => Spec::I16,
        KIND_I32 => Spec::I32,
        KIND_I64 => Spec::I64,
        KIND_F32 => Spec::F32,
        KIND_F64 => Spec::F64,
        KIND_FIXED_BYTES => {
            let n = r.get_usize()?;
            if n == 0 {
                return Err(Error::Value(
                    "schema: fixed_bytes width must be at least 1".into(),
                ));
            }
            Spec::FixedBytes(n)
        }
        KIND_UUID4 => Spec::Uuid4,
        KIND_UUID7 => Spec::Uuid7,
        KIND_VOCAB => {
            let w = r.get_usize()?;
            let w = u8::try_from(w)
                .map_err(|_| Error::Value("schema: vocab width overflows u8".into()))?;
            if !matches!(w, 1 | 2 | 4 | 8 | 16) {
                return Err(Error::Value(format!(
                    "schema: vocab width must be one of 1, 2, 4, 8, 16 (got {w})"
                )));
            }
            Spec::Vocab(w)
        }
        KIND_QUANT => {
            let p = r.get_usize()?;
            Spec::Quant(
                u8::try_from(p)
                    .map_err(|_| Error::Value("schema: quant precision overflows u8".into()))?,
            )
        }
        KIND_OFFSET => Spec::Offset(r.get_zigzag()?),
        KIND_VINT => {
            let w = r.get_usize()?;
            let w = u8::try_from(w)
                .map_err(|_| Error::Value("schema: vint width overflows u8".into()))?;
            if !matches!(w, 2 | 4 | 8) {
                return Err(Error::Value(format!(
                    "schema: vint width must be one of 2, 4, 8 (got {w})"
                )));
            }
            Spec::Vint(w)
        }
        KIND_STR => Spec::Str,
        KIND_BYTES => Spec::Bytes,
        KIND_LIST => Spec::List(Box::new(decode_schema_spec(r, depth + 1, schemas)?)),
        KIND_MAP => Spec::Map(Box::new(decode_schema_spec(r, depth + 1, schemas)?)),
        KIND_STRUCT => {
            let count = r.get_usize()?;
            if count == 0 {
                return Err(Error::Value(
                    "schema: a struct needs at least one declared field; use variant for a schema-less root"
                        .into(),
                ));
            }
            let flags = r.get_u8()?;
            if flags & !0x01 != 0 {
                return Err(Error::Value(format!(
                    "schema: struct flags has reserved bits set ({flags:#04x})"
                )));
            }
            let open = flags & 0x01 != 0;
            let mut fields = Vec::with_capacity(count.min(r.remaining()));
            for _ in 0..count {
                let name = r.get_str()?;
                let (ty, optional) = decode_schema_field_spec(r, depth + 1, schemas)?;
                fields.push(Field { name, ty, optional });
            }
            check_fields(&fields)?;
            Spec::Struct { fields, open }
        }
        KIND_VARIANT => Spec::Variant,
        KIND_REF => {
            let vocab = schemas.ok_or_else(|| {
                Error::Value("schema references (kind 25) need a schema vocabulary scope".into())
            })?;
            let id = r.get_varint()?;
            if id == 0 {
                return Err(Error::Value(format!(
                    "schema vocabulary {}: schema id 0 is invalid",
                    vocab.id()
                )));
            }
            let spec = vocab.get(id).ok_or_else(|| {
                Error::Value(format!(
                    "schema vocabulary {}: unknown schema id {id}",
                    vocab.id()
                ))
            })?;
            if depth + spec_depth(spec) - 1 > MAX_DEPTH {
                return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
            }
            return Ok(spec.clone());
        }
        other => return Err(Error::Value(format!("schema: unknown kind id {other}"))),
    };
    if matches!(spec, Spec::List(ref inner) if fixed_width(inner) == Some(0)) {
        return Err(Error::Value(
            "schema: list<null> has no per-element width to count elements".into(),
        ));
    }
    Ok(spec)
}

// ---------------------------------------------------------------------------------------------
// Fixed-width and variable-width cells
// ---------------------------------------------------------------------------------------------

pub(crate) fn encode_fixed_cell(spec: &Spec, value: &Value, w: &mut Writer) -> Result<(), Error> {
    match spec {
        Spec::Null => match value {
            Value::Null => Ok(()),
            other => Err(native_type_error("null", other)),
        },
        Spec::Bool => match value {
            Value::Bool(b) => {
                w.put_u8(u8::from(*b));
                Ok(())
            }
            other => Err(native_type_error("bool", other)),
        },
        Spec::U8 => match value {
            Value::Uint(u) if *u <= u8::MAX as u64 => {
                w.put_u8(*u as u8);
                Ok(())
            }
            Value::Uint(_) => Err(Error::Value("u8 out of range".into())),
            other => Err(native_type_error("u8", other)),
        },
        Spec::U16 => match value {
            Value::Uint(u) if *u <= u16::MAX as u64 => {
                w.put_raw(&(*u as u16).to_be_bytes());
                Ok(())
            }
            Value::Uint(_) => Err(Error::Value("u16 out of range".into())),
            other => Err(native_type_error("u16", other)),
        },
        Spec::U32 => match value {
            Value::Uint(u) if *u <= u32::MAX as u64 => {
                w.put_raw(&(*u as u32).to_be_bytes());
                Ok(())
            }
            Value::Uint(_) => Err(Error::Value("u32 out of range".into())),
            other => Err(native_type_error("u32", other)),
        },
        Spec::U64 => match value {
            Value::Uint(u) => {
                w.put_raw(&u.to_be_bytes());
                Ok(())
            }
            other => Err(native_type_error("u64", other)),
        },
        Spec::I8 => match value {
            Value::Int(i) if *i >= i8::MIN as i64 && *i <= i8::MAX as i64 => {
                w.put_u8((*i as i8) as u8);
                Ok(())
            }
            Value::Int(_) => Err(Error::Value("i8 out of range".into())),
            other => Err(native_type_error("i8", other)),
        },
        Spec::I16 => match value {
            Value::Int(i) if *i >= i16::MIN as i64 && *i <= i16::MAX as i64 => {
                w.put_raw(&(*i as i16).to_be_bytes());
                Ok(())
            }
            Value::Int(_) => Err(Error::Value("i16 out of range".into())),
            other => Err(native_type_error("i16", other)),
        },
        Spec::I32 => match value {
            Value::Int(i) if *i >= i32::MIN as i64 && *i <= i32::MAX as i64 => {
                w.put_raw(&(*i as i32).to_be_bytes());
                Ok(())
            }
            Value::Int(_) => Err(Error::Value("i32 out of range".into())),
            other => Err(native_type_error("i32", other)),
        },
        Spec::I64 => match value {
            Value::Int(i) => {
                w.put_raw(&i.to_be_bytes());
                Ok(())
            }
            other => Err(native_type_error("i64", other)),
        },
        Spec::F32 => match value {
            Value::Float(f) if f.is_finite() => {
                w.put_f32_be(*f as f32);
                Ok(())
            }
            Value::Float(_) => Err(Error::Value("non-finite float".into())),
            other => Err(native_type_error("f32", other)),
        },
        Spec::F64 => match value {
            Value::Float(f) if f.is_finite() => {
                w.put_f64_be(*f);
                Ok(())
            }
            Value::Float(_) => Err(Error::Value("non-finite float".into())),
            other => Err(native_type_error("f64", other)),
        },
        Spec::FixedBytes(n) => match value {
            Value::Bytes(b) if b.len() == *n => {
                w.put_raw(b);
                Ok(())
            }
            Value::Bytes(b) => Err(Error::Value(format!(
                "fixed_bytes needs {n} byte(s), got {}",
                b.len()
            ))),
            other => Err(native_type_error("bytes", other)),
        },
        Spec::Uuid4 | Spec::Uuid7 => match value {
            Value::Bytes(b) if b.len() == 16 => {
                w.put_raw(b);
                Ok(())
            }
            Value::Bytes(b) => Err(Error::Value(format!(
                "uuid needs 16 bytes, got {}",
                b.len()
            ))),
            other => Err(native_type_error("bytes", other)),
        },
        Spec::Vocab(width) => {
            let width = *width as usize;
            match value {
                Value::Uint(u) if width <= 8 => {
                    let max = if width == 8 {
                        u64::MAX
                    } else {
                        (1u64 << (8 * width)) - 1
                    };
                    if *u > max {
                        return Err(Error::Value(format!("vocab<{width}> id out of range")));
                    }
                    let bytes = u.to_be_bytes();
                    w.put_raw(&bytes[8 - width..]);
                    Ok(())
                }
                Value::Bytes(b) if b.len() == width => {
                    w.put_raw(b);
                    Ok(())
                }
                other => Err(native_type_error("vocab id", other)),
            }
        }
        Spec::Quant(_) => match value {
            Value::Int(i) => {
                w.put_raw(&i.to_be_bytes());
                Ok(())
            }
            other => Err(native_type_error("quant (scaled i64)", other)),
        },
        Spec::Offset(base) => match value {
            Value::Int(v) => {
                let delta = v
                    .checked_sub(*base)
                    .ok_or_else(|| Error::Value("offset: logical value out of range".into()))?;
                let d = u32::try_from(delta)
                    .map_err(|_| Error::Value("offset: value outside base + u32 window".into()))?;
                w.put_raw(&d.to_be_bytes());
                Ok(())
            }
            other => Err(native_type_error("offset (i64)", other)),
        },
        _ => Err(Error::Value("schema: not a fixed-width kind".into())),
    }
}

pub(crate) fn decode_fixed_cell(spec: &Spec, r: &mut Reader<'_>) -> Result<Value, Error> {
    match spec {
        Spec::Null => Ok(Value::Null),
        Spec::Bool => match r.get_u8()? {
            0 => Ok(Value::Bool(false)),
            1 => Ok(Value::Bool(true)),
            b => Err(Error::Value(format!("invalid bool byte {b:#04x}"))),
        },
        Spec::U8 => Ok(Value::Uint(r.get_u8()? as u64)),
        Spec::U16 => {
            let bytes = r.get_slice(2)?;
            let arr: [u8; 2] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Uint(u16::from_be_bytes(arr) as u64))
        }
        Spec::U32 => {
            let bytes = r.get_slice(4)?;
            let arr: [u8; 4] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Uint(u32::from_be_bytes(arr) as u64))
        }
        Spec::U64 => {
            let bytes = r.get_slice(8)?;
            let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Uint(u64::from_be_bytes(arr)))
        }
        Spec::I8 => Ok(Value::Int(r.get_u8()? as i8 as i64)),
        Spec::I16 => {
            let bytes = r.get_slice(2)?;
            let arr: [u8; 2] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Int(i16::from_be_bytes(arr) as i64))
        }
        Spec::I32 => {
            let bytes = r.get_slice(4)?;
            let arr: [u8; 4] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Int(i32::from_be_bytes(arr) as i64))
        }
        Spec::I64 => {
            let bytes = r.get_slice(8)?;
            let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Int(i64::from_be_bytes(arr)))
        }
        Spec::F32 => {
            let f = r.get_f32_be()?;
            if !f.is_finite() {
                return Err(Error::Value("non-finite float".into()));
            }
            Ok(Value::Float(f as f64))
        }
        Spec::F64 => {
            let f = r.get_f64_be()?;
            if !f.is_finite() {
                return Err(Error::Value("non-finite float".into()));
            }
            Ok(Value::Float(f))
        }
        Spec::FixedBytes(n) => Ok(Value::Bytes(r.get_slice(*n)?.to_vec())),
        Spec::Uuid4 | Spec::Uuid7 => Ok(Value::Bytes(r.get_slice(16)?.to_vec())),
        Spec::Vocab(width) => {
            let w = *width as usize;
            let bytes = r.get_slice(w)?;
            if w <= 8 {
                let mut u = 0u64;
                for &b in bytes {
                    u = (u << 8) | b as u64;
                }
                Ok(Value::Uint(u))
            } else {
                Ok(Value::Bytes(bytes.to_vec()))
            }
        }
        Spec::Quant(_) => {
            let bytes = r.get_slice(8)?;
            let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
            Ok(Value::Int(i64::from_be_bytes(arr)))
        }
        Spec::Offset(base) => {
            let bytes = r.get_slice(4)?;
            let arr: [u8; 4] = bytes.try_into().map_err(|_| Error::Eof)?;
            let delta = u32::from_be_bytes(arr) as i64;
            Ok(Value::Int(base.checked_add(delta).ok_or_else(|| {
                Error::Value("offset: logical value overflows i64".into())
            })?))
        }
        _ => Err(Error::Value("schema: not a fixed-width kind".into())),
    }
}

struct DocumentShape {
    optional_count: usize,
    present_bits: u64,
    has_optional_present: bool,
    has_variable: bool,
    open_present: bool,
    flexible: bool,
}

fn check_unique_pairs_with(pairs: &[(String, Value)], what: &str) -> Result<(), Error> {
    if pairs.len() <= 16 {
        for i in 0..pairs.len() {
            for j in 0..i {
                if pairs[i].0 == pairs[j].0 {
                    return Err(Error::Value(format!("{what} {:?}", pairs[i].0)));
                }
            }
        }
    } else {
        let mut seen = HashSet::with_capacity(pairs.len());
        for (k, _) in pairs {
            if !seen.insert(k.as_str()) {
                return Err(Error::Value(format!("{what} {k:?}")));
            }
        }
    }
    Ok(())
}

fn document_shape(
    fields: &[Field],
    open: bool,
    pairs: &[(String, Value)],
) -> Result<DocumentShape, Error> {
    check_unique_pairs_with(pairs, "duplicate field")?;
    for (k, _) in pairs {
        if !open && !fields.iter().any(|f| f.name == *k) {
            return Err(Error::Value(format!("unknown field {k:?}")));
        }
    }
    for f in fields {
        if !f.optional && !pairs.iter().any(|(k, _)| k == &f.name) {
            return Err(Error::Value(format!("missing required field {:?}", f.name)));
        }
    }
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let mut present_bits = 0u64;
    let mut opt_bit = 0usize;
    for f in fields {
        if f.optional {
            if pairs.iter().any(|(k, _)| k == &f.name) {
                present_bits |= 1u64 << opt_bit;
            }
            opt_bit += 1;
        }
    }
    let has_optional_present = present_bits != 0;
    let mut has_variable = false;
    let mut opt_bit = 0usize;
    for f in fields {
        let present = if f.optional {
            let p = (present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if present && is_variable(&f.ty) {
            has_variable = true;
            break;
        }
    }
    let open_present = open
        && pairs
            .iter()
            .any(|(k, _)| !fields.iter().any(|f| f.name == *k));
    let flexible = optional_count > 0 || fields.iter().any(|f| is_variable(&f.ty)) || open;
    Ok(DocumentShape {
        optional_count,
        present_bits,
        has_optional_present,
        has_variable,
        open_present,
        flexible,
    })
}

fn document_payload_len(
    fields: &[Field],
    open: bool,
    value: &Value,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let Value::Map(pairs) = value else {
        return Err(native_type_error("an object for a struct", value));
    };
    let shape = document_shape(fields, open, pairs)?;
    let mut len = 0usize;
    for f in fields {
        if !f.optional
            && let Some(width) = fixed_width(&f.ty)
        {
            len += width;
        }
    }
    if !shape.flexible {
        return Ok(len);
    }
    len += 1; // flags byte
    if shape.has_optional_present {
        len += shape.optional_count.div_ceil(8);
    }
    let mut opt_bit = 0usize;
    for f in fields {
        if f.optional {
            let bit = opt_bit;
            opt_bit += 1;
            if (shape.present_bits & (1u64 << bit)) != 0
                && !is_variable(&f.ty)
                && let Some(width) = fixed_width(&f.ty)
            {
                len += width;
            }
        }
    }
    if shape.open_present {
        let mut open_len = 0usize;
        for (k, v) in pairs
            .iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.name == *k))
        {
            open_len += map_key_len(k, vocab);
            open_len += variant_total_len(v, depth + 1, vocab)?;
        }
        len += variant_head_len(open_len) + open_len;
    }
    let mut opt_bit = 0usize;
    for f in fields {
        let present = if f.optional {
            let p = (shape.present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if present && is_variable(&f.ty) {
            let v = pairs
                .iter()
                .find(|(k, _)| k == &f.name)
                .map(|(_, v)| v)
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            len += encoded_cell_len(&f.ty, v, depth + 1, vocab)?;
        }
    }
    Ok(len)
}

fn encoded_cell_len(
    spec: &Spec,
    value: &Value,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if let Some(width) = fixed_width(spec) {
        return Ok(width);
    }
    let payload_len = match spec {
        Spec::Str => match value {
            Value::Str(s) => s.len(),
            other => return Err(native_type_error("a string", other)),
        },
        Spec::Bytes => match value {
            Value::Bytes(b) => b.len(),
            other => return Err(native_type_error("bytes", other)),
        },
        Spec::Vint(width) => match value {
            Value::Uint(u) => {
                let bits = (*width as u32) * 8;
                if bits < 64 && *u >= (1u64 << bits) {
                    return Err(Error::Value(format!("vint<{width}> out of range")));
                }
                return Ok(super::varint_len(*u));
            }
            other => return Err(native_type_error("unsigned integer", other)),
        },
        Spec::List(inner) => match value {
            Value::List(items) => {
                if let Some(width) = fixed_width(inner) {
                    if width == 0 {
                        return Err(Error::Value(
                            "list<null> has no per-element width to count elements".into(),
                        ));
                    }
                    items.len() * width
                } else {
                    let mut p = 0usize;
                    for item in items {
                        p += encoded_cell_len(inner, item, depth + 1, vocab)?;
                    }
                    p
                }
            }
            other => return Err(native_type_error("an array", other)),
        },
        Spec::Map(inner) => match value {
            Value::Map(pairs) => {
                let mut p = 0usize;
                for (k, v) in pairs {
                    p += map_key_len(k, vocab);
                    p += encoded_cell_len(inner, v, depth + 1, vocab)?;
                }
                p
            }
            other => return Err(native_type_error("an object", other)),
        },
        Spec::Struct { fields, open } => {
            return Ok({
                let n = document_payload_len(fields, *open, value, depth + 1, vocab)?;
                varint_len(n as u64) + n
            });
        }
        Spec::Variant => return variant_total_len(value, depth, vocab),
        _ => return Err(Error::Value("schema: not a variable-width kind".into())),
    };
    let len = varint_len(payload_len as u64) + payload_len;
    Ok(len)
}

/// Encode one cell as it appears in a document field, list element or map value: fixed kinds
/// write raw bytes; variable kinds write their self-delimiting cell bytes.
pub(crate) fn encode_cell(
    spec: &Spec,
    value: &Value,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        return encode_fixed_cell(spec, value, w);
    }
    match spec {
        Spec::Str => match value {
            Value::Str(s) => {
                w.put_usize(s.len());
                w.put_raw(s.as_bytes());
                Ok(())
            }
            other => Err(native_type_error("a string", other)),
        },
        Spec::Bytes => match value {
            Value::Bytes(b) => {
                w.put_usize(b.len());
                w.put_raw(b);
                Ok(())
            }
            other => Err(native_type_error("bytes", other)),
        },
        Spec::Vint(width) => match value {
            Value::Uint(u) => {
                let bits = (*width as u32) * 8;
                if bits < 64 && *u >= (1u64 << bits) {
                    return Err(Error::Value(format!("vint<{width}> out of range")));
                }
                w.put_varint(*u);
                Ok(())
            }
            other => Err(native_type_error("unsigned integer", other)),
        },
        Spec::List(inner) => match value {
            Value::List(items) => {
                let payload_len = if let Some(width) = fixed_width(inner) {
                    if width == 0 {
                        return Err(Error::Value(
                            "list<null> has no per-element width to count elements".into(),
                        ));
                    }
                    items.len() * width
                } else {
                    let mut p = 0usize;
                    for item in items {
                        p += encoded_cell_len(inner, item, depth + 1, vocab)?;
                    }
                    p
                };
                w.put_usize(payload_len);
                if let Some(_width) = fixed_width(inner) {
                    for item in items {
                        encode_fixed_cell(inner, item, w)?;
                    }
                } else {
                    for item in items {
                        encode_cell(inner, item, w, depth + 1, vocab)?;
                    }
                }
                Ok(())
            }
            other => Err(native_type_error("an array", other)),
        },
        Spec::Map(inner) => match value {
            Value::Map(pairs) => {
                check_unique_pairs_with(pairs, "duplicate map key")?;
                let mut payload_len = 0usize;
                for (k, v) in pairs {
                    payload_len += map_key_len(k, vocab);
                    payload_len += encoded_cell_len(inner, v, depth + 1, vocab)?;
                }
                w.put_usize(payload_len);
                for (k, v) in pairs {
                    encode_map_key(k, w, vocab);
                    encode_cell(inner, v, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            other => Err(native_type_error("an object", other)),
        },
        Spec::Struct { fields, open } => {
            let doc_len = document_payload_len(fields, *open, value, depth + 1, vocab)?;
            w.put_usize(doc_len);
            encode_document(fields, *open, value, w, depth + 1, vocab)
        }
        Spec::Variant => encode_variant(value, w, depth, vocab),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

pub(crate) fn decode_cell(
    spec: &Spec,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        return decode_fixed_cell(spec, r);
    }
    match spec {
        Spec::Str => {
            let n = r.get_usize()?;
            let bytes = r.get_slice(n)?;
            let s = std::str::from_utf8(bytes)
                .map_err(|e| Error::Utf8(e.to_string()))?
                .to_owned();
            Ok(Value::Str(s))
        }
        Spec::Bytes => {
            let n = r.get_usize()?;
            Ok(Value::Bytes(r.get_slice(n)?.to_vec()))
        }
        Spec::Vint(width) => {
            let u = r.get_varint()?;
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            Ok(Value::Uint(u))
        }
        Spec::List(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let mut items = Vec::new();
            if let Some(width) = fixed_width(inner) {
                if width == 0 {
                    return Err(Error::Value(
                        "list<null> has no per-element width to count elements".into(),
                    ));
                }
                if !len.is_multiple_of(width) {
                    return Err(Error::Value(format!(
                        "list cell payload length {len} is not a multiple of element width {width}"
                    )));
                }
                while pr.remaining() > 0 {
                    items.push(decode_fixed_cell(inner, &mut pr)?);
                }
            } else {
                while pr.remaining() > 0 {
                    items.push(decode_cell(inner, &mut pr, depth + 1, vocab)?);
                }
            }
            pr.finish()?;
            Ok(Value::List(items))
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let mut pairs = Vec::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                let val = decode_cell(inner, &mut pr, depth + 1, vocab)?;
                pairs.push((key, val));
            }
            check_unique_pairs_with(&pairs, "duplicate map key")?;
            pr.finish()?;
            Ok(Value::Map(pairs))
        }
        Spec::Struct { fields, open } => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let val = decode_document(fields, *open, &mut pr, depth + 1, vocab)?;
            pr.finish()?;
            Ok(val)
        }
        Spec::Variant => decode_variant(r, depth, vocab),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

pub(crate) fn skip_cell(spec: &Spec, r: &mut Reader<'_>, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if let Some(width) = fixed_width(spec) {
        let _ = r.get_slice(width)?;
        return Ok(());
    }
    match spec {
        Spec::Str | Spec::Bytes | Spec::List(_) | Spec::Map(_) | Spec::Struct { .. } => {
            let n = r.get_usize()?;
            let _ = r.get_slice(n)?;
            Ok(())
        }
        Spec::Vint(_) => {
            let _ = r.get_varint()?;
            Ok(())
        }
        Spec::Variant => skip_variant(r),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

/// Encode one struct document. `depth` counts nesting; the caller bounds nested docs with a
/// `payload_len` cell wrapper.
pub(crate) fn encode_document(
    fields: &[Field],
    open: bool,
    value: &Value,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let Value::Map(pairs) = value else {
        return Err(native_type_error("an object for a struct", value));
    };
    let shape = document_shape(fields, open, pairs)?;
    let optional_count = shape.optional_count;
    let present_bits = shape.present_bits;
    let has_optional_present = shape.has_optional_present;
    let has_variable = shape.has_variable;
    let flexible = shape.flexible;
    // Fixed required section first.
    for f in fields {
        if !f.optional && fixed_width(&f.ty).is_some() {
            let v = pairs
                .iter()
                .find(|(k, _)| k == &f.name)
                .map(|(_, v)| v)
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            encode_fixed_cell(&f.ty, v, w)?;
        }
    }
    if !flexible {
        return Ok(());
    }
    let open_present = shape.open_present;
    let flags = u8::from(has_optional_present)
        | (u8::from(has_variable) << 1)
        | (u8::from(open_present) << 2);
    w.put_u8(flags);
    if has_optional_present {
        super::write_bits(w, present_bits, optional_count);
    }
    // Optional fixed fields, declaration order among optional fixed.
    let mut opt_seen = 0usize;
    for f in fields {
        if !f.optional {
            continue;
        }
        let bit = opt_seen;
        opt_seen += 1;
        if is_variable(&f.ty) || (present_bits & (1u64 << bit)) == 0 {
            continue;
        }
        let v = pairs
            .iter()
            .find(|(k, _)| k == &f.name)
            .map(|(_, v)| v)
            .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
        encode_fixed_cell(&f.ty, v, w)?;
    }
    if open_present {
        let open_refs: Vec<(&str, &Value)> = pairs
            .iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.name == *k))
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        encode_variant_map_pairs(&open_refs, w, depth + 1, vocab)?;
    }
    // Variable cells, declaration order.
    let mut opt_bit = 0usize;
    for f in fields {
        let present = if f.optional {
            let p = (present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if !present || !is_variable(&f.ty) {
            continue;
        }
        let v = pairs
            .iter()
            .find(|(k, _)| k == &f.name)
            .map(|(_, v)| v)
            .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
        encode_cell(&f.ty, v, w, depth + 1, vocab)?;
    }
    Ok(())
}

pub(crate) fn decode_document(
    fields: &[Field],
    open: bool,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let _ = (fields, open);
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let flexible = optional_count > 0 || fields.iter().any(|f| is_variable(&f.ty)) || open;
    let mut values: Vec<Option<Value>> = vec![None; fields.len()];
    // Fixed required fields decode from byte 0 in declaration order.
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && fixed_width(&f.ty).is_some() {
            values[i] = Some(decode_fixed_cell(&f.ty, r)?);
        }
    }
    let mut open_pairs: Vec<(String, Value)> = Vec::new();
    if flexible {
        let flags = r.get_u8()?;
        if flags & 0b1111_1000 != 0 {
            return Err(Error::Value(format!(
                "document: flags byte has reserved bits set ({flags:#04x})"
            )));
        }
        let bit0 = flags & 0b0000_0001 != 0;
        let bit1 = flags & 0b0000_0010 != 0;
        let bit2 = flags & 0b0000_0100 != 0;
        if bit2 && !open {
            return Err(Error::Value(
                "document: root variant segment present but the schema has no open half".into(),
            ));
        }
        let present_bits = if bit0 {
            if optional_count == 0 {
                return Err(Error::Value(
                    "document: flags bit 0 set but the schema has no optional fields".into(),
                ));
            }
            let bits = super::read_bits(r, optional_count)?;
            if optional_count < 64 && (bits >> optional_count) != 0 {
                return Err(Error::Value(
                    "document: presence bitmap has bits set above the optional field count".into(),
                ));
            }
            bits
        } else {
            0
        };
        // Optional fixed fields.
        let mut opt_bit = 0usize;
        for (i, f) in fields.iter().enumerate() {
            if f.optional {
                let present = (present_bits & (1u64 << opt_bit)) != 0;
                opt_bit += 1;
                if present && fixed_width(&f.ty).is_some() {
                    values[i] = Some(decode_fixed_cell(&f.ty, r)?);
                }
            }
        }
        if bit2 {
            let v = decode_variant(r, depth + 1, vocab)?;
            match v {
                Value::Null => {}
                Value::Map(pairs) => open_pairs = pairs,
                _ => {
                    return Err(Error::Value(
                        "document: root variant segment must be a variant map or null".into(),
                    ));
                }
            }
        }
        // Variable cells.
        let mut expected_variable = false;
        let mut opt_bit = 0usize;
        for (i, f) in fields.iter().enumerate() {
            let present = if f.optional {
                let p = (present_bits & (1u64 << opt_bit)) != 0;
                opt_bit += 1;
                p
            } else {
                true
            };
            if is_variable(&f.ty) && present {
                expected_variable = true;
                values[i] = Some(decode_cell(&f.ty, r, depth + 1, vocab)?);
            }
        }
        if bit1 != expected_variable {
            return Err(Error::Value(
                "document: flags bit 1 disagrees with the present variable fields".into(),
            ));
        }
    }
    let mut out = Vec::with_capacity(fields.len() + open_pairs.len());
    for (i, f) in fields.iter().enumerate() {
        if let Some(v) = values[i].take() {
            out.push((f.name.clone(), v));
        }
    }
    for (k, v) in open_pairs {
        out.push((k, v));
    }
    check_unique_pairs_with(&out, "duplicate field")?;
    Ok(Value::Map(out))
}

// ---------------------------------------------------------------------------------------------
// JSON boundary conversion (schema-guided)
//
// Integers outside the f64 exact-integer range (±(2^53 - 1)) are decimal text literals; numeric
// wrappers convert to their logical number first and then use the same rule. Uuids are RFC 4122
// text, typed binary cells are `<kind>:<base64>`, and variant bytes are `acc:<base64>`.
// ---------------------------------------------------------------------------------------------

fn parse_uuid_text(s: &str) -> Result<Vec<u8>, Error> {
    let mut hex = String::with_capacity(32);
    for c in s.chars() {
        if c == '-' {
            continue;
        }
        if !c.is_ascii_hexdigit() {
            return Err(Error::Value(format!("invalid uuid text {s:?}")));
        }
        hex.push(c);
    }
    if hex.len() != 32 {
        return Err(Error::Value(format!("invalid uuid text {s:?}")));
    }
    let mut out = Vec::with_capacity(16);
    for i in 0..16 {
        let byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
            .map_err(|_| Error::Value(format!("invalid uuid text {s:?}")))?;
        out.push(byte);
    }
    Ok(out)
}

fn format_uuid_text(bytes: &[u8]) -> Result<String, Error> {
    if bytes.len() != 16 {
        return Err(Error::Value(format!(
            "uuid needs 16 bytes, got {}",
            bytes.len()
        )));
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn parse_typed_bytes(v: &JsonValue, kind: &str) -> Result<Vec<u8>, Error> {
    let s = v
        .as_str()
        .ok_or_else(|| Error::Value(format!("expected a {kind}:<base64> string")))?;
    let payload = match s.split_once(':') {
        Some((prefix, rest)) if prefix == kind => rest,
        Some((prefix, _)) => {
            return Err(Error::Value(format!(
                "expected a {kind}:<base64> string, got {prefix}: prefix"
            )));
        }
        None => s,
    };
    super::base64_decode(payload)
}

fn format_scaled_decimal(scaled: i64, p: u8) -> String {
    if p == 0 {
        return scaled.to_string();
    }
    let neg = scaled < 0;
    let mut digits = (scaled as i128).abs().to_string();
    while digits.len() <= p as usize {
        digits.insert(0, '0');
    }
    let split = digits.len() - p as usize;
    let (int_part, frac_part) = digits.split_at(split);
    let frac = frac_part.trim_end_matches('0');
    let mut out = String::new();
    if neg && (int_part != "0" || !frac.is_empty()) {
        out.push('-');
    }
    out.push_str(int_part);
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

fn parse_decimal_scaled(text: &str, p: u8) -> Result<i64, Error> {
    let s = text.trim();
    if s.is_empty() {
        return Err(Error::Value("expected a decimal number".into()));
    }
    let (neg, rest) = match s.as_bytes()[0] {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let (mant, exp) = match rest.find(['e', 'E']) {
        Some(i) => {
            let exp = rest[i + 1..]
                .parse::<i32>()
                .map_err(|_| Error::Value(format!("invalid decimal number {text:?}")))?;
            (&rest[..i], exp)
        }
        None => (rest, 0),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::Value(format!("invalid decimal number {text:?}")));
    }
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    if digits.is_empty() {
        digits.push('0');
    }
    let shift = p as i32 - frac_part.len() as i32 + exp;
    if shift.unsigned_abs() > 38 {
        return Err(Error::Value(format!(
            "decimal number out of range {text:?}"
        )));
    }
    let mut val: i128 = 0;
    for b in digits.bytes() {
        val = val
            .checked_mul(10)
            .and_then(|v| v.checked_add((b - b'0') as i128))
            .ok_or_else(|| Error::Value(format!("decimal number out of range {text:?}")))?;
    }
    if shift >= 0 {
        let factor = 10i128
            .checked_pow(shift as u32)
            .ok_or_else(|| Error::Value(format!("decimal number out of range {text:?}")))?;
        val = val
            .checked_mul(factor)
            .ok_or_else(|| Error::Value(format!("decimal number out of range {text:?}")))?;
    } else {
        let div = 10i128
            .checked_pow((-shift) as u32)
            .ok_or_else(|| Error::Value(format!("decimal number out of range {text:?}")))?;
        let q = val / div;
        let r = val % div;
        val = if r * 2 >= div { q + 1 } else { q };
    }
    if neg {
        val = -val;
    }
    i64::try_from(val)
        .map_err(|_| Error::Value(format!("decimal number out of i64 range {text:?}")))
}

fn quant_to_json(scaled: i64, p: u8) -> JsonValue {
    if p == 0 {
        return json_i64(scaled);
    }
    let dec = format_scaled_decimal(scaled, p);
    if (scaled as i128).abs() <= JSON_SAFE_INT_MAX {
        if !dec.contains('.')
            && let Ok(i) = dec.parse::<i64>()
        {
            return json_i64(i);
        }
        if let Ok(f) = dec.parse::<f64>()
            && let Some(num) = Number::from_f64(f)
            && parse_decimal_scaled(&num.to_string(), p).ok() == Some(scaled)
        {
            return JsonValue::Number(num);
        }
    }
    JsonValue::String(dec)
}

fn parse_quant_json(v: &JsonValue, p: u8) -> Result<i64, Error> {
    let text = match v {
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => s.clone(),
        _ => return Err(Error::Value("expected a number".into())),
    };
    parse_decimal_scaled(&text, p)
}

pub(crate) fn json_to_native_spec(spec: &Spec, v: &JsonValue) -> Result<Value, Error> {
    Ok(match spec {
        Spec::Null => match v {
            JsonValue::Null => Value::Null,
            _ => return Err(Error::Value("expected null".into())),
        },
        Spec::Bool => match v {
            JsonValue::Bool(b) => Value::Bool(*b),
            _ => return Err(Error::Value("expected bool".into())),
        },
        Spec::U8 | Spec::U16 | Spec::U32 | Spec::U64 | Spec::Vint(_) => {
            Value::Uint(parse_json_u64(v)?)
        }
        Spec::Vocab(width) => {
            if *width <= 8 {
                Value::Uint(parse_json_u64(v)?)
            } else {
                let id = parse_json_u128(v)?;
                Value::Bytes(id.to_be_bytes().to_vec())
            }
        }
        Spec::I8 | Spec::I16 | Spec::I32 | Spec::I64 | Spec::Offset(_) => {
            Value::Int(parse_json_i64(v)?)
        }
        Spec::Quant(p) => Value::Int(parse_quant_json(v, *p)?),
        Spec::F32 | Spec::F64 => Value::Float(parse_json_f64(v)?),
        Spec::Str => match v {
            JsonValue::String(s) => Value::Str(s.clone()),
            _ => return Err(Error::Value("expected a string".into())),
        },
        Spec::Bytes => Value::Bytes(parse_typed_bytes(v, "bytes")?),
        Spec::FixedBytes(_) => Value::Bytes(parse_typed_bytes(v, "fixed_bytes")?),
        Spec::Uuid4 | Spec::Uuid7 => match v {
            JsonValue::String(s) => Value::Bytes(parse_uuid_text(s)?),
            _ => return Err(Error::Value("expected a uuid string".into())),
        },
        Spec::Variant => json_to_variant_value(v)?,
        Spec::List(inner) => match v {
            JsonValue::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(json_to_native_spec(inner, item)?);
                }
                Value::List(out)
            }
            _ => return Err(Error::Value("expected an array".into())),
        },
        Spec::Map(inner) => match v {
            JsonValue::Object(map) => {
                let mut pairs = Vec::with_capacity(map.len());
                for (k, val) in map {
                    pairs.push((k.clone(), json_to_native_spec(inner, val)?));
                }
                Value::Map(pairs)
            }
            _ => return Err(Error::Value("expected an object".into())),
        },
        Spec::Struct { fields, open } => match v {
            JsonValue::Object(map) => {
                let mut pairs = Vec::with_capacity(map.len());
                for (k, val) in map {
                    if let Some(f) = fields.iter().find(|f| f.name == *k) {
                        pairs.push((k.clone(), json_to_native_spec(&f.ty, val)?));
                    } else if *open {
                        pairs.push((k.clone(), json_to_variant_value(val)?));
                    } else {
                        return Err(Error::Value(format!("unknown field {k:?}")));
                    }
                }
                Value::Map(pairs)
            }
            _ => return Err(Error::Value("expected an object for a struct".into())),
        },
    })
}

pub(crate) fn native_to_json_spec(spec: &Spec, v: &Value) -> Result<JsonValue, Error> {
    Ok(match spec {
        Spec::Null => JsonValue::Null,
        Spec::Bool => match v {
            Value::Bool(b) => JsonValue::Bool(*b),
            _ => return Err(native_type_error("bool", v)),
        },
        Spec::U8 | Spec::U16 | Spec::U32 | Spec::U64 | Spec::Vint(_) => match v {
            Value::Uint(u) => json_u64(*u),
            _ => return Err(native_type_error("unsigned integer", v)),
        },
        Spec::Vocab(width) => match v {
            Value::Uint(u) => json_u64(*u),
            Value::Bytes(b) if *width > 8 => {
                if b.len() != 16 {
                    return Err(Error::Value(format!(
                        "vocab<16> id needs 16 bytes, got {}",
                        b.len()
                    )));
                }
                let arr: [u8; 16] = b.as_slice().try_into().map_err(|_| Error::Eof)?;
                json_u128(u128::from_be_bytes(arr))
            }
            _ => return Err(native_type_error("vocab id", v)),
        },
        Spec::I8 | Spec::I16 | Spec::I32 | Spec::I64 | Spec::Offset(_) => match v {
            Value::Int(i) => json_i64(*i),
            _ => return Err(native_type_error("signed integer", v)),
        },
        Spec::Quant(p) => match v {
            Value::Int(i) => quant_to_json(*i, *p),
            _ => return Err(native_type_error("quant (scaled i64)", v)),
        },
        Spec::F32 | Spec::F64 => match v {
            Value::Float(f) => Number::from_f64(*f)
                .map(JsonValue::Number)
                .ok_or_else(|| Error::Value("non-finite float".into()))?,
            _ => return Err(native_type_error("number", v)),
        },
        Spec::Str => match v {
            Value::Str(s) => JsonValue::String(s.clone()),
            _ => return Err(native_type_error("string", v)),
        },
        Spec::Bytes => match v {
            Value::Bytes(b) => JsonValue::String(format!("bytes:{}", super::base64_encode(b))),
            _ => return Err(native_type_error("bytes", v)),
        },
        Spec::FixedBytes(_) => match v {
            Value::Bytes(b) => {
                JsonValue::String(format!("fixed_bytes:{}", super::base64_encode(b)))
            }
            _ => return Err(native_type_error("bytes", v)),
        },
        Spec::Uuid4 | Spec::Uuid7 => match v {
            Value::Bytes(b) => JsonValue::String(format_uuid_text(b)?),
            _ => return Err(native_type_error("uuid bytes", v)),
        },
        Spec::Variant => variant_value_to_json(v)?,
        Spec::List(inner) => match v {
            Value::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(native_to_json_spec(inner, item)?);
                }
                JsonValue::Array(out)
            }
            _ => return Err(native_type_error("array", v)),
        },
        Spec::Map(inner) => match v {
            Value::Map(pairs) => {
                let mut map = Map::new();
                for (k, val) in pairs {
                    map.insert(k.clone(), native_to_json_spec(inner, val)?);
                }
                JsonValue::Object(map)
            }
            _ => return Err(native_type_error("object", v)),
        },
        Spec::Struct { fields, open } => match v {
            Value::Map(pairs) => {
                let mut map = Map::new();
                for (k, val) in pairs {
                    if let Some(f) = fields.iter().find(|f| f.name == *k) {
                        map.insert(k.clone(), native_to_json_spec(&f.ty, val)?);
                    } else if *open {
                        map.insert(k.clone(), variant_value_to_json(val)?);
                    } else {
                        return Err(Error::Value(format!("unknown field {k:?}")));
                    }
                }
                JsonValue::Object(map)
            }
            _ => return Err(native_type_error("object", v)),
        },
    })
}

fn native_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Int(_) => "signed integer",
        Value::Uint(_) => "unsigned integer",
        Value::Float(_) => "number",
        Value::Str(_) => "string",
        Value::Bytes(_) => "bytes",
        Value::List(_) => "array",
        Value::Map(_) => "object",
    }
}

fn native_type_error(expected: &str, v: &Value) -> Error {
    Error::Value(format!("expected {expected}, got {}", native_kind(v)))
}

// ---------------------------------------------------------------------------------------------
// Native value API and JSON interchange APIs
// ---------------------------------------------------------------------------------------------

/// Encode one value against a caller-supplied schema using acc's native [`crate::Value`], with no
/// schema bytes in the output. `vocab` is the read-only map-key scope for map keys and variants.
pub fn encode_value_with_spec(
    spec: &Spec,
    value: &Value,
    vocab: Option<&Vocab>,
) -> Result<Vec<u8>, Error> {
    validate_spec(spec)?;
    let mut w = Writer::new();
    match spec {
        Spec::Struct { fields, open } => encode_document(fields, *open, value, &mut w, 1, vocab)?,
        Spec::Variant => encode_variant(value, &mut w, 1, vocab)?,
        _ => encode_cell(spec, value, &mut w, 1, vocab)?,
    }
    Ok(w.into_vec())
}

/// Decode one value against a caller-supplied schema into acc's native [`crate::Value`].
pub fn decode_value_with_spec(
    spec: &Spec,
    bytes: &[u8],
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    validate_spec(spec)?;
    let mut r = Reader::new(bytes);
    let value = match spec {
        Spec::Struct { fields, open } => decode_document(fields, *open, &mut r, 1, vocab)?,
        Spec::Variant => decode_variant(&mut r, 1, vocab)?,
        _ => decode_cell(spec, &mut r, 1, vocab)?,
    };
    r.finish()?;
    Ok(value)
}

fn encode_json_fixed_cell(spec: &Spec, value: &JsonValue, w: &mut Writer) -> Result<(), Error> {
    let native = json_to_native_spec(spec, value)?;
    encode_fixed_cell(spec, &native, w)
}

fn decode_json_fixed_cell(spec: &Spec, r: &mut Reader<'_>) -> Result<JsonValue, Error> {
    let native = decode_fixed_cell(spec, r)?;
    native_to_json_spec(spec, &native)
}

struct JsonDocPlan<'a> {
    values: Vec<Option<&'a JsonValue>>,
    shape: DocumentShape,
}

fn prepare_json_doc<'a>(
    fields: &[Field],
    open: bool,
    obj: &'a Map<String, JsonValue>,
) -> Result<JsonDocPlan<'a>, Error> {
    for k in obj.keys() {
        if !open && !fields.iter().any(|f| f.name == *k) {
            return Err(Error::Value(format!("unknown field {k:?}")));
        }
    }
    let mut values: Vec<Option<&'a JsonValue>> = Vec::with_capacity(fields.len());
    for f in fields {
        let v = obj.get(&f.name);
        if v.is_none() && !f.optional {
            return Err(Error::Value(format!("missing required field {:?}", f.name)));
        }
        values.push(v);
    }
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let mut present_bits = 0u64;
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        if f.optional {
            if values[i].is_some() {
                present_bits |= 1u64 << opt_bit;
            }
            opt_bit += 1;
        }
    }
    let has_optional_present = present_bits != 0;
    let mut has_variable = false;
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        let present = if f.optional {
            let p = (present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            values[i].is_some()
        };
        if present && is_variable(&f.ty) {
            has_variable = true;
            break;
        }
    }
    let open_present = open && obj.keys().any(|k| !fields.iter().any(|f| f.name == *k));
    let flexible = optional_count > 0 || fields.iter().any(|f| is_variable(&f.ty)) || open;
    Ok(JsonDocPlan {
        values,
        shape: DocumentShape {
            optional_count,
            present_bits,
            has_optional_present,
            has_variable,
            open_present,
            flexible,
        },
    })
}

fn json_doc_payload_len_with_plan(
    fields: &[Field],
    _open: bool,
    obj: &Map<String, JsonValue>,
    plan: &JsonDocPlan<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let shape = &plan.shape;
    let mut len = 0usize;
    for f in fields {
        if !f.optional
            && let Some(width) = fixed_width(&f.ty)
        {
            len += width;
        }
    }
    if !shape.flexible {
        return Ok(len);
    }
    len += 1;
    if shape.has_optional_present {
        len += shape.optional_count.div_ceil(8);
    }
    let mut opt_bit = 0usize;
    for f in fields {
        if f.optional {
            let bit = opt_bit;
            opt_bit += 1;
            if (shape.present_bits & (1u64 << bit)) != 0
                && !is_variable(&f.ty)
                && let Some(width) = fixed_width(&f.ty)
            {
                len += width;
            }
        }
    }
    if shape.open_present {
        let mut open_len = 0usize;
        for (k, v) in obj
            .iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.name == **k))
        {
            open_len += map_key_len(k, vocab);
            open_len += variant_json_total_len(v, depth + 1, vocab)?;
        }
        len += variant_head_len(open_len) + open_len;
    }
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        let present = if f.optional {
            let p = (shape.present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if present && is_variable(&f.ty) {
            let v = plan.values[i]
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            len += json_cell_len(&f.ty, v, depth + 1, vocab)?;
        }
    }
    Ok(len)
}

fn encode_json_doc_with_plan(
    fields: &[Field],
    _open: bool,
    obj: &Map<String, JsonValue>,
    plan: &JsonDocPlan<'_>,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let shape = &plan.shape;
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && fixed_width(&f.ty).is_some() {
            let v = plan.values[i]
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            encode_json_fixed_cell(&f.ty, v, w)?;
        }
    }
    if !shape.flexible {
        return Ok(());
    }
    let flags = u8::from(shape.has_optional_present)
        | (u8::from(shape.has_variable) << 1)
        | (u8::from(shape.open_present) << 2);
    w.put_u8(flags);
    if shape.has_optional_present {
        super::write_bits(w, shape.present_bits, shape.optional_count);
    }
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        if f.optional {
            let bit = opt_bit;
            opt_bit += 1;
            if is_variable(&f.ty) || (shape.present_bits & (1u64 << bit)) == 0 {
                continue;
            }
            let v = plan.values[i]
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            encode_json_fixed_cell(&f.ty, v, w)?;
        }
    }
    if shape.open_present {
        let mut open_len = 0usize;
        for (k, v) in obj
            .iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.name == **k))
        {
            open_len += map_key_len(k, vocab);
            open_len += variant_json_total_len(v, depth + 1, vocab)?;
        }
        w.put_variant_head(V_MAP, open_len);
        for (k, v) in obj
            .iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.name == **k))
        {
            encode_map_key(k, w, vocab);
            encode_variant_json(v, w, depth + 1, vocab)?;
        }
    }
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        let present = if f.optional {
            let p = (shape.present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if !present || !is_variable(&f.ty) {
            continue;
        }
        let v =
            plan.values[i].ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
        encode_json_cell(&f.ty, v, w, depth + 1, vocab)?;
    }
    Ok(())
}

fn encode_json_doc(
    fields: &[Field],
    open: bool,
    obj: &Map<String, JsonValue>,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    let plan = prepare_json_doc(fields, open, obj)?;
    encode_json_doc_with_plan(fields, open, obj, &plan, w, depth, vocab)
}

fn decode_json_doc(
    fields: &[Field],
    open: bool,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<JsonValue, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let flexible = optional_count > 0 || fields.iter().any(|f| is_variable(&f.ty)) || open;
    let mut values: Vec<Option<JsonValue>> = vec![None; fields.len()];
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && fixed_width(&f.ty).is_some() {
            values[i] = Some(decode_json_fixed_cell(&f.ty, r)?);
        }
    }
    let mut open_pairs = Map::new();
    if flexible {
        let flags = r.get_u8()?;
        if flags & 0b1111_1000 != 0 {
            return Err(Error::Value(format!(
                "document: flags byte has reserved bits set ({flags:#04x})"
            )));
        }
        let bit0 = flags & 0b0000_0001 != 0;
        let bit1 = flags & 0b0000_0010 != 0;
        let bit2 = flags & 0b0000_0100 != 0;
        if bit2 && !open {
            return Err(Error::Value(
                "document: root variant segment present but the schema has no open half".into(),
            ));
        }
        let present_bits = if bit0 {
            if optional_count == 0 {
                return Err(Error::Value(
                    "document: flags bit 0 set but the schema has no optional fields".into(),
                ));
            }
            let bits = super::read_bits(r, optional_count)?;
            if optional_count < 64 && (bits >> optional_count) != 0 {
                return Err(Error::Value(
                    "document: presence bitmap has bits set above the optional field count".into(),
                ));
            }
            bits
        } else {
            0
        };
        let mut opt_bit = 0usize;
        for (i, f) in fields.iter().enumerate() {
            if f.optional {
                let present = (present_bits & (1u64 << opt_bit)) != 0;
                opt_bit += 1;
                if present && fixed_width(&f.ty).is_some() {
                    values[i] = Some(decode_json_fixed_cell(&f.ty, r)?);
                }
            }
        }
        if bit2 {
            let v = decode_variant_json(r, depth + 1, vocab)?;
            match v {
                JsonValue::Null => {}
                JsonValue::Object(map) => open_pairs = map,
                _ => {
                    return Err(Error::Value(
                        "document: root variant segment must be a variant map or null".into(),
                    ));
                }
            }
        }
        let mut expected_variable = false;
        let mut opt_bit = 0usize;
        for (i, f) in fields.iter().enumerate() {
            let present = if f.optional {
                let p = (present_bits & (1u64 << opt_bit)) != 0;
                opt_bit += 1;
                p
            } else {
                true
            };
            if is_variable(&f.ty) && present {
                expected_variable = true;
                values[i] = Some(decode_json_cell(&f.ty, r, depth + 1, vocab)?);
            }
        }
        if bit1 != expected_variable {
            return Err(Error::Value(
                "document: flags bit 1 disagrees with the present variable fields".into(),
            ));
        }
    }
    let mut out = Map::new();
    for (i, f) in fields.iter().enumerate() {
        if let Some(v) = values[i].take() {
            out.insert(f.name.clone(), v);
        }
    }
    for (k, v) in open_pairs {
        if out.insert(k, v).is_some() {
            return Err(Error::Value("duplicate open field".into()));
        }
    }
    Ok(JsonValue::Object(out))
}

fn json_cell_len(
    spec: &Spec,
    value: &JsonValue,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if let Some(width) = fixed_width(spec) {
        return Ok(width);
    }
    let payload_len = match spec {
        Spec::Str => match value {
            JsonValue::String(s) => s.len(),
            _ => return Err(Error::Value("expected a string".into())),
        },
        Spec::Bytes => parse_typed_bytes(value, "bytes")?.len(),
        Spec::Vint(width) => {
            let u = parse_json_u64(value)?;
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            return Ok(varint_len(u));
        }
        Spec::List(inner) => match value {
            JsonValue::Array(items) => {
                if let Some(width) = fixed_width(inner) {
                    if width == 0 {
                        return Err(Error::Value(
                            "list<null> has no per-element width to count elements".into(),
                        ));
                    }
                    items.len() * width
                } else {
                    let mut p = 0usize;
                    for item in items {
                        p += json_cell_len(inner, item, depth + 1, vocab)?;
                    }
                    p
                }
            }
            _ => return Err(Error::Value("expected an array".into())),
        },
        Spec::Map(inner) => match value {
            JsonValue::Object(map) => {
                let mut p = 0usize;
                for (k, v) in map {
                    p += map_key_len(k, vocab);
                    p += json_cell_len(inner, v, depth + 1, vocab)?;
                }
                p
            }
            _ => return Err(Error::Value("expected an object".into())),
        },
        Spec::Struct { fields, open } => match value {
            JsonValue::Object(obj) => {
                let plan = prepare_json_doc(fields, *open, obj)?;
                let n =
                    json_doc_payload_len_with_plan(fields, *open, obj, &plan, depth + 1, vocab)?;
                return Ok(varint_len(n as u64) + n);
            }
            _ => return Err(Error::Value("expected an object for a struct".into())),
        },
        Spec::Variant => return variant_json_total_len(value, depth, vocab),
        _ => return Err(Error::Value("schema: not a variable-width kind".into())),
    };
    Ok(varint_len(payload_len as u64) + payload_len)
}

fn encode_json_cell(
    spec: &Spec,
    value: &JsonValue,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        return encode_json_fixed_cell(spec, value, w);
    }
    match spec {
        Spec::Str => match value {
            JsonValue::String(s) => {
                w.put_usize(s.len());
                w.put_raw(s.as_bytes());
                Ok(())
            }
            _ => Err(Error::Value("expected a string".into())),
        },
        Spec::Bytes => {
            let bytes = parse_typed_bytes(value, "bytes")?;
            w.put_usize(bytes.len());
            w.put_raw(&bytes);
            Ok(())
        }
        Spec::Vint(width) => {
            let u = parse_json_u64(value)?;
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            w.put_varint(u);
            Ok(())
        }
        Spec::List(inner) => match value {
            JsonValue::Array(items) => {
                let payload_len = if let Some(width) = fixed_width(inner) {
                    if width == 0 {
                        return Err(Error::Value(
                            "list<null> has no per-element width to count elements".into(),
                        ));
                    }
                    items.len() * width
                } else {
                    let mut p = 0usize;
                    for item in items {
                        p += json_cell_len(inner, item, depth + 1, vocab)?;
                    }
                    p
                };
                w.put_usize(payload_len);
                if fixed_width(inner).is_some() {
                    for item in items {
                        encode_json_fixed_cell(inner, item, w)?;
                    }
                } else {
                    for item in items {
                        encode_json_cell(inner, item, w, depth + 1, vocab)?;
                    }
                }
                Ok(())
            }
            _ => Err(Error::Value("expected an array".into())),
        },
        Spec::Map(inner) => match value {
            JsonValue::Object(map) => {
                let mut payload_len = 0usize;
                for (k, v) in map {
                    payload_len += map_key_len(k, vocab);
                    payload_len += json_cell_len(inner, v, depth + 1, vocab)?;
                }
                w.put_usize(payload_len);
                for (k, v) in map {
                    encode_map_key(k, w, vocab);
                    encode_json_cell(inner, v, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            _ => Err(Error::Value("expected an object".into())),
        },
        Spec::Struct { fields, open } => match value {
            JsonValue::Object(obj) => {
                let plan = prepare_json_doc(fields, *open, obj)?;
                let doc_len =
                    json_doc_payload_len_with_plan(fields, *open, obj, &plan, depth + 1, vocab)?;
                w.put_usize(doc_len);
                encode_json_doc_with_plan(fields, *open, obj, &plan, w, depth + 1, vocab)
            }
            _ => Err(Error::Value("expected an object for a struct".into())),
        },
        Spec::Variant => encode_variant_json(value, w, depth, vocab),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

fn decode_json_cell(
    spec: &Spec,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<JsonValue, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        return decode_json_fixed_cell(spec, r);
    }
    match spec {
        Spec::Str => Ok(JsonValue::String(r.get_str()?)),
        Spec::Bytes => {
            let n = r.get_usize()?;
            let bytes = r.get_slice(n)?;
            Ok(JsonValue::String(format!(
                "bytes:{}",
                super::base64_encode(bytes)
            )))
        }
        Spec::Vint(width) => {
            let u = r.get_varint()?;
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            Ok(json_u64(u))
        }
        Spec::List(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let mut items = Vec::new();
            if fixed_width(inner).is_some() {
                while pr.remaining() > 0 {
                    items.push(decode_json_fixed_cell(inner, &mut pr)?);
                }
            } else {
                while pr.remaining() > 0 {
                    items.push(decode_json_cell(inner, &mut pr, depth + 1, vocab)?);
                }
            }
            pr.finish()?;
            Ok(JsonValue::Array(items))
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let mut map = Map::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                if map.contains_key(&key) {
                    return Err(Error::Value(format!("duplicate map key {key:?}")));
                }
                let val = decode_json_cell(inner, &mut pr, depth + 1, vocab)?;
                map.insert(key, val);
            }
            pr.finish()?;
            Ok(JsonValue::Object(map))
        }
        Spec::Struct { fields, open } => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            let value = decode_json_doc(fields, *open, &mut pr, depth + 1, vocab)?;
            pr.finish()?;
            Ok(value)
        }
        Spec::Variant => decode_variant_json(r, depth, vocab),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

/// Encode one value from its JSON interchange form against a caller-supplied schema.
pub fn encode_with_spec(
    spec: &Spec,
    value: &JsonValue,
    vocab: Option<&Vocab>,
) -> Result<Vec<u8>, Error> {
    validate_spec(spec)?;
    let mut w = Writer::new();
    match spec {
        Spec::Struct { fields, open } => match value {
            JsonValue::Object(obj) => encode_json_doc(fields, *open, obj, &mut w, 1, vocab)?,
            _ => return Err(Error::Value("expected an object for a struct".into())),
        },
        Spec::Variant => encode_variant_json(value, &mut w, 1, vocab)?,
        _ => encode_json_cell(spec, value, &mut w, 1, vocab)?,
    }
    Ok(w.into_vec())
}

/// Decode one value against a caller-supplied schema into its JSON interchange form.
pub fn decode_with_spec(
    spec: &Spec,
    bytes: &[u8],
    vocab: Option<&Vocab>,
) -> Result<JsonValue, Error> {
    validate_spec(spec)?;
    let mut r = Reader::new(bytes);
    let value = match spec {
        Spec::Struct { fields, open } => decode_json_doc(fields, *open, &mut r, 1, vocab)?,
        Spec::Variant => decode_variant_json(&mut r, 1, vocab)?,
        _ => decode_json_cell(spec, &mut r, 1, vocab)?,
    };
    r.finish()?;
    Ok(value)
}

// ---------------------------------------------------------------------------------------------
// Typed collection (TypedRecords is the array case over a struct schema)
// ---------------------------------------------------------------------------------------------

/// A record batch whose schema travels in its header: a typed `array` collection over a
/// `struct` schema. Each row is a JSON object keyed by the top-level struct's field names.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedRecords {
    pub schema: Spec,
    pub rows: Vec<JsonValue>,
}

fn top_fields(schema: &Spec) -> Result<(&[Field], bool), Error> {
    match schema {
        Spec::Struct { fields, open } => Ok((fields.as_slice(), *open)),
        _ => Err(Error::Value(
            "typed records: the top-level schema must be a struct".into(),
        )),
    }
}

impl TypedRecords {
    fn encode_rows(
        &self,
        w: &mut Writer,
        schema_writer: impl FnOnce(&mut Writer) -> Result<(), Error>,
        vocab: Option<&Vocab>,
    ) -> Result<(), Error> {
        let (fields, open) = top_fields(&self.schema)?;
        schema_writer(w)?;
        w.put_u8(CONTAINER_ARRAY);
        let mut elements = Writer::new();
        let row_spec = Spec::Struct {
            fields: fields.to_vec(),
            open,
        };
        for row in &self.rows {
            encode_json_cell(&row_spec, row, &mut elements, 1, vocab)?;
        }
        w.put_usize(elements.as_slice().len());
        w.put_raw(elements.as_slice());
        Ok(())
    }

    fn decode_rows(
        &self,
        r: &mut Reader<'_>,
        schema: Spec,
        vocab: Option<&Vocab>,
    ) -> Result<TypedRecords, Error> {
        let (fields, open) = top_fields(&schema)?;
        let container = r.get_u8()?;
        if container != CONTAINER_ARRAY {
            return Err(Error::Value(format!(
                "typed records: expected the array container kind byte {CONTAINER_ARRAY:#04x}, got {container:#04x}"
            )));
        }
        let len = r.get_usize()?;
        let payload = r.get_slice(len)?;
        let mut pr = Reader::new(payload);
        let row_spec = Spec::Struct {
            fields: fields.to_vec(),
            open,
        };
        let mut rows = Vec::new();
        while pr.remaining() > 0 {
            rows.push(decode_json_cell(&row_spec, &mut pr, 1, vocab)?);
        }
        pr.finish()?;
        Ok(TypedRecords { schema, rows })
    }

    /// Encode with map keys resolved read-only under vocabulary scope `id` (ADR-0003/0012).
    pub fn encode_with_vocab(
        &self,
        w: &mut Writer,
        vocabs: &Vocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        let vocab = vocabs
            .get(id)
            .ok_or_else(|| crate::vocab::scope_error(id))?;
        self.encode_rows(w, |w| self.schema.encode(w), Some(vocab))
    }

    /// Decode a batch encoded by [`TypedRecords::encode_with_vocab`] under scope `id`.
    pub fn decode_with_vocab(
        r: &mut Reader<'_>,
        vocabs: &Vocabs,
        id: VocabId,
    ) -> Result<Self, Error> {
        let schema = Spec::decode(r)?;
        let vocab = vocabs
            .get(id)
            .ok_or_else(|| crate::vocab::scope_error(id))?;
        let empty = TypedRecords {
            schema: schema.clone(),
            rows: Vec::new(),
        };
        empty.decode_rows(r, schema, Some(vocab))
    }

    /// Encode with nested compound schema nodes referenced through the schema vocabulary.
    pub fn encode_with_schema_vocab(
        &self,
        w: &mut Writer,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        let _ = top_fields(&self.schema)?;
        self.encode_rows(
            w,
            |w| self.schema.encode_with_schema_vocab(w, schemas, id),
            None,
        )
    }

    /// Decode a batch encoded by [`TypedRecords::encode_with_schema_vocab`].
    pub fn decode_with_schema_vocab(
        r: &mut Reader<'_>,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<Self, Error> {
        let schema = Spec::decode_with_schema_vocab(r, schemas, id)?;
        let empty = TypedRecords {
            schema: schema.clone(),
            rows: Vec::new(),
        };
        empty.decode_rows(r, schema, None)
    }
}

impl Encode for TypedRecords {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        self.encode_rows(w, |w| self.schema.encode(w), None)
    }
}

impl Decode for TypedRecords {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let schema = Spec::decode(r)?;
        let empty = TypedRecords {
            schema: schema.clone(),
            rows: Vec::new(),
        };
        empty.decode_rows(r, schema, None)
    }
}

// ---------------------------------------------------------------------------------------------
// Direct Rust-type encoding for the v10 typed layout
//
// The `AccTyped` derive generates `TypedDocument` (a root struct document) and `TypedCell`
// (the same struct as a nested `[payload_len][document]` cell). Rust field values are written
// directly into the destination `Writer`; no JSON tree and no `acc::Value` tree is built.
// Container cells reserve one byte for `payload_len`, write children directly, then fill the
// vint in place (widening with one in-place shift only when the payload exceeds 127 bytes).
// ---------------------------------------------------------------------------------------------

/// A Rust value that encodes as one v10 typed cell (fixed cell, variable cell, or nested struct).
pub trait TypedCell: Sized {
    /// Fixed encoded width, or `None` for a self-delimiting variable cell.
    const FIXED_WIDTH: Option<usize>;
    /// The schema node this Rust type maps to.
    fn typed_spec() -> Spec;
    /// Write one cell. Fixed kinds write their raw bytes; variable kinds write their complete
    /// self-delimiting cell (including any `payload_len` / length prefix).
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error>;
    /// Read one cell.
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error>;
}

/// A Rust struct that encodes as a root v10 struct document (no outer `payload_len` frame).
pub trait TypedDocument: Sized {
    /// The generated struct schema.
    fn typed_spec() -> Spec;
    /// Write this document's regions (`fixed | flags | bitmap | optional fixed | variable cells`).
    fn encode_typed_document(&self, w: &mut Writer, depth: usize) -> Result<(), Error>;
    /// Read a document body from `r`.
    fn decode_typed_document(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error>;
}

/// Encode a generated Rust document as an unframed v10 typed document.
pub fn encode_typed_bytes<T: TypedDocument>(value: &T) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    value.encode_typed_document(&mut w, 1)?;
    Ok(w.into_vec())
}

/// Decode an unframed v10 typed document into its Rust type.
pub fn decode_typed_bytes<T: TypedDocument>(bytes: &[u8]) -> Result<T, Error> {
    let mut r = Reader::new(bytes);
    let value = T::decode_typed_document(&mut r, 1)?;
    r.finish()?;
    Ok(value)
}

/// Encode one nested struct document as `[payload_len vint][document]` (the `TypedCell` form).
pub fn encode_typed_document_cell<T: TypedDocument>(
    value: &T,
    w: &mut Writer,
    depth: usize,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let pos = w.reserve_payload_len();
    value.encode_typed_document(w, depth + 1)?;
    w.finish_payload_len(pos)
}

/// Decode one nested struct document cell `[payload_len vint][document]`.
pub fn decode_typed_document_cell<T: TypedDocument>(
    r: &mut Reader<'_>,
    depth: usize,
) -> Result<T, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let len = r.get_usize()?;
    let payload = r.get_slice(len)?;
    let mut pr = Reader::new(payload);
    let value = T::decode_typed_document(&mut pr, depth + 1)?;
    pr.finish()?;
    Ok(value)
}

impl TypedCell for bool {
    const FIXED_WIDTH: Option<usize> = Some(1);
    fn typed_spec() -> Spec {
        Spec::Bool
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_u8(u8::from(*self));
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        match r.get_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(Error::Value(format!("invalid bool byte {b:#04x}"))),
        }
    }
}

macro_rules! typed_unsigned {
    ($($t:ty => $spec:ident, $width:expr;)*) => {$(
        impl TypedCell for $t {
            const FIXED_WIDTH: Option<usize> = Some($width);
            fn typed_spec() -> Spec {
                Spec::$spec
            }
            fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
                w.put_raw(&self.to_be_bytes());
                Ok(())
            }
            fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
                let bytes = r.get_slice($width)?;
                let arr: [u8; $width] = bytes.try_into().map_err(|_| Error::Eof)?;
                Ok(<$t>::from_be_bytes(arr))
            }
        }
    )*};
}
typed_unsigned!(u16 => U16, 2; u32 => U32, 4; u64 => U64, 8;);

impl TypedCell for u8 {
    const FIXED_WIDTH: Option<usize> = Some(1);
    fn typed_spec() -> Spec {
        Spec::U8
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_u8(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        r.get_u8()
    }
}

macro_rules! typed_signed {
    ($($t:ty => $spec:ident, $width:expr;)*) => {$(
        impl TypedCell for $t {
            const FIXED_WIDTH: Option<usize> = Some($width);
            fn typed_spec() -> Spec {
                Spec::$spec
            }
            fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
                w.put_raw(&self.to_be_bytes());
                Ok(())
            }
            fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
                let bytes = r.get_slice($width)?;
                let arr: [u8; $width] = bytes.try_into().map_err(|_| Error::Eof)?;
                Ok(<$t>::from_be_bytes(arr))
            }
        }
    )*};
}
typed_signed!(i8 => I8, 1; i16 => I16, 2; i32 => I32, 4; i64 => I64, 8;);

impl TypedCell for f32 {
    const FIXED_WIDTH: Option<usize> = Some(4);
    fn typed_spec() -> Spec {
        Spec::F32
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        if !self.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        w.put_f32_be(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        let f = r.get_f32_be()?;
        if !f.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        Ok(f)
    }
}

impl TypedCell for f64 {
    const FIXED_WIDTH: Option<usize> = Some(8);
    fn typed_spec() -> Spec {
        Spec::F64
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        if !self.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        w.put_f64_be(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        let f = r.get_f64_be()?;
        if !f.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        Ok(f)
    }
}

impl TypedCell for String {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Str
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_str(self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        r.get_str()
    }
}

impl<T: TypedCell> TypedCell for Vec<T> {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::List(Box::new(T::typed_spec()))
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let pos = w.reserve_payload_len();
        for item in self {
            item.encode_typed_cell(w, depth + 1)?;
        }
        w.finish_payload_len(pos)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let len = r.get_usize()?;
        let payload = r.get_slice(len)?;
        let mut pr = Reader::new(payload);
        let mut out = Vec::new();
        if let Some(width) = T::FIXED_WIDTH {
            if width == 0 {
                return Err(Error::Value(
                    "list<null> has no per-element width to count elements".into(),
                ));
            }
            out.reserve(len / width);
        }
        while pr.remaining() > 0 {
            out.push(T::decode_typed_cell(&mut pr, depth + 1)?);
        }
        pr.finish()?;
        Ok(out)
    }
}

impl<V: TypedCell> TypedCell for BTreeMap<String, V> {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Map(Box::new(V::typed_spec()))
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let pos = w.reserve_payload_len();
        for (k, v) in self {
            encode_map_key(k, w, None);
            v.encode_typed_cell(w, depth + 1)?;
        }
        w.finish_payload_len(pos)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let len = r.get_usize()?;
        let payload = r.get_slice(len)?;
        let mut pr = Reader::new(payload);
        let mut out = BTreeMap::new();
        while pr.remaining() > 0 {
            let key = decode_map_key(&mut pr, None)?;
            if out.contains_key(&key) {
                return Err(Error::Value(format!("duplicate map key {key:?}")));
            }
            let val = V::decode_typed_cell(&mut pr, depth + 1)?;
            out.insert(key, val);
        }
        pr.finish()?;
        Ok(out)
    }
}

impl TypedCell for Value {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Variant
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        encode_variant(self, w, depth, None)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        decode_variant(r, depth, None)
    }
}

// ---------------------------------------------------------------------------------------------
// Profile-aware typed encoding (`TypedCellFor<P>` / `TypedDocumentFor<P>`)
//
// A profile is a zero-sized marker type carrying compile-time encoding knobs. The default
// `FixedProfile` is the existing `AccTyped` layout; `VintProfile` maps the unsigned integer
// cells whose width has a schema vint kind (u16/u32/u64) to `Spec::Vint(W)` variable cells.
// Profiles are compile-time only: callers pick one through `encode_typed_bytes_as` or the
// per-document helper methods generated by `#[acc(profile = "fixed")]` /
// `#[acc(profile = "compact")]`.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntEncoding {
    Fixed,
    Vint,
}

/// A compile-time encoding profile. Only `INT_ENCODING` exists today; new knobs extend this
/// trait without changing the wire format.
pub trait TypedProfile {
    const INT_ENCODING: IntEncoding;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FixedProfile;
impl TypedProfile for FixedProfile {
    const INT_ENCODING: IntEncoding = IntEncoding::Fixed;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VintProfile;
impl TypedProfile for VintProfile {
    const INT_ENCODING: IntEncoding = IntEncoding::Vint;
}

/// One typed cell encoded under profile `P`.
pub trait TypedCellFor<P: TypedProfile>: Sized {
    const FIXED_WIDTH: Option<usize>;
    fn typed_spec() -> Spec;
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error>;
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error>;
}

/// One root struct document encoded under profile `P`.
pub trait TypedDocumentFor<P: TypedProfile>: Sized {
    fn typed_spec() -> Spec;
    fn encode_typed_document(&self, w: &mut Writer, depth: usize) -> Result<(), Error>;
    fn decode_typed_document(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error>;
}

/// Encode a document under profile `P`.
pub fn encode_typed_bytes_as<T: TypedDocumentFor<P>, P: TypedProfile>(
    value: &T,
) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    value.encode_typed_document(&mut w, 1)?;
    Ok(w.into_vec())
}

/// Decode a document under profile `P`.
pub fn decode_typed_bytes_as<T: TypedDocumentFor<P>, P: TypedProfile>(
    bytes: &[u8],
) -> Result<T, Error> {
    let mut r = Reader::new(bytes);
    let value = T::decode_typed_document(&mut r, 1)?;
    r.finish()?;
    Ok(value)
}

/// Encode one nested struct document cell under profile `P`.
pub fn encode_typed_document_cell_as<T: TypedDocumentFor<P>, P: TypedProfile>(
    value: &T,
    w: &mut Writer,
    depth: usize,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let pos = w.reserve_payload_len();
    value.encode_typed_document(w, depth + 1)?;
    w.finish_payload_len(pos)
}

/// Decode one nested struct document cell under profile `P`.
pub fn decode_typed_document_cell_as<T: TypedDocumentFor<P>, P: TypedProfile>(
    r: &mut Reader<'_>,
    depth: usize,
) -> Result<T, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let len = r.get_usize()?;
    let payload = r.get_slice(len)?;
    let mut pr = Reader::new(payload);
    let value = T::decode_typed_document(&mut pr, depth + 1)?;
    pr.finish()?;
    Ok(value)
}

impl<P: TypedProfile> TypedCellFor<P> for bool {
    const FIXED_WIDTH: Option<usize> = Some(1);
    fn typed_spec() -> Spec {
        Spec::Bool
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_u8(u8::from(*self));
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        match r.get_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(Error::Value(format!("invalid bool byte {b:#04x}"))),
        }
    }
}

impl<P: TypedProfile> TypedCellFor<P> for u8 {
    const FIXED_WIDTH: Option<usize> = Some(1);
    fn typed_spec() -> Spec {
        Spec::U8
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_u8(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        r.get_u8()
    }
}

macro_rules! profile_typed_unsigned {
    ($($t:ty => $fixed:ident, $vint_w:expr, $width:expr;)*) => {$(
        impl<P: TypedProfile> TypedCellFor<P> for $t {
            const FIXED_WIDTH: Option<usize> = match P::INT_ENCODING {
                IntEncoding::Fixed => Some($width),
                IntEncoding::Vint => None,
            };
            fn typed_spec() -> Spec {
                match P::INT_ENCODING {
                    IntEncoding::Fixed => Spec::$fixed,
                    IntEncoding::Vint => Spec::Vint($vint_w),
                }
            }
            fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
                match P::INT_ENCODING {
                    IntEncoding::Fixed => {
                        w.put_raw(&self.to_be_bytes());
                        Ok(())
                    }
                    IntEncoding::Vint => {
                        w.put_varint(*self as u64);
                        Ok(())
                    }
                }
            }
            fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
                match P::INT_ENCODING {
                    IntEncoding::Fixed => {
                        let bytes = r.get_slice($width)?;
                        let arr: [u8; $width] = bytes.try_into().map_err(|_| Error::Eof)?;
                        Ok(<$t>::from_be_bytes(arr))
                    }
                    IntEncoding::Vint => {
                        let v = r.get_varint()?;
                        <$t>::try_from(v).map_err(|_| {
                            Error::Value(format!("{} out of range for {}", v, stringify!($t)))
                        })
                    }
                }
            }
        }
    )*};
}
profile_typed_unsigned!(u16 => U16, 2, 2; u32 => U32, 4, 4; u64 => U64, 8, 8;);

macro_rules! profile_typed_fixed {
    ($($t:ty => $spec:ident, $width:expr;)*) => {$(
        impl<P: TypedProfile> TypedCellFor<P> for $t {
            const FIXED_WIDTH: Option<usize> = Some($width);
            fn typed_spec() -> Spec {
                Spec::$spec
            }
            fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
                w.put_raw(&self.to_be_bytes());
                Ok(())
            }
            fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
                let bytes = r.get_slice($width)?;
                let arr: [u8; $width] = bytes.try_into().map_err(|_| Error::Eof)?;
                Ok(<$t>::from_be_bytes(arr))
            }
        }
    )*};
}
profile_typed_fixed!(
    i8 => I8, 1; i16 => I16, 2; i32 => I32, 4; i64 => I64, 8;
);

impl<P: TypedProfile> TypedCellFor<P> for f32 {
    const FIXED_WIDTH: Option<usize> = Some(4);
    fn typed_spec() -> Spec {
        Spec::F32
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        if !self.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        w.put_f32_be(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        let f = r.get_f32_be()?;
        if !f.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        Ok(f)
    }
}

impl<P: TypedProfile> TypedCellFor<P> for f64 {
    const FIXED_WIDTH: Option<usize> = Some(8);
    fn typed_spec() -> Spec {
        Spec::F64
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        if !self.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        w.put_f64_be(*self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        let f = r.get_f64_be()?;
        if !f.is_finite() {
            return Err(Error::Value("non-finite float".into()));
        }
        Ok(f)
    }
}

impl<P: TypedProfile> TypedCellFor<P> for String {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Str
    }
    fn encode_typed_cell(&self, w: &mut Writer, _depth: usize) -> Result<(), Error> {
        w.put_str(self);
        Ok(())
    }
    fn decode_typed_cell(r: &mut Reader<'_>, _depth: usize) -> Result<Self, Error> {
        r.get_str()
    }
}

impl<P: TypedProfile, T: TypedCellFor<P>> TypedCellFor<P> for Vec<T> {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::List(Box::new(T::typed_spec()))
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let pos = w.reserve_payload_len();
        for item in self {
            item.encode_typed_cell(w, depth + 1)?;
        }
        w.finish_payload_len(pos)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let len = r.get_usize()?;
        let payload = r.get_slice(len)?;
        let mut pr = Reader::new(payload);
        let mut out = Vec::new();
        if let Some(width) = T::FIXED_WIDTH {
            if width == 0 {
                return Err(Error::Value(
                    "list<null> has no per-element width to count elements".into(),
                ));
            }
            out.reserve(len / width);
        }
        while pr.remaining() > 0 {
            out.push(T::decode_typed_cell(&mut pr, depth + 1)?);
        }
        pr.finish()?;
        Ok(out)
    }
}

impl<P: TypedProfile, V: TypedCellFor<P>> TypedCellFor<P> for BTreeMap<String, V> {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Map(Box::new(V::typed_spec()))
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let pos = w.reserve_payload_len();
        for (k, v) in self {
            encode_map_key(k, w, None);
            v.encode_typed_cell(w, depth + 1)?;
        }
        w.finish_payload_len(pos)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
        }
        let len = r.get_usize()?;
        let payload = r.get_slice(len)?;
        let mut pr = Reader::new(payload);
        let mut out = BTreeMap::new();
        while pr.remaining() > 0 {
            let key = decode_map_key(&mut pr, None)?;
            if out.contains_key(&key) {
                return Err(Error::Value(format!("duplicate map key {key:?}")));
            }
            let val = V::decode_typed_cell(&mut pr, depth + 1)?;
            out.insert(key, val);
        }
        pr.finish()?;
        Ok(out)
    }
}

impl<P: TypedProfile> TypedCellFor<P> for Value {
    const FIXED_WIDTH: Option<usize> = None;
    fn typed_spec() -> Spec {
        Spec::Variant
    }
    fn encode_typed_cell(&self, w: &mut Writer, depth: usize) -> Result<(), Error> {
        encode_variant(self, w, depth, None)
    }
    fn decode_typed_cell(r: &mut Reader<'_>, depth: usize) -> Result<Self, Error> {
        decode_variant(r, depth, None)
    }
}
