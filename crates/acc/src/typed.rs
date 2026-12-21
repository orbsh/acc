//! Schema-bearing typed records (ADR-0002).
//!
//! A batch is `[schema][row count][row]*`. The schema is a `Spec` tree encoded as a first-class
//! acc value: tag 0 followed by the compact schema grammar (kind bytes, field names, an optional
//! bit on struct field kinds; kind 10 is a reference into a caller-owned schema vocabulary,
//! ADR-0007). Rows are JSON objects keyed by field name, written positionally in declaration
//! order with no per-cell type tag, and every struct carries a presence bitmap over its optional
//! fields.

use serde_json::{Map, Number, Value};
use std::collections::BTreeSet;

use super::schema_vocab::{SchemaVocab, SchemaVocabs};
use super::{
    Decode, Encode, Error, Reader, TAG_SCHEMA, Vocab, VocabId, Vocabs, Writer, decode_value,
    decode_value_vocab, encode_value, encode_value_vocab, read_bits, write_bits,
};

const KIND_NULL: u8 = 0;
const KIND_BOOL: u8 = 1;
const KIND_INT: u8 = 2;
const KIND_UINT: u8 = 3;
const KIND_FLOAT: u8 = 4;
const KIND_STR: u8 = 5;
const KIND_DYNAMIC: u8 = 6;
const KIND_LIST: u8 = 7;
const KIND_MAP: u8 = 8;
const KIND_STRUCT: u8 = 9;
/// A reference to a schema in the declared schema vocabulary: a varint id follows (ADR-0007).
const KIND_REF: u8 = 10;
/// Transparent bytes: schema carries a width code (`0` variable-length with a length prefix,
/// `n+1` fixed `n` bytes with no prefix). acc never interprets the content.
const KIND_BYTES: u8 = 11;
/// Bit 7 of a struct field's kind byte marks the field optional; the low 7 bits are the kind id.
const OPTIONAL_BIT: u8 = 0x80;

fn kind_id(spec: &Spec) -> u8 {
    match spec {
        Spec::Null => KIND_NULL,
        Spec::Bool => KIND_BOOL,
        Spec::Int => KIND_INT,
        Spec::Uint => KIND_UINT,
        Spec::Float => KIND_FLOAT,
        Spec::Str => KIND_STR,
        Spec::Dynamic => KIND_DYNAMIC,
        Spec::List(_) => KIND_LIST,
        Spec::Map(_) => KIND_MAP,
        Spec::Struct(_) => KIND_STRUCT,
        Spec::Bytes(_) => KIND_BYTES,
    }
}

/// Maximum nesting depth of a schema tree and of the values that follow it.
pub const MAX_DEPTH: usize = 64;

/// One field of a `struct`: a name, a kind and whether it is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: Spec,
    pub optional: bool,
}

/// A runtime type descriptor. Encoded as a generic acc value:
///
/// - simple kinds are strings: `"null"`, `"bool"`, `"int"`, `"uint"`, `"float"`, `"str"`, `"dyn"`;
/// - `{"list": <spec>}`, `{"map": <spec>}` (string keys);
/// - `{"struct": [{"name": <str>, "type": <spec>, "optional": true}...]}` (`optional` only when true).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    Null,
    Bool,
    /// Signed integer: zigzag varint.
    Int,
    /// Unsigned integer: prefix-monotonic varint. (ADR-0011)
    Uint,
    /// f64 little-endian.
    Float,
    /// Length varint plus UTF-8 bytes.
    Str,
    /// Transparent bytes. `None` = variable length (varint prefix + bytes); `Some(n)` = fixed
    /// `n` bytes at the position the schema gives, with no prefix. acc does not interpret content;
    /// the consumer owns the type. JSON cells hold standard base64.
    Bytes(Option<usize>),
    /// The generic value layer, type tag included.
    Dynamic,
    List(Box<Spec>),
    /// String keys, values of the inner spec.
    Map(Box<Spec>),
    Struct(Vec<Field>),
}

impl Spec {
    /// Render the descriptor as a generic value.
    pub fn to_value(&self) -> Result<Value, Error> {
        self.to_value_at(1)
    }

