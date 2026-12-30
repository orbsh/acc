//! Random field access over a schema-driven document.
//!
//! `field_span` and `decode_field` locate and decode one top-level field directly from the
//! document regions (fixed section, flags/bitmap, optional fixed, root variant, variable cells).
//! `replace_field`, `remove_field` and `write_field_in_place` keep the same public surface; an
//! in-place patch still requires an unchanged encoded width.

use super::typed::{
    Field, Spec, decode_cell, decode_value_with_spec, encode_cell, encode_value_with_spec,
    fixed_width, is_variable, skip_cell,
};
use super::{Error, Reader, Vocab, read_bits, skip_variant};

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

fn struct_fields(spec: &Spec) -> Result<(&[Field], bool, Option<&str>), Error> {
    match spec {
        Spec::Struct {
            fields,
            open,
            children,
        } => Ok((fields.as_slice(), *open, children.as_deref())),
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

struct Layout {
    flexible: bool,
    present_bits: u64,
    optional_fixed_start: usize,
    variable_start: usize,
}

fn layout(
    fields: &[Field],
    open: bool,
    children: Option<&str>,
    bytes: &[u8],
) -> Result<Layout, Error> {
    let fixed_required_len = fields
        .iter()
        .filter(|f| !f.optional)
        .filter_map(|f| fixed_width(&f.ty))
        .sum::<usize>();
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let flexible = optional_count > 0
        || fields.iter().any(|f| is_variable(&f.ty))
        || open
        || children.is_some();
    if !flexible {
        return Ok(Layout {
            flexible,
            present_bits: 0,
            optional_fixed_start: fixed_required_len,
            variable_start: fixed_required_len,
        });
    }
    let mut r = Reader::new(bytes);
    let _ = r.get_slice(fixed_required_len)?;
    let flags_pos = r.position();
    let flags = r.get_u8()?;
    if flags & 0b1111_0000 != 0 {
        return Err(Error::Value(
            "random field access: flags byte has reserved bits set".into(),
        ));
    }
    let bit0 = flags & 1 != 0;
    let bit2 = flags & 4 != 0;
    let bit3 = flags & 8 != 0;
    if bit2 && !open {
        return Err(Error::Value(
            "random field access: root variant bit set but the schema has no open half".into(),
        ));
    }
    if bit3 && children.is_none() {
        return Err(Error::Value(
            "random field access: children bit set but the schema has no children block".into(),
        ));
    }
    let present_bits = if bit0 {
        if optional_count == 0 {
            return Err(Error::Value(
                "random field access: bitmap bit set with no optional fields".into(),
            ));
        }
        let bits = read_bits(&mut r, optional_count)?;
        if optional_count < 64 && (bits >> optional_count) != 0 {
            return Err(Error::Value(
                "random field access: bitmap has bits above the optional count".into(),
            ));
        }
        bits
    } else {
        0
    };
    let optional_fixed_start = r.position();
    let mut optional_fixed_len = 0usize;
    let mut opt_bit = 0usize;
    for f in fields {
        if f.optional {
            let present = (present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            if present && let Some(w) = fixed_width(&f.ty) {
                optional_fixed_len = optional_fixed_len
                    .checked_add(w)
                    .ok_or_else(|| Error::Value("random field access: layout overflow".into()))?;
            }
        }
    }
    let optional_fixed_end = optional_fixed_start
        .checked_add(optional_fixed_len)
        .ok_or_else(|| Error::Value("random field access: layout overflow".into()))?;
    let cursor = if bit2 {
        let mut rv = Reader::new(bytes.get(optional_fixed_end..).ok_or(Error::Eof)?);
        skip_variant(&mut rv)?;
        optional_fixed_end
            .checked_add(rv.position())
            .ok_or_else(|| Error::Value("random field access: layout overflow".into()))?
    } else {
        optional_fixed_end
    };
    let _ = flags_pos;
    Ok(Layout {
        flexible,
        present_bits,
        optional_fixed_start,
        variable_start: cursor,
    })
}

fn optional_bit_of(fields: &[Field], index: usize) -> Option<usize> {
    if fields.get(index)?.optional {
        Some(fields[..index].iter().filter(|f| f.optional).count())
    } else {
        None
    }
}

fn span_of(
    fields: &[Field],
    layout: &Layout,
    bytes: &[u8],
    name: &str,
) -> Result<Option<FieldSpan>, Error> {
    let target = find_field(fields, name)?;
    let index = fields
        .iter()
        .position(|f| f.name == name)
        .ok_or_else(|| Error::Value(format!("random field access: unknown field {name:?}")))?;
    let width = fixed_width(&target.ty);
    if let Some(width) = width {
        // Required fixed field lives in the leading fixed section.
        if !target.optional {
            let mut offset = 0usize;
            for f in fields {
                if f.optional {
                    continue;
                }
                if f.name == target.name {
                    return Ok(Some(FieldSpan { offset, len: width }));
                }
                if let Some(w) = fixed_width(&f.ty) {
                    offset += w;
                }
            }
            return Err(Error::Value(format!(
                "random field access: unknown field {name:?}"
            )));
        }
        // Optional fixed field lives in the optional fixed region when its bit is set.
        if !layout.flexible {
            return Ok(None);
        }
        let bit = optional_bit_of(fields, index)
            .ok_or_else(|| Error::Value("random field access: optional bit missing".into()))?;
        if (layout.present_bits & (1u64 << bit)) == 0 {
            return Ok(None);
        }
        let mut offset = layout.optional_fixed_start;
        let mut opt_bit = 0usize;
        for f in fields {
            if !f.optional {
                continue;
            }
            let present = (layout.present_bits & (1u64 << opt_bit)) != 0;
            if present && f.name == target.name {
                return Ok(Some(FieldSpan { offset, len: width }));
            }
            if present && let Some(w) = fixed_width(&f.ty) {
                offset += w;
            }
            opt_bit += 1;
        }
        return Ok(None);
    }
    // Variable field: only present optional/required variable fields live in the variable cells.
    if target.optional {
        if !layout.flexible {
            return Ok(None);
        }
        let bit = optional_bit_of(fields, index)
            .ok_or_else(|| Error::Value("random field access: optional bit missing".into()))?;
        if (layout.present_bits & (1u64 << bit)) == 0 {
            return Ok(None);
        }
    }
    let mut cursor = layout.variable_start;
    let mut opt_bit = 0usize;
    let mut r = Reader::new(bytes.get(cursor..).ok_or(Error::Eof)?);
    for f in fields {
        let present = if f.optional {
            let p = (layout.present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            true
        };
        if !present || !is_variable(&f.ty) {
            continue;
        }
        let start = cursor;
        skip_cell(&f.ty, &mut r, 1)?;
        let len = r.position() - (start - layout.variable_start);
        let span = FieldSpan { offset: start, len };
        if f.name == target.name {
            return Ok(Some(span));
        }
        cursor = span.end();
    }
    Err(Error::Value(format!(
        "random field access: unknown field {name:?}"
    )))
}

/// The byte span of top-level field `name` in a struct document. `None` means optional absent.
pub fn field_span(spec: &Spec, bytes: &[u8], name: &str) -> Result<Option<FieldSpan>, Error> {
    let (fields, open, children) = struct_fields(spec)?;
    let l = layout(fields, open, children, bytes)?;
    span_of(fields, &l, bytes, name)
}

/// Decode one top-level field without decoding its siblings. `None` for an absent optional.
pub fn decode_field(
    spec: &Spec,
    bytes: &[u8],
    name: &str,
    vocab: Option<&Vocab>,
) -> Result<Option<super::Value>, Error> {
    let (fields, _, _) = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    let Some(span) = field_span(spec, bytes, name)? else {
        return Ok(None);
    };
    let encoded = bytes.get(span.offset..span.end()).ok_or(Error::Eof)?;
    let mut r = Reader::new(encoded);
    let value = decode_cell(&field.ty, &mut r, 1, vocab)?;
    r.finish()?;
    Ok(Some(value))
}

/// Replace one top-level field. The row is decoded and re-encoded against the schema; an absent
/// optional field is inserted. Returns the new row bytes.
pub fn replace_field(
    spec: &Spec,
    bytes: &[u8],
    name: &str,
    value: &super::Value,
    vocab: Option<&Vocab>,
) -> Result<Vec<u8>, Error> {
    let (fields, open, _) = struct_fields(spec)?;
    let _ = find_field(fields, name)?;
    let mut current = decode_value_with_spec(spec, bytes, vocab)?;
    let super::Value::Map(pairs) = &mut current else {
        return Err(Error::Value(
            "random field access: root value is not a struct map".into(),
        ));
    };
    if let Some((_, slot)) = pairs.iter_mut().find(|(k, _)| k == name) {
        *slot = value.clone();
    } else {
        pairs.push((name.to_string(), value.clone()));
    }
    let _ = open;
    encode_value_with_spec(spec, &current, vocab)
}

/// Remove an optional top-level field. Returns `None` when the field was already absent.
pub fn remove_field(spec: &Spec, bytes: &[u8], name: &str) -> Result<Option<Vec<u8>>, Error> {
    let (fields, _, _) = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    if !field.optional {
        return Err(Error::Value(format!(
            "random field access: field {name:?} is required and cannot be removed"
        )));
    }
    let Some(_) = field_span(spec, bytes, name)? else {
        return Ok(None);
    };
    let mut current = decode_value_with_spec(spec, bytes, None)?;
    let super::Value::Map(pairs) = &mut current else {
        return Err(Error::Value(
            "random field access: root value is not a struct map".into(),
        ));
    };
    pairs.retain(|(k, _)| k != name);
    encode_value_with_spec(spec, &current, None).map(Some)
}

/// Patch a present field in place when its new encoded cell has exactly the old length. Returns
/// `false` and leaves `bytes` untouched otherwise; callers use [`replace_field`] for length changes.
pub fn write_field_in_place(
    spec: &Spec,
    bytes: &mut [u8],
    name: &str,
    value: &super::Value,
    vocab: Option<&Vocab>,
) -> Result<bool, Error> {
    let (fields, _, _) = struct_fields(spec)?;
    let field = find_field(fields, name)?;
    let Some(span) = field_span(spec, bytes, name)? else {
        return Ok(false);
    };
    let mut encoded_writer = super::Writer::new();
    encode_cell(&field.ty, value, &mut encoded_writer, 1, vocab)?;
    let encoded = encoded_writer.into_vec();
    if encoded.len() != span.len {
        return Ok(false);
    }
    let target = bytes.get_mut(span.offset..span.end()).ok_or(Error::Eof)?;
    target.copy_from_slice(&encoded);
    Ok(true)
}
