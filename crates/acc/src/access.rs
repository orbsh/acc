//! Random field access over a schema-driven row.
//!
//! Serialization stays whole-value: encode/decode the full row as before. When the caller only
//! needs one top-level field of a `Spec::Struct` row (okm's hot/cold declared cells), these
//! operations locate and patch that field without decoding or re-encoding its siblings. They are
//! part of the core crate because the whole surface is a few hundred lines over the existing
//! Reader/Writer and value codec; a separate crate would only add a dependency boundary.
//!
//! Only top-level struct fields are addressed. Nested paths and dynamic-map entries still decode
//! through the whole-value codec; `Dynamic` cells are skipped by wire tag, not interpreted.

use super::{
    Error, Field, MAX_DEPTH, Reader, Spec, TAG_ARRAY, TAG_BYTES, TAG_FALSE, TAG_FLOAT, TAG_INT,
    TAG_MAP, TAG_MAP_VOCAB, TAG_NULL, TAG_SCHEMA, TAG_STR, TAG_TRUE, TAG_UINT, Value,
    decode_value_with_spec, encode_value_with_spec, read_bits,
};
use crate::Vocab;

/// Byte span of one encoded field inside a row value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpan {
    pub offset: usize,
    pub len: usize,
}

impl FieldSpan {
    pub fn end(self) -> usize {
        self.offset + self.len
    }
}

enum Location {
    Present(FieldSpan),
    Absent { insert_at: usize, bit: usize },
}

fn struct_fields(spec: &Spec) -> Result<&[Field], Error> {
    match spec {
        Spec::Struct(fields) => Ok(fields),
        _ => Err(Error::Value(
            "random field access: the root schema must be a struct".into(),
        )),
    }
}

fn find_field<'a>(fields: &'a [Field], name: &str) -> Result<&'a Field, Error> {
    fields
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| Error::Value(format!("random field access: unknown field {name:?}")))
}

fn skip_any(r: &mut Reader<'_>, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(
            "random field access: nesting exceeds cap".into(),
        ));
    }
    let tag = r.get_u8()?;
    match tag {
        TAG_NULL | TAG_FALSE | TAG_TRUE => Ok(()),
        TAG_INT => {
            let _ = r.get_zigzag()?;
            Ok(())
        }
        TAG_UINT => {
            let _ = r.get_varint()?;
            Ok(())
        }
        TAG_FLOAT => {
            let _ = r.get_f64()?;
            Ok(())
        }
        TAG_STR => {
            let n = r.get_usize()?;
            let _ = r.get_slice(n)?;
            Ok(())
        }
        TAG_BYTES => {
            let n = r.get_usize()?;
            let _ = r.get_slice(n)?;
            Ok(())
        }
        TAG_ARRAY => {
            let len = r.get_usize()?;
            for _ in 0..len {
                skip_any(r, depth + 1)?;
            }
            Ok(())
        }
        TAG_MAP => {
            let len = r.get_usize()?;
            for _ in 0..len {
                let n = r.get_usize()?;
                let _ = r.get_slice(n)?;
                skip_any(r, depth + 1)?;
            }
            Ok(())
        }
        TAG_MAP_VOCAB => {
            let len = r.get_usize()?;
            for _ in 0..len {
                let _ = r.get_varint()?;
                skip_any(r, depth + 1)?;
            }
            Ok(())
        }
        TAG_SCHEMA => Err(Error::Value(
            "random field access: schema is not a generic value".into(),
        )),
        other => Err(Error::Tag(other, "value")),
    }
}

fn skip_spec(spec: &Spec, r: &mut Reader<'_>, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(
            "random field access: nesting exceeds cap".into(),
        ));
    }
    match spec {
        Spec::Null => Ok(()),
        Spec::Bool => {
            let _ = r.get_u8()?;
            Ok(())
        }
        Spec::Int => {
            let _ = r.get_zigzag()?;
            Ok(())
        }
        Spec::Uint => {
            let _ = r.get_varint()?;
            Ok(())
        }
        Spec::Float => {
            let _ = r.get_f64()?;
            Ok(())
        }
        Spec::Str => {
            let n = r.get_usize()?;
            let _ = r.get_slice(n)?;
            Ok(())
        }
        Spec::Bytes(Some(n)) => {
            let _ = r.get_slice(*n)?;
            Ok(())
        }
        Spec::Bytes(None) => {
            let n = r.get_usize()?;
            let _ = r.get_slice(n)?;
            Ok(())
        }
        Spec::Dynamic => skip_any(r, depth),
        Spec::List(inner) => {
            let len = r.get_usize()?;
            for _ in 0..len {
                skip_spec(inner, r, depth + 1)?;
            }
            Ok(())
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            for _ in 0..len {
                let n = r.get_usize()?;
                let _ = r.get_slice(n)?;
                skip_spec(inner, r, depth + 1)?;
            }
            Ok(())
        }
        Spec::Struct(fields) => {
            let optionals = fields.iter().filter(|f| f.optional).count();
            let bits = if optionals > 0 {
                read_bits(r, optionals)?
            } else {
                0
            };
            let mut bit = 0usize;
            for f in fields {
                let present = if f.optional {
                    let p = (bits & (1u64 << bit)) != 0;
                    bit += 1;
                    p
                } else {
                    true
                };
                if present {
                    skip_spec(&f.ty, r, depth + 1)?;
                }
            }
            Ok(())
        }
    }
}