    fn to_value_at(&self, depth: usize) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
        }
        Ok(match self {
            Spec::Null => Value::String("null".into()),
            Spec::Bool => Value::String("bool".into()),
            Spec::Int => Value::String("int".into()),
            Spec::Uint => Value::String("uint".into()),
            Spec::Float => Value::String("float".into()),
            Spec::Str => Value::String("str".into()),
            Spec::Bytes(None) => Value::String("bytes".into()),
            Spec::Bytes(Some(n)) => {
                let mut m = Map::new();
                m.insert("bytes".into(), Value::Number(Number::from(*n as u64)));
                Value::Object(m)
            }
            Spec::Dynamic => Value::String("dyn".into()),
            Spec::List(inner) => {
                let mut m = Map::new();
                m.insert("list".into(), inner.to_value_at(depth + 1)?);
                Value::Object(m)
            }
            Spec::Map(inner) => {
                let mut m = Map::new();
                m.insert("map".into(), inner.to_value_at(depth + 1)?);
                Value::Object(m)
            }
            Spec::Struct(fields) => {
                check_fields(fields)?;
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    let mut m = Map::new();
                    m.insert("name".into(), Value::String(f.name.clone()));
                    m.insert("type".into(), f.ty.to_value_at(depth + 1)?);
                    if f.optional {
                        m.insert("optional".into(), Value::Bool(true));
                    }
                    out.push(Value::Object(m));
                }
                let mut root = Map::new();
                root.insert("struct".into(), Value::Array(out));
                Value::Object(root)
            }
        })
    }

    /// Read a descriptor from a generic value.
    pub fn from_value(v: &Value) -> Result<Spec, Error> {
        Self::from_value_at(v, 1)
    }

    fn from_value_at(v: &Value, depth: usize) -> Result<Spec, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
        }
        match v {
            Value::String(s) => match s.as_str() {
                "null" => Ok(Spec::Null),
                "bool" => Ok(Spec::Bool),
                "int" => Ok(Spec::Int),
                "uint" => Ok(Spec::Uint),
                "float" => Ok(Spec::Float),
                "str" => Ok(Spec::Str),
                "bytes" => Ok(Spec::Bytes(None)),
                "dyn" => Ok(Spec::Dynamic),
                other => Err(Error::Value(format!("schema: unknown type {other:?}"))),
            },
            Value::Object(map) => {
                if map.len() != 1 {
                    return Err(Error::Value(
                        "schema: a compound descriptor names exactly one kind".into(),
                    ));
                }
                let Some((kind, body)) = map.iter().next() else {
                    return Err(Error::Value("schema: empty descriptor".into()));
                };
                match kind.as_str() {
                    "list" => Ok(Spec::List(Box::new(Spec::from_value_at(body, depth + 1)?))),
                    "map" => Ok(Spec::Map(Box::new(Spec::from_value_at(body, depth + 1)?))),
                    "bytes" => {
                        let n = body.as_u64().ok_or_else(|| {
                            Error::Value("schema: \"bytes\" width must be an unsigned integer".into())
                        })?;
                        Ok(Spec::Bytes(Some(usize::try_from(n).map_err(|_| {
                            Error::Value("schema: bytes width overflows usize".into())
                        })?)))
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
                        check_fields(&fields)?;
                        Ok(Spec::Struct(fields))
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

impl Encode for Spec {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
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
    /// match a table entry of the declared schema-vocabulary scope (ADR-0007). Scalars are never
    /// referenced (a ref is two bytes, a scalar is one).
    pub fn encode_with_schema_vocab(
        &self,
        w: &mut Writer,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        let vocab = schemas
            .get(id)
            .ok_or_else(|| super::vocab::scope_error(id))?;
        w.put_u8(TAG_SCHEMA);
        write_spec(self, false, w, 1, Some(vocab), false)
    }

    /// Decode a schema that may contain references (kind 10), resolving them in the declared
    /// schema-vocabulary scope. The root may be a reference too; the encoder only writes refs
    /// for nested nodes, so a root ref is accepted from foreign producers.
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

pub(crate) fn validate_spec(spec: &Spec) -> Result<(), Error> {
    validate_spec_at(spec, 1)
}

fn validate_spec_at(spec: &Spec, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("schema: nesting exceeds {MAX_DEPTH}")));
    }
    match spec {
        Spec::List(inner) | Spec::Map(inner) => validate_spec_at(inner, depth + 1),
        Spec::Struct(fields) => {
            check_fields(fields)?;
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
        Spec::Struct(fields) => {
            1 + fields.iter().map(|f| spec_depth(&f.ty)).max().unwrap_or(0)
        }
        _ => 1,
    }
}

fn is_compound(spec: &Spec) -> bool {
    matches!(spec, Spec::List(_) | Spec::Map(_) | Spec::Struct(_))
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
            return Err(Error::Value(format!(
                "schema: nesting exceeds {MAX_DEPTH}"
            )));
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
        Spec::Bytes(width) => {
            let code = match width {
                None => 0u64,
                Some(n) => u64::try_from(*n)
                    .ok()
                    .and_then(|x| x.checked_add(1))
                    .ok_or_else(|| Error::Value("schema: bytes width overflows u64".into()))?,
            };
            w.put_varint(code);
            Ok(())
        }
        Spec::List(inner) | Spec::Map(inner) => {
            write_spec(inner, false, w, depth + 1, schemas, true)
        }
        Spec::Struct(fields) => {
            check_fields(fields)?;
            w.put_usize(fields.len());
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
    match kind {
        KIND_NULL => Ok(Spec::Null),
        KIND_BOOL => Ok(Spec::Bool),
        KIND_INT => Ok(Spec::Int),
        KIND_UINT => Ok(Spec::Uint),
        KIND_FLOAT => Ok(Spec::Float),
        KIND_STR => Ok(Spec::Str),
        KIND_DYNAMIC => Ok(Spec::Dynamic),
        KIND_LIST => Ok(Spec::List(Box::new(decode_schema_spec(
            r,
            depth + 1,
            schemas,
        )?))),
        KIND_MAP => Ok(Spec::Map(Box::new(decode_schema_spec(
            r,
            depth + 1,
            schemas,
        )?))),
        KIND_BYTES => {
            let code = r.get_varint()?;
            let width = if code == 0 {
                None
            } else {
                Some(usize::try_from(code - 1).map_err(|_| {
                    Error::Value("schema: bytes width overflows usize".into())
                })?)
            };
            Ok(Spec::Bytes(width))
        }
        KIND_STRUCT => {
            let count = r.get_usize()?;
            let mut fields = Vec::with_capacity(count.min(r.remaining()));
            for _ in 0..count {
                let name = r.get_str()?;
                let (ty, optional) = decode_schema_field_spec(r, depth + 1, schemas)?;
                fields.push(Field { name, ty, optional });
            }
            check_fields(&fields)?;
            Ok(Spec::Struct(fields))
        }
        KIND_REF => {
            let vocab = schemas.ok_or_else(|| {
                Error::Value(
                    "schema references (kind 10) need a schema vocabulary scope".into(),
                )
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
            Ok(spec.clone())
        }
        other => Err(Error::Value(format!("schema: unknown kind id {other}"))),
    }
}

/// A record batch whose schema travels in its header: `[schema][row count][row]*`.
///
/// Each row is a JSON object keyed by the top-level struct's field names. An optional field is
/// present if and only if its key is in the object; decoding omits absent optional keys.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedRecords {
    pub schema: Spec,
    pub rows: Vec<Value>,
}

fn top_fields(schema: &Spec) -> Result<&[Field], Error> {
    match schema {
        Spec::Struct(fields) => Ok(fields),
        _ => Err(Error::Value(
            "typed records: the top-level schema must be a struct".into(),
        )),
    }
}

impl Encode for TypedRecords {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        let fields = top_fields(&self.schema)?;
        self.schema.encode(w)?;
        w.put_usize(self.rows.len());
        let mut vocab: Option<&mut Vocab> = None;
        for row in &self.rows {
            encode_struct(fields, row, w, 1, &mut vocab)?;
        }
        Ok(())
    }
}

impl TypedRecords {
    /// Encode with the map keys of `dynamic` cells interned under the vocabulary scope `id`
    /// (ADR-0003). The struct's field names stay in the schema header; only dynamic maps use
    /// ids. The consumer declares the scope here.
    pub fn encode_with_vocab(
        &self,
        w: &mut Writer,
        vocabs: &mut Vocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        let fields = top_fields(&self.schema)?;
        self.schema.encode(w)?;
        w.put_usize(self.rows.len());
        let vocab = vocabs
            .get_mut(id)
            .ok_or_else(|| crate::vocab::scope_error(id))?;
        let mut vocab: Option<&mut Vocab> = Some(vocab);
        for row in &self.rows {
            encode_struct(fields, row, w, 1, &mut vocab)?;
        }
        Ok(())
    }

    /// Decode a batch encoded by [`TypedRecords::encode_with_vocab`] under scope `id`.
    pub fn decode_with_vocab(
        r: &mut Reader<'_>,
        vocabs: &Vocabs,
        id: VocabId,
    ) -> Result<Self, Error> {
        let schema = Spec::decode(r)?;
        let fields = top_fields(&schema)?;
        let n = r.get_usize()?;
        let vocab = vocabs
            .get(id)
            .ok_or_else(|| crate::vocab::scope_error(id))?;
        let cap = n.min(r.remaining());
        let mut rows = Vec::with_capacity(cap);
        for _ in 0..n {
            rows.push(decode_struct(fields, r, 1, Some(vocab))?);
        }
        Ok(TypedRecords { schema, rows })
    }

    /// Encode a batch whose schema's nested compound nodes may become references (schema kind
    /// 10) to entries of the schema vocabulary in scope `id` (ADR-0007). The root schema stays
    /// inline; dynamic cells use inline generic values here (combine with map-key vocabulary on
    /// the plain path if needed).
    pub fn encode_with_schema_vocab(
        &self,
        w: &mut Writer,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<(), Error> {
        let fields = top_fields(&self.schema)?;
        self.schema.encode_with_schema_vocab(w, schemas, id)?;
        w.put_usize(self.rows.len());
        let mut vocab: Option<&mut Vocab> = None;
        for row in &self.rows {
            encode_struct(fields, row, w, 1, &mut vocab)?;
        }
        Ok(())
    }

    /// Decode a batch encoded by [`TypedRecords::encode_with_schema_vocab`] under scope `id`.
    pub fn decode_with_schema_vocab(
        r: &mut Reader<'_>,
        schemas: &SchemaVocabs,
        id: VocabId,
    ) -> Result<Self, Error> {
        let schema = Spec::decode_with_schema_vocab(r, schemas, id)?;
        let fields = top_fields(&schema)?;
        let n = r.get_usize()?;
        let cap = n.min(r.remaining());
        let mut rows = Vec::with_capacity(cap);
        for _ in 0..n {
            rows.push(decode_struct(fields, r, 1, None)?);
        }
        Ok(TypedRecords { schema, rows })
    }
}

/// Encode one value against a caller-supplied schema, with no schema bytes in the output. This is
/// the out-of-band row path (okm stores the schema in its metadata face and writes rows per entry).
/// `vocab` is the map-key vocabulary scope for `Dynamic` cells; its names must match on decode.
pub fn encode_with_spec(
    spec: &Spec,
    value: &Value,
    vocab: Option<&mut Vocab>,
) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    let mut scope = vocab;
    encode_spec(spec, value, &mut w, 1, &mut scope)?;
    Ok(w.into_vec())
}

/// Decode one value against a caller-supplied schema (the inverse of [`encode_with_spec`]).
pub fn decode_with_spec(
    spec: &Spec,
    bytes: &[u8],
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    let mut r = Reader::new(bytes);
    let value = decode_spec(spec, &mut r, 1, vocab)?;
    r.finish()?;
    Ok(value)
}

impl Decode for TypedRecords {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let schema = Spec::decode(r)?;
        let fields = top_fields(&schema)?;
        let n = r.get_usize()?;
        let cap = n.min(r.remaining());
        let mut rows = Vec::with_capacity(cap);
        for _ in 0..n {
            rows.push(decode_struct(fields, r, 1, None)?);
        }
        Ok(TypedRecords { schema, rows })
    }
}

fn value_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_error(expected: &str, v: &Value) -> Error {
    Error::Value(format!(
        "typed records: expected {expected}, got {}",
        value_kind(v)
    ))
}

fn encode_struct(
    fields: &[Field],
    value: &Value,
    w: &mut Writer,
    depth: usize,
    vocab: &mut Option<&mut Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "typed records: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let obj = match value {
        Value::Object(obj) => obj,
        other => return Err(type_error("an object for a struct", other)),
    };
    for k in obj.keys() {
        if !fields.iter().any(|f| &f.name == k) {
            return Err(Error::Value(format!("typed records: unknown field {k:?}")));
        }
    }
    let optionals = fields.iter().filter(|f| f.optional).count();
    if optionals > 0 {
        let mut bits = 0u64;
        let mut bit = 0usize;
        for f in fields {
            if f.optional {
                if obj.contains_key(&f.name) {
                    bits |= 1u64 << bit;
                }
                bit += 1;
            }
        }
        write_bits(w, bits, optionals);
    }
    for f in fields {
        match obj.get(&f.name) {
            Some(v) => encode_spec(&f.ty, v, w, depth + 1, vocab)?,
            None if f.optional => {}
            None => {
                return Err(Error::Value(format!(
                    "typed records: missing required field {:?}",
                    f.name
                )));
            }
        }
    }
    Ok(())
}

fn encode_spec(
    spec: &Spec,
    value: &Value,
    w: &mut Writer,
    depth: usize,
    vocab: &mut Option<&mut Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "typed records: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match spec {
        Spec::Null => {
            if value.is_null() {
                Ok(())
            } else {
                Err(type_error("null", value))
            }
        }
        Spec::Bool => match value {
            Value::Bool(b) => {
                w.put_u8(u8::from(*b));
                Ok(())
            }
            other => Err(type_error("bool", other)),
        },
        Spec::Int => match value.as_i64() {
            Some(i) => {
                w.put_zigzag(i);
                Ok(())
            }
            None => Err(type_error("a signed integer", value)),
        },
        Spec::Uint => match value.as_u64() {
            Some(u) => {
                w.put_varint(u);
                Ok(())
            }
            None => Err(type_error("an unsigned integer", value)),
        },
        Spec::Float => match value.as_f64() {
            Some(f) => {
                w.put_f64(f);
                Ok(())
            }
            None => Err(type_error("a number", value)),
        },
        Spec::Str => match value.as_str() {
            Some(s) => {
                w.put_str(s);
                Ok(())
            }
            None => Err(type_error("a string", value)),
        },
        Spec::Bytes(width) => {
            let Some(text) = value.as_str() else {
                return Err(type_error("a base64 string for bytes", value));
            };
            let bytes = super::base64_decode(text)?;
            match width {
                Some(n) if bytes.len() != *n => Err(Error::Value(format!(
                    "typed records: bytes field needs {n} byte(s), got {}",
                    bytes.len()
                ))),
                Some(_) => {
                    w.put_raw(&bytes);
                    Ok(())
                }
                None => {
                    w.put_usize(bytes.len());
                    w.put_raw(&bytes);
                    Ok(())
                }
            }
        }
        Spec::Dynamic => match vocab.as_deref_mut() {
            Some(v) => encode_value_vocab(value, v, w),
            None => encode_value(value, w),
        },
        Spec::List(inner) => match value {
            Value::Array(items) => {
                w.put_usize(items.len());
                for item in items {
                    encode_spec(inner, item, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            other => Err(type_error("an array", other)),
        },
        Spec::Map(inner) => match value {
            Value::Object(map) => {
                w.put_usize(map.len());
                for (k, v) in map {
                    w.put_str(k);
                    encode_spec(inner, v, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            other => Err(type_error("an object", other)),
        },
        Spec::Struct(fields) => encode_struct(fields, value, w, depth, vocab),
    }
}

fn decode_struct(
    fields: &[Field],
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "typed records: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let optionals = fields.iter().filter(|f| f.optional).count();
    let bits = if optionals > 0 {
        read_bits(r, optionals)?
    } else {
        0
    };
    let mut obj = Map::new();
    let mut bit = 0usize;
    for f in fields {
        if f.optional {
            if (bits & (1u64 << bit)) != 0 {
                let v = decode_spec(&f.ty, r, depth + 1, vocab)?;
                obj.insert(f.name.clone(), v);
            }
            bit += 1;
        } else {
            let v = decode_spec(&f.ty, r, depth + 1, vocab)?;
            obj.insert(f.name.clone(), v);
        }
    }
    Ok(Value::Object(obj))
}

fn decode_spec(
    spec: &Spec,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "typed records: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match spec {
        Spec::Null => Ok(Value::Null),
        Spec::Bool => match r.get_u8()? {
            0 => Ok(Value::Bool(false)),
            1 => Ok(Value::Bool(true)),
            b => Err(Error::Value(format!(
                "typed records: invalid bool byte {b:#04x}"
            ))),
        },
        Spec::Int => Ok(Value::Number(Number::from(r.get_zigzag()?))),
        Spec::Uint => Ok(Value::Number(Number::from(r.get_varint()?))),
        Spec::Float => {
            let f = r.get_f64()?;
            Number::from_f64(f)
                .map(Value::Number)
                .ok_or_else(|| Error::Value("typed records: non-finite float".into()))
        }
        Spec::Str => Ok(Value::String(r.get_str()?)),
        Spec::Bytes(width) => {
            let raw = match width {
                Some(n) => r.get_slice(*n)?,
                None => {
                    let n = r.get_usize()?;
                    r.get_slice(n)?
                }
            };
            Ok(Value::String(super::base64_encode(raw)))
        }
        Spec::Dynamic => match vocab {
            Some(v) => decode_value_vocab(r, v),
            None => decode_value(r),
        },
        Spec::List(inner) => {
            let len = r.get_usize()?;
            let cap = len.min(r.remaining());
            let mut items = Vec::with_capacity(cap);
            for _ in 0..len {
                items.push(decode_spec(inner, r, depth + 1, vocab)?);
            }
            Ok(Value::Array(items))
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            let mut map = Map::new();
            for _ in 0..len {
                let k = r.get_str()?;
                let v = decode_spec(inner, r, depth + 1, vocab)?;
                map.insert(k, v);
            }
            Ok(Value::Object(map))
        }
        Spec::Struct(fields) => decode_struct(fields, r, depth, vocab),
    }
}

// ---------------------------------------------------------------------------
// Native value codec: no serde_json, no base64. Same wire as the JSON forms.
// ---------------------------------------------------------------------------

fn native_kind(v: &crate::value::Value) -> &'static str {
    match v {
        crate::value::Value::Null => "null",
        crate::value::Value::Bool(_) => "bool",
        crate::value::Value::Int(_) => "signed integer",
        crate::value::Value::Uint(_) => "unsigned integer",
        crate::value::Value::Float(_) => "number",
        crate::value::Value::Str(_) => "string",
        crate::value::Value::Bytes(_) => "bytes",
        crate::value::Value::List(_) => "array",
        crate::value::Value::Map(_) => "object",
    }
}

fn native_type_error(expected: &str, v: &crate::value::Value) -> Error {
    Error::Value(format!(
        "native value: expected {expected}, got {}",
        native_kind(v)
    ))
}

fn encode_native_any(
    v: &crate::value::Value,
    w: &mut Writer,
    depth: usize,
    mut vocab: Option<&mut Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match v {
        crate::value::Value::Null => w.put_u8(super::TAG_NULL),
        crate::value::Value::Bool(b) => w.put_u8(if *b { super::TAG_TRUE } else { super::TAG_FALSE }),
        crate::value::Value::Int(i) => {
            w.put_u8(super::TAG_INT);
            w.put_zigzag(*i);
        }
        crate::value::Value::Uint(u) => {
            w.put_u8(super::TAG_UINT);
            w.put_varint(*u);
        }
        crate::value::Value::Float(f) => {
            if !f.is_finite() {
                return Err(Error::Value("native value: non-finite float".into()));
            }
            w.put_u8(super::TAG_FLOAT);
            w.put_f64(*f);
        }
        crate::value::Value::Str(s) => {
            w.put_u8(super::TAG_STR);
            w.put_str(s);
        }
        crate::value::Value::Bytes(b) => {
            w.put_u8(super::TAG_BYTES);
            w.put_usize(b.len());
            w.put_raw(b);
        }
        crate::value::Value::List(items) => {
            w.put_u8(super::TAG_ARRAY);
            w.put_usize(items.len());
            for item in items {
                encode_native_any(item, w, depth + 1, vocab.as_deref_mut())?;
            }
        }
        crate::value::Value::Map(pairs) => {
            if vocab.is_some() {
                w.put_u8(super::TAG_MAP_VOCAB);
                w.put_usize(pairs.len());
                for (k, val) in pairs {
                    let Some(v) = vocab.as_deref_mut() else {
                        return Err(Error::Value("native value: vocabulary scope disappeared".into()));
                    };
                    let id = v.intern(k);
                    w.put_varint(id);
                    encode_native_any(val, w, depth + 1, Some(v))?;
                }
            } else {
                w.put_u8(super::TAG_MAP);
                w.put_usize(pairs.len());
                for (k, val) in pairs {
                    w.put_str(k);
                    encode_native_any(val, w, depth + 1, None)?;
                }
            }
        }
    }
    Ok(())
}

fn decode_native_any(
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<crate::value::Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let tag = r.get_u8()?;
    Ok(match tag {
        super::TAG_NULL => crate::value::Value::Null,
        super::TAG_FALSE => crate::value::Value::Bool(false),
        super::TAG_TRUE => crate::value::Value::Bool(true),
        super::TAG_INT => crate::value::Value::Int(r.get_zigzag()?),
        super::TAG_UINT => crate::value::Value::Uint(r.get_varint()?),
        super::TAG_FLOAT => {
            let f = r.get_f64()?;
            if !f.is_finite() {
                return Err(Error::Value("native value: non-finite float".into()));
            }
            crate::value::Value::Float(f)
        }
        super::TAG_STR => crate::value::Value::Str(r.get_str()?),
        super::TAG_BYTES => {
            let len = r.get_usize()?;
            crate::value::Value::Bytes(r.get_slice(len)?.to_vec())
        }
        super::TAG_ARRAY => {
            let len = r.get_usize()?;
            let mut items = Vec::with_capacity(len.min(r.remaining()));
            for _ in 0..len {
                items.push(decode_native_any(r, depth + 1, vocab)?);
            }
            crate::value::Value::List(items)
        }
        super::TAG_MAP => {
            let len = r.get_usize()?;
            let mut pairs = Vec::with_capacity(len.min(r.remaining()));
            let mut seen = BTreeSet::new();
            for _ in 0..len {
                let name = r.get_str()?;
                if !seen.insert(name.clone()) {
                    return Err(Error::Value(format!("native value: duplicate map key {name:?}")));
                }
                let val = decode_native_any(r, depth + 1, vocab)?;
                pairs.push((name, val));
            }
            crate::value::Value::Map(pairs)
        }
        super::TAG_MAP_VOCAB => {
            let v = vocab.ok_or_else(|| {
                Error::Value("native value: map keys are vocabulary ids; decode with a scope".into())
            })?;
            let len = r.get_usize()?;
            let mut pairs = Vec::with_capacity(len.min(r.remaining()));
            let mut seen = BTreeSet::new();
            for _ in 0..len {
                let id = r.get_varint()?;
                let name = v.name(id).ok_or_else(|| {
                    Error::Value(format!("vocabulary {}: unknown key id {id}", v.id()))
                })?;
                if !seen.insert(name.to_string()) {
                    return Err(Error::Value(format!(
                        "vocabulary {}: duplicate key id {id}",
                        v.id()
                    )));
                }
                let val = decode_native_any(r, depth + 1, vocab)?;
                pairs.push((name.to_string(), val));
            }
            crate::value::Value::Map(pairs)
        }
        super::TAG_SCHEMA => {
            return Err(Error::Value("schema is a first-class acc value; decode it with Spec".into()));
        }
        other => return Err(Error::Tag(other, "value")),
    })
}

fn encode_native_struct(
    fields: &[Field],
    value: &crate::value::Value,
    w: &mut Writer,
    depth: usize,
    vocab: &mut Option<&mut Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let crate::value::Value::Map(pairs) = value else {
        return Err(native_type_error("an object for a struct", value));
    };
    let mut seen = BTreeSet::new();
    for (k, _) in pairs {
        if !fields.iter().any(|f| &f.name == k) {
            return Err(Error::Value(format!("native value: unknown field {k:?}")));
        }
        if !seen.insert(k.as_str()) {
            return Err(Error::Value(format!("native value: duplicate field {k:?}")));
        }
    }
    let optionals = fields.iter().filter(|f| f.optional).count();
    if optionals > 0 {
        let mut bits = 0u64;
        let mut bit = 0usize;
        for f in fields {
            if f.optional {
                if pairs.iter().any(|(k, _)| k == &f.name) {
                    bits |= 1u64 << bit;
                }
                bit += 1;
            }
        }
        write_bits(w, bits, optionals);
    }
    for f in fields {
        match pairs.iter().find(|(k, _)| k == &f.name).map(|(_, v)| v) {
            Some(v) => encode_native_spec(&f.ty, v, w, depth + 1, vocab)?,
            None if f.optional => {}
            None => {
                return Err(Error::Value(format!(
                    "native value: missing required field {:?}",
                    f.name
                )));
            }
        }
    }
    Ok(())
}

fn encode_native_spec(
    spec: &Spec,
    value: &crate::value::Value,
    w: &mut Writer,
    depth: usize,
    vocab: &mut Option<&mut Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match spec {
        Spec::Null => match value {
            crate::value::Value::Null => Ok(()),
            other => Err(native_type_error("null", other)),
        },
        Spec::Bool => match value {
            crate::value::Value::Bool(b) => {
                w.put_u8(u8::from(*b));
                Ok(())
            }
            other => Err(native_type_error("bool", other)),
        },
        Spec::Int => match value {
            crate::value::Value::Int(i) => {
                w.put_zigzag(*i);
                Ok(())
            }
            other => Err(native_type_error("a signed integer", other)),
        },
        Spec::Uint => match value {
            crate::value::Value::Uint(u) => {
                w.put_varint(*u);
                Ok(())
            }
            other => Err(native_type_error("an unsigned integer", other)),
        },
        Spec::Float => match value {
            crate::value::Value::Float(f) if f.is_finite() => {
                w.put_f64(*f);
                Ok(())
            }
            crate::value::Value::Float(_) => Err(Error::Value("native value: non-finite float".into())),
            other => Err(native_type_error("a number", other)),
        },
        Spec::Str => match value {
            crate::value::Value::Str(s) => {
                w.put_str(s);
                Ok(())
            }
            other => Err(native_type_error("a string", other)),
        },
        Spec::Bytes(width) => match value {
            crate::value::Value::Bytes(bytes) => match width {
                Some(n) if bytes.len() != *n => Err(Error::Value(format!(
                    "native value: bytes field needs {n} byte(s), got {}",
                    bytes.len()
                ))),
                Some(_) => {
                    w.put_raw(bytes);
                    Ok(())
                }
                None => {
                    w.put_usize(bytes.len());
                    w.put_raw(bytes);
                    Ok(())
                }
            },
            other => Err(native_type_error("bytes", other)),
        },
        Spec::Dynamic => encode_native_any(value, w, depth, vocab.as_deref_mut()),
        Spec::List(inner) => match value {
            crate::value::Value::List(items) => {
                w.put_usize(items.len());
                for item in items {
                    encode_native_spec(inner, item, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            other => Err(native_type_error("an array", other)),
        },
        Spec::Map(inner) => match value {
            crate::value::Value::Map(pairs) => {
                w.put_usize(pairs.len());
                for (k, v) in pairs {
                    w.put_str(k);
                    encode_native_spec(inner, v, w, depth + 1, vocab)?;
                }
                Ok(())
            }
            other => Err(native_type_error("an object", other)),
        },
        Spec::Struct(fields) => encode_native_struct(fields, value, w, depth, vocab),
    }
}

fn decode_native_struct(
    fields: &[Field],
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<crate::value::Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let optionals = fields.iter().filter(|f| f.optional).count();
    let bits = if optionals > 0 {
        read_bits(r, optionals)?
    } else {
        0
    };
    let mut pairs = Vec::with_capacity(fields.len());
    let mut bit = 0usize;
    for f in fields {
        if f.optional {
            if (bits & (1u64 << bit)) != 0 {
                let v = decode_native_spec(&f.ty, r, depth + 1, vocab)?;
                pairs.push((f.name.clone(), v));
            }
            bit += 1;
        } else {
            let v = decode_native_spec(&f.ty, r, depth + 1, vocab)?;
            pairs.push((f.name.clone(), v));
        }
    }
    Ok(crate::value::Value::Map(pairs))
}

fn decode_native_spec(
    spec: &Spec,
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<crate::value::Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "native value: nesting exceeds {MAX_DEPTH}"
        )));
    }
    Ok(match spec {
        Spec::Null => crate::value::Value::Null,
        Spec::Bool => match r.get_u8()? {
            0 => crate::value::Value::Bool(false),
            1 => crate::value::Value::Bool(true),
            b => return Err(Error::Value(format!("native value: invalid bool byte {b:#04x}"))),
        },
        Spec::Int => crate::value::Value::Int(r.get_zigzag()?),
        Spec::Uint => crate::value::Value::Uint(r.get_varint()?),
        Spec::Float => {
            let f = r.get_f64()?;
            if !f.is_finite() {
                return Err(Error::Value("native value: non-finite float".into()));
            }
            crate::value::Value::Float(f)
        }
        Spec::Str => crate::value::Value::Str(r.get_str()?),
        Spec::Bytes(width) => {
            let raw = match width {
                Some(n) => r.get_slice(*n)?,
                None => {
                    let n = r.get_usize()?;
                    r.get_slice(n)?
                }
            };
            crate::value::Value::Bytes(raw.to_vec())
        }
        Spec::Dynamic => decode_native_any(r, depth, vocab)?,
        Spec::List(inner) => {
            let len = r.get_usize()?;
            let mut items = Vec::with_capacity(len.min(r.remaining()));
            for _ in 0..len {
                items.push(decode_native_spec(inner, r, depth + 1, vocab)?);
            }
            crate::value::Value::List(items)
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            let mut pairs = Vec::with_capacity(len.min(r.remaining()));
            let mut seen = BTreeSet::new();
            for _ in 0..len {
                let k = r.get_str()?;
                if !seen.insert(k.clone()) {
                    return Err(Error::Value(format!("native value: duplicate map key {k:?}")));
                }
                let v = decode_native_spec(inner, r, depth + 1, vocab)?;
                pairs.push((k, v));
            }
            crate::value::Value::Map(pairs)
        }
        Spec::Struct(fields) => decode_native_struct(fields, r, depth, vocab)?,
    })
}

/// Encode one value against a caller-supplied schema using acc's native [`crate::Value`], with no
/// schema bytes in the output. This is the normal binary path; JSON/base64 is only the interchange
/// boundary. `vocab` is the map-key scope for `Dynamic` cells.
pub fn encode_value_with_spec(
    spec: &Spec,
    value: &crate::value::Value,
    vocab: Option<&mut Vocab>,
) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    let mut scope = vocab;
    encode_native_spec(spec, value, &mut w, 1, &mut scope)?;
    Ok(w.into_vec())
}

/// Decode one value against a caller-supplied schema into acc's native [`crate::Value`].
pub fn decode_value_with_spec(
    spec: &Spec,
    bytes: &[u8],
    vocab: Option<&Vocab>,
) -> Result<crate::value::Value, Error> {
    let mut r = Reader::new(bytes);
    let value = decode_native_spec(spec, &mut r, 1, vocab)?;
    r.finish()?;
    Ok(value)
}