fn locate(spec: &Spec, bytes: &[u8], name: &str) -> Result<Location, Error> {
    let fields = struct_fields(spec)?;
    let target = find_field(fields, name)?;
    let mut r = Reader::new(bytes);
    let optionals = fields.iter().filter(|f| f.optional).count();
    let bits = if optionals > 0 {
        read_bits(&mut r, optionals)?
    } else {
        0
    };
    let mut bit = 0usize;
    for f in fields {
        let present = if f.optional {
            let p = (bits & (1u64 << bit)) != 0;
            bit += 1;
            p
        } else {
            true
        };
        if f.name == target.name {
            if present {
                let start = r.position();
                skip_spec(&f.ty, &mut r, 1)?;
                return Ok(Location::Present(FieldSpan {
                    offset: start,
                    len: r.position() - start,
                }));
            }
            return Ok(Location::Absent {
                insert_at: r.position(),
                bit: bit - 1,
            });
        }
        if present {
            skip_spec(&f.ty, &mut r, 1)?;
        }
    }
    Err(Error::Value(format!(
        "random field access: unknown field {name:?}"
    )))
}

/// The byte span of top-level field `name` in a `Spec::Struct` row. `None` means the field is
/// optional and absent; an unknown field or a non-struct root is an error.
pub fn field_span(spec: &Spec, bytes: &[u8], name: &str) -> Result<Option<FieldSpan>, Error> {
    match locate(spec, bytes, name)? {
        Location::Present(span) => Ok(Some(span)),
        Location::Absent { .. } => Ok(None),
    }
}

/// Decode one top-level field without decoding its siblings. Returns `None` for an absent
/// optional field. `vocab` is only needed when that field's type is `Spec::Dynamic`.
pub fn decode_field(
    spec: &Spec,
    bytes: &[u8],
    name: &str,
    vocab: Option<&Vocab>,
) -> Result<Option<Value>, Error> {
    let fields = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    let Some(span) = field_span(spec, bytes, name)? else {
        return Ok(None);
    };
    let encoded = bytes.get(span.offset..span.end()).ok_or(Error::Eof)?;
    decode_value_with_spec(&field.ty, encoded, vocab).map(Some)
}

/// Replace one top-level field, re-encoding only that field and splicing it into the row. An
/// absent optional field is inserted and its presence bit set. Returns the new row bytes.
pub fn replace_field(
    spec: &Spec,
    bytes: &[u8],
    name: &str,
    value: &Value,
    vocab: Option<&mut Vocab>,
) -> Result<Vec<u8>, Error> {
    let fields = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    let located = locate(spec, bytes, name)?;
    let encoded = encode_value_with_spec(&field.ty, value, vocab)?;
    let mut next = bytes.to_vec();
    match located {
        Location::Present(span) => {
            next.splice(span.offset..span.end(), encoded);
        }
        Location::Absent { insert_at, bit } => {
            let byte = bit / 8;
            next.get_mut(byte)
                .ok_or_else(|| Error::Value("random field access: bitmap is missing".into()))?;
            next[byte] |= 1u8 << (bit % 8);
            next.splice(insert_at..insert_at, encoded);
        }
    }
    Ok(next)
}

/// Remove an optional top-level field, clearing its presence bit. Returns `None` when the field
/// was already absent. Required fields cannot be removed.
pub fn remove_field(spec: &Spec, bytes: &[u8], name: &str) -> Result<Option<Vec<u8>>, Error> {
    let fields = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    if !field.optional {
        return Err(Error::Value(format!(
            "random field access: field {name:?} is required and cannot be removed"
        )));
    }
    let located = locate(spec, bytes, name)?;
    let Location::Present(span) = located else {
        return Ok(None);
    };
    let bit = fields
        .iter()
        .filter(|f| f.optional)
        .enumerate()
        .find(|(_, f)| f.name == name)
        .map(|(bit, _)| bit)
        .ok_or_else(|| Error::Value(format!("random field access: unknown field {name:?}")))?;
    let mut next = bytes.to_vec();
    let byte = bit / 8;
    next[byte] &= !(1u8 << (bit % 8));
    next.drain(span.offset..span.end());
    Ok(Some(next))
}

/// Patch a present field in place when its new encoded value has exactly the old length (fixed
/// width cells, unchanged varint width). Returns `false` and leaves `bytes` untouched otherwise;
/// callers use [`replace_field`] for length changes.
pub fn write_field_in_place(
    spec: &Spec,
    bytes: &mut [u8],
    name: &str,
    value: &Value,
    vocab: Option<&mut Vocab>,
) -> Result<bool, Error> {
    let fields = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    let Some(span) = field_span(spec, bytes, name)? else {
        return Ok(false);
    };
    let encoded = encode_value_with_spec(&field.ty, value, vocab)?;
    if encoded.len() != span.len {
        return Ok(false);
    }
    bytes[span.offset..span.end()].copy_from_slice(&encoded);
    Ok(true)
}
