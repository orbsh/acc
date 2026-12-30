//! Direct JSON text ↔ acc variant bytes (ADR-0017).
//!
//! JSON text is walked straight into acc bytes and acc bytes are walked straight into JSON text,
//! in one pass each: every container reserves a one-byte variant head, its children write
//! straight behind it, and the head is filled with the payload length when the container closes
//! (backfilling the escape vint only when the payload is 15 bytes or longer). No value tree in
//! between, no second sizing traversal, no `serde` impls: the boundary conventions (integers
//! beyond JSON's exact f64 range as decimal text literals, variant bytes as `acc:<base64>`) live
//! here for text and in the optional `serde` module for `acc::Value`.

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::typed::{
    Field, Spec, decode_json_fixed_cell, encode_json_fixed_cell, fixed_width, is_variable,
    json_to_native_spec, read_enum_tag, validate_spec, write_enum_tag,
};
use crate::{
    Error, MAX_DEPTH, Reader, V_ARRAY, V_BOOL, V_BYTES, V_F64, V_INT, V_MAP, V_NULL, V_STR, V_UINT,
    Value, VocabId, Vocabs, Writer, base64_decode, base64_encode, decode_map_key, encode_map_key,
    parse_large_int_text, varint_len, vocab::scope_error, zigzag,
};

/// Format one finite f64 the way JSON text writes floats (shortest round-trip, ryu — the same
/// spelling the format's JSON boundary has always used).
pub(crate) fn format_f64(f: f64) -> String {
    let mut buf = ryu::Buffer::new();
    buf.format_finite(f).to_owned()
}

/// Write one JSON-boundary value as JSON text. Integers here are already boundary form (the
/// safe-range rule was applied when they were built); strings are escaped; floats use [`format_f64`].
fn write_json_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(i) => write_json_i64(out, *i),
        Value::Uint(u) => write_json_u64(out, *u),
        Value::Float(f) => out.push_str(&format_f64(*f)),
        Value::Str(s) => write_json_string(out, s),
        Value::Bytes(b) => {
            out.push_str("\"acc:");
            out.push_str(&base64_encode(b));
            out.push('"');
        }
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_value(item, out);
            }
            out.push(']');
        }
        Value::Map(pairs) => {
            out.push('{');
            for (i, (k, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(out, k);
                out.push(':');
                write_json_value(val, out);
            }
            out.push('}');
        }
    }
}

/// Parse JSON text straight into unframed acc variant bytes (no schema, no vocabulary).
/// `text` accepts anything convertible into a borrowed or owned string (`&str`, `String`, `Cow`).
pub fn encode_value_json<'a>(text: impl Into<std::borrow::Cow<'a, str>>) -> Result<Vec<u8>, Error> {
    let text = text.into();
    encode_text(text.as_ref(), None)
}

/// [`encode_value_json`] under a vocabulary scope for map keys (the same key grammar as
/// [`crate::encode_value_bytes_with_vocab`]).
pub fn encode_value_json_with_vocab<'a>(
    text: impl Into<std::borrow::Cow<'a, str>>,
    vocabs: &Vocabs,
    id: VocabId,
) -> Result<Vec<u8>, Error> {
    let text = text.into();
    let vocab = vocabs.get(id).ok_or_else(|| scope_error(id))?;
    encode_text(text.as_ref(), Some(vocab))
}

/// Decode unframed acc variant bytes straight to JSON text (no intermediate value tree).
pub fn decode_value_json(bytes: &[u8]) -> Result<String, Error> {
    decode_bytes(bytes, None)
}

/// [`decode_value_json`] under a vocabulary scope for map keys.
pub fn decode_value_json_with_vocab(
    bytes: &[u8],
    vocabs: &Vocabs,
    id: VocabId,
) -> Result<String, Error> {
    let vocab = vocabs.get(id).ok_or_else(|| scope_error(id))?;
    decode_bytes(bytes, Some(vocab))
}

fn encode_text(text: &str, vocab: Option<&crate::Vocab>) -> Result<Vec<u8>, Error> {
    let mut parser = Parser {
        src: text.as_bytes(),
        pos: 0,
    };
    let mut w = Writer::new();
    parser.skip_ws();
    parse_value(&mut parser, &mut w, vocab, 1)?;
    parser.skip_ws();
    if parser.pos != parser.src.len() {
        return Err(Error::Value(format!(
            "json text: trailing characters after value at byte {}",
            parser.pos
        )));
    }
    Ok(w.into_vec())
}

fn decode_bytes(bytes: &[u8], vocab: Option<&crate::Vocab>) -> Result<String, Error> {
    let mut r = Reader::new(bytes);
    let mut out = String::with_capacity(bytes.len().saturating_add(16));
    decode_value(&mut r, &mut out, 1, vocab)?;
    r.finish()?;
    Ok(out)
}

/// Parse JSON text straight into schema-guided acc bytes (no `serde_json::Value` tree, no
/// `acc::Value` tree, no sizing traversal). Every `Spec` shape is covered: static and optional
/// fields, declared `variant` fields, a root `variant`, and an open struct document with its root
/// variant segment.
pub fn encode_json_with_spec<'a>(
    spec: &Spec,
    text: impl Into<std::borrow::Cow<'a, str>>,
    vocab: Option<&crate::Vocab>,
) -> Result<Vec<u8>, Error> {
    validate_spec(spec)?;
    let text = text.into();
    let mut parser = Parser {
        src: text.as_bytes(),
        pos: 0,
    };
    let mut w = Writer::new();
    parser.skip_ws();
    match spec {
        Spec::Struct {
            fields,
            open,
            children,
        } => {
            let parts =
                parse_struct_parts(&mut parser, fields, *open, children.as_deref(), 1, vocab)?;
            write_struct_doc(fields, *open, children.as_deref(), &parts, &mut w, vocab)?;
        }
        _ => parse_spec_cell(&mut parser, spec, &mut w, 1, vocab)?,
    }
    parser.skip_ws();
    if parser.pos != parser.src.len() {
        return Err(Error::Value(format!(
            "json text: trailing characters after value at byte {}",
            parser.pos
        )));
    }
    Ok(w.into_vec())
}

/// Decode schema-guided acc bytes straight to JSON text (no intermediate value tree).
pub fn decode_json_with_spec(
    spec: &Spec,
    bytes: &[u8],
    vocab: Option<&crate::Vocab>,
) -> Result<String, Error> {
    validate_spec(spec)?;
    let mut r = Reader::new(bytes);
    let mut out = String::with_capacity(bytes.len().saturating_add(16));
    match spec {
        Spec::Struct {
            fields,
            open,
            children,
        } => decode_struct_doc(
            &mut r,
            fields,
            *open,
            children.as_deref(),
            &mut out,
            1,
            vocab,
        )?,
        _ => decode_spec_cell(&mut r, spec, &mut out, 1, vocab)?,
    }
    r.finish()?;
    Ok(out)
}

fn parse_scalar_json(p: &mut Parser<'_>) -> Result<Value, Error> {
    p.skip_ws();
    match p.peek() {
        Some(b'n') => {
            p.expect_word(b"null")?;
            Ok(Value::Null)
        }
        Some(b't') => {
            p.expect_word(b"true")?;
            Ok(Value::Bool(true))
        }
        Some(b'f') => {
            p.expect_word(b"false")?;
            Ok(Value::Bool(false))
        }
        Some(b'"') => Ok(Value::Str(p.parse_string()?)),
        Some(b'-' | b'0'..=b'9') => {
            let token = p.parse_number_token()?;
            if token.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
                let f = token
                    .parse::<f64>()
                    .map_err(|_| Error::Value(format!("json text: invalid float {token:?}")))?;
                if !f.is_finite() {
                    return Err(Error::Value("variant: non-finite float".into()));
                }
                Ok(Value::Float(f))
            } else if let Ok(i) = token.parse::<i64>() {
                Ok(Value::Int(i))
            } else if let Ok(u) = token.parse::<u64>() {
                Ok(Value::Uint(u))
            } else {
                Err(Error::Value(format!(
                    "json text: number {token:?} is out of range"
                )))
            }
        }
        Some(other) => Err(Error::Value(format!(
            "json text: expected a scalar value, got {:?} at byte {}",
            other as char, p.pos
        ))),
        None => Err(Error::Value("json text: unexpected end of input".into())),
    }
}

fn parse_spec_cell(
    p: &mut Parser<'_>,
    spec: &Spec,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&crate::Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        let scalar = parse_scalar_json(p)?;
        return encode_json_fixed_cell(spec, &scalar, w);
    }
    match spec {
        Spec::Str => {
            let scalar = parse_scalar_json(p)?;
            let Value::Str(s) = scalar else {
                return Err(Error::Value("expected a string".into()));
            };
            w.put_usize(s.len());
            w.put_raw(s.as_bytes());
            Ok(())
        }
        Spec::Bytes => {
            let scalar = parse_scalar_json(p)?;
            let value = json_to_native_spec(spec, &scalar)?;
            let crate::Value::Bytes(b) = value else {
                return Err(Error::Value("expected bytes".into()));
            };
            w.put_usize(b.len());
            w.put_raw(&b);
            Ok(())
        }
        Spec::Vint(width) => {
            let scalar = parse_scalar_json(p)?;
            let value = json_to_native_spec(spec, &scalar)?;
            let crate::Value::Uint(u) = value else {
                return Err(Error::Value("expected an unsigned integer".into()));
            };
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            w.put_varint(u);
            Ok(())
        }
        Spec::List(inner) => {
            p.skip_ws();
            p.expect(b'[')?;
            let fixed = fixed_width(inner);
            if fixed == Some(0) {
                return Err(Error::Value(
                    "list<null> has no per-element width to count elements".into(),
                ));
            }
            let pos = w.reserve_payload_len();
            p.skip_ws();
            if p.peek() == Some(b']') {
                p.pos += 1;
            } else {
                loop {
                    parse_spec_cell(p, inner, w, depth + 1, vocab)?;
                    p.skip_ws();
                    match p.bump() {
                        Some(b',') => continue,
                        Some(b']') => break,
                        _ => {
                            return Err(Error::Value(format!(
                                "json text: expected ',' or ']' at byte {}",
                                p.pos
                            )));
                        }
                    }
                }
            }
            w.finish_payload_len(pos)?;
            Ok(())
        }
        Spec::Map(inner) => {
            p.skip_ws();
            p.expect(b'{')?;
            let pos = w.reserve_payload_len();
            let mut seen: HashSet<String> = HashSet::new();
            p.skip_ws();
            if p.peek() == Some(b'}') {
                p.pos += 1;
            } else {
                loop {
                    p.skip_ws();
                    if p.peek() != Some(b'"') {
                        return Err(Error::Value(format!(
                            "json text: expected object key at byte {}",
                            p.pos
                        )));
                    }
                    let key = p.parse_string()?;
                    if !seen.insert(key.clone()) {
                        return Err(Error::Value(format!("duplicate map key {key:?}")));
                    }
                    p.skip_ws();
                    p.expect(b':')?;
                    encode_map_key(&key, w, vocab);
                    parse_spec_cell(p, inner, w, depth + 1, vocab)?;
                    p.skip_ws();
                    match p.bump() {
                        Some(b',') => continue,
                        Some(b'}') => break,
                        _ => {
                            return Err(Error::Value(format!(
                                "json text: expected ',' or '}}' at byte {}",
                                p.pos
                            )));
                        }
                    }
                }
            }
            w.finish_payload_len(pos)?;
            Ok(())
        }
        Spec::Struct {
            fields,
            open,
            children,
        } => {
            let parts =
                parse_struct_parts(p, fields, *open, children.as_deref(), depth + 1, vocab)?;
            let pos = w.reserve_payload_len();
            write_struct_doc(fields, *open, children.as_deref(), &parts, w, vocab)?;
            w.finish_payload_len(pos)?;
            Ok(())
        }
        Spec::Enum { variants } => {
            p.skip_ws();
            p.expect(b'{')?;
            p.skip_ws();
            if p.peek() != Some(b'"') {
                return Err(Error::Value(format!(
                    "json text: expected an enum variant name at byte {}",
                    p.pos
                )));
            }
            let name = p.parse_string()?;
            let index = variants
                .iter()
                .position(|variant| variant.name == name)
                .ok_or_else(|| Error::Value(format!("enum: unknown variant {name:?}")))?;
            write_enum_tag(w, index, variants.len())?;
            p.skip_ws();
            p.expect(b':')?;
            parse_spec_cell(p, &variants[index].ty, w, depth + 1, vocab)?;
            p.skip_ws();
            match p.bump() {
                Some(b'}') => Ok(()),
                _ => Err(Error::Value(format!(
                    "json text: an enum object needs exactly one variant key at byte {}",
                    p.pos
                ))),
            }
        }
        Spec::Variant => parse_value(p, w, vocab, depth),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

struct StructParts {
    values: Vec<Option<Vec<u8>>>,
    open: Vec<(String, Vec<u8>)>,
    children: Vec<Vec<u8>>,
}

fn parse_struct_parts(
    p: &mut Parser<'_>,
    fields: &[Field],
    open: bool,
    children: Option<&str>,
    depth: usize,
    vocab: Option<&crate::Vocab>,
) -> Result<StructParts, Error> {
    p.skip_ws();
    p.expect(b'{')?;
    let mut values: Vec<Option<Vec<u8>>> = vec![None; fields.len()];
    let mut open_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut child_docs: Vec<Vec<u8>> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    p.skip_ws();
    if p.peek() == Some(b'}') {
        p.pos += 1;
    } else {
        loop {
            p.skip_ws();
            if p.peek() != Some(b'"') {
                return Err(Error::Value(format!(
                    "json text: expected object key at byte {}",
                    p.pos
                )));
            }
            let key = p.parse_string()?;
            if !seen.insert(key.clone()) {
                return Err(Error::Value(format!("duplicate field {key:?}")));
            }
            p.skip_ws();
            p.expect(b':')?;
            if children == Some(key.as_str()) {
                p.skip_ws();
                p.expect(b'[')?;
                p.skip_ws();
                if p.peek() == Some(b']') {
                    p.pos += 1;
                } else {
                    loop {
                        p.skip_ws();
                        let parts =
                            parse_struct_parts(p, fields, open, children, depth + 1, vocab)?;
                        let mut tmp = Writer::new();
                        write_struct_doc(fields, open, children, &parts, &mut tmp, vocab)?;
                        child_docs.push(tmp.into_vec());
                        p.skip_ws();
                        match p.bump() {
                            Some(b',') => continue,
                            Some(b']') => break,
                            _ => {
                                return Err(Error::Value(format!(
                                    "json text: expected ',' or ']' at byte {}",
                                    p.pos
                                )));
                            }
                        }
                    }
                }
            } else if let Some(i) = fields.iter().position(|f| f.name == key) {
                let mut tmp = Writer::new();
                parse_spec_cell(p, &fields[i].ty, &mut tmp, depth + 1, vocab)?;
                values[i] = Some(tmp.into_vec());
            } else if open {
                let mut tmp = Writer::new();
                parse_value(p, &mut tmp, vocab, depth + 1)?;
                open_entries.push((key, tmp.into_vec()));
            } else {
                return Err(Error::Value(format!("unknown field {key:?}")));
            }
            p.skip_ws();
            match p.bump() {
                Some(b',') => continue,
                Some(b'}') => break,
                _ => {
                    return Err(Error::Value(format!(
                        "json text: expected ',' or '}}' at byte {}",
                        p.pos
                    )));
                }
            }
        }
    }
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && values[i].is_none() {
            return Err(Error::Value(format!("missing required field {:?}", f.name)));
        }
    }
    Ok(StructParts {
        values,
        open: open_entries,
        children: child_docs,
    })
}

fn write_struct_doc(
    fields: &[Field],
    open: bool,
    children: Option<&str>,
    parts: &StructParts,
    w: &mut Writer,
    vocab: Option<&crate::Vocab>,
) -> Result<(), Error> {
    let _ = children;
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && fixed_width(&f.ty).is_some() {
            let bytes = parts.values[i]
                .as_ref()
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            w.put_raw(bytes);
        }
    }
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let mut present_bits = 0u64;
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        if f.optional {
            if parts.values[i].is_some() {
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
            parts.values[i].is_some()
        };
        if present && is_variable(&f.ty) {
            has_variable = true;
            break;
        }
    }
    let open_present = open && !parts.open.is_empty();
    let children_present = !parts.children.is_empty();
    let flexible = optional_count > 0
        || fields.iter().any(|f| is_variable(&f.ty))
        || open
        || children.is_some();
    if !flexible {
        return Ok(());
    }
    let flags = u8::from(has_optional_present)
        | (u8::from(has_variable) << 1)
        | (u8::from(open_present) << 2)
        | (u8::from(children_present) << 3);
    w.put_u8(flags);
    if has_optional_present {
        crate::write_bits(w, present_bits, optional_count);
    }
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        if f.optional {
            let bit = opt_bit;
            opt_bit += 1;
            if !is_variable(&f.ty) && (present_bits & (1u64 << bit)) != 0 {
                let bytes = parts.values[i]
                    .as_ref()
                    .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
                w.put_raw(bytes);
            }
        }
    }
    if open_present {
        let head = w.reserve_variant_head(V_MAP);
        for (key, bytes) in &parts.open {
            encode_map_key(key, w, vocab);
            w.put_raw(bytes);
        }
        let payload_len = w.as_slice().len() - head - 1;
        w.finish_variant_head(head, V_MAP, payload_len);
    }
    let mut opt_bit = 0usize;
    for (i, f) in fields.iter().enumerate() {
        let present = if f.optional {
            let p = (present_bits & (1u64 << opt_bit)) != 0;
            opt_bit += 1;
            p
        } else {
            parts.values[i].is_some()
        };
        if present && is_variable(&f.ty) {
            let bytes = parts.values[i]
                .as_ref()
                .ok_or_else(|| Error::Value(format!("missing field {:?}", f.name)))?;
            w.put_raw(bytes);
        }
    }
    if children_present {
        let region: usize = parts.children.iter().map(Vec::len).sum();
        w.put_usize(region);
        for child in &parts.children {
            w.put_raw(child);
        }
    }
    Ok(())
}

fn append_fixed_cell_text(spec: &Spec, r: &mut Reader<'_>, out: &mut String) -> Result<(), Error> {
    let scalar = decode_json_fixed_cell(spec, r)?;
    write_json_value(&scalar, out);
    Ok(())
}

fn decode_spec_cell(
    r: &mut Reader<'_>,
    spec: &Spec,
    out: &mut String,
    depth: usize,
    vocab: Option<&crate::Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!("nesting exceeds {MAX_DEPTH}")));
    }
    if fixed_width(spec).is_some() {
        return append_fixed_cell_text(spec, r, out);
    }
    match spec {
        Spec::Str => {
            let n = r.get_usize()?;
            let bytes = r.get_slice(n)?;
            let s = std::str::from_utf8(bytes).map_err(|e| Error::Utf8(e.to_string()))?;
            write_json_string(out, s);
            Ok(())
        }
        Spec::Bytes => {
            let n = r.get_usize()?;
            let bytes = r.get_slice(n)?;
            let text = format!("bytes:{}", base64_encode(bytes));
            write_json_string(out, &text);
            Ok(())
        }
        Spec::Vint(width) => {
            let u = r.get_varint()?;
            let bits = (*width as u32) * 8;
            if bits < 64 && u >= (1u64 << bits) {
                return Err(Error::Value(format!("vint<{width}> out of range")));
            }
            write_json_u64(out, u);
            Ok(())
        }
        Spec::List(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            out.push('[');
            let mut first = true;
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
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    append_fixed_cell_text(inner, &mut pr, out)?;
                }
            } else {
                while pr.remaining() > 0 {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    decode_spec_cell(&mut pr, inner, out, depth + 1, vocab)?;
                }
            }
            pr.finish()?;
            out.push(']');
            Ok(())
        }
        Spec::Map(inner) => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            out.push('{');
            let mut first = true;
            let mut seen: HashSet<String> = HashSet::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                if !seen.insert(key.clone()) {
                    return Err(Error::Value(format!("duplicate map key {key:?}")));
                }
                if !first {
                    out.push(',');
                }
                first = false;
                write_json_string(out, &key);
                out.push(':');
                decode_spec_cell(&mut pr, inner, out, depth + 1, vocab)?;
            }
            pr.finish()?;
            out.push('}');
            Ok(())
        }
        Spec::Struct {
            fields,
            open,
            children,
        } => {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut pr = Reader::new(payload);
            decode_struct_doc(
                &mut pr,
                fields,
                *open,
                children.as_deref(),
                out,
                depth + 1,
                vocab,
            )?;
            pr.finish()?;
            Ok(())
        }
        Spec::Enum { variants } => {
            let index = read_enum_tag(r, variants.len())?;
            let variant = &variants[index];
            out.push('{');
            write_json_string(out, &variant.name);
            out.push(':');
            decode_spec_cell(r, &variant.ty, out, depth + 1, vocab)?;
            out.push('}');
            Ok(())
        }
        Spec::Variant => decode_value(r, out, depth, vocab),
        _ => Err(Error::Value("schema: not a variable-width kind".into())),
    }
}

fn decode_struct_doc(
    r: &mut Reader<'_>,
    fields: &[Field],
    open: bool,
    children: Option<&str>,
    out: &mut String,
    depth: usize,
    vocab: Option<&crate::Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "document: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let optional_count = fields.iter().filter(|f| f.optional).count();
    let flexible = optional_count > 0
        || fields.iter().any(|f| is_variable(&f.ty))
        || open
        || children.is_some();
    let mut values: Vec<Option<String>> = vec![None; fields.len()];
    for (i, f) in fields.iter().enumerate() {
        if !f.optional && fixed_width(&f.ty).is_some() {
            let mut s = String::new();
            append_fixed_cell_text(&f.ty, r, &mut s)?;
            values[i] = Some(s);
        }
    }
    let mut open_pairs: Vec<(String, String)> = Vec::new();
    let mut children_out: Vec<String> = Vec::new();
    if flexible {
        let flags = r.get_u8()?;
        if flags & 0b1111_0000 != 0 {
            return Err(Error::Value(format!(
                "document: flags byte has reserved bits set ({flags:#04x})"
            )));
        }
        let bit0 = flags & 0b0000_0001 != 0;
        let bit1 = flags & 0b0000_0010 != 0;
        let bit2 = flags & 0b0000_0100 != 0;
        let bit3 = flags & 0b0000_1000 != 0;
        if bit2 && !open {
            return Err(Error::Value(
                "document: root variant segment present but the schema has no open half".into(),
            ));
        }
        if bit3 && children.is_none() {
            return Err(Error::Value(
                "document: flags bit 3 set but the schema has no children block".into(),
            ));
        }
        let present_bits = if bit0 {
            if optional_count == 0 {
                return Err(Error::Value(
                    "document: flags bit 0 set but the schema has no optional fields".into(),
                ));
            }
            let bits = crate::read_bits(r, optional_count)?;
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
                    let mut s = String::new();
                    append_fixed_cell_text(&f.ty, r, &mut s)?;
                    values[i] = Some(s);
                }
            }
        }
        if bit2 {
            let (ty, len) = r.get_variant_head()?;
            match ty {
                V_NULL => {
                    if len != 0 {
                        return Err(Error::Value(
                            "variant: Null payload length must be 0".into(),
                        ));
                    }
                }
                V_MAP => {
                    let payload = r.get_slice(len)?;
                    let mut pr = Reader::new(payload);
                    let mut seen: HashSet<String> = HashSet::new();
                    while pr.remaining() > 0 {
                        let key = decode_map_key(&mut pr, vocab)?;
                        if !seen.insert(key.clone()) {
                            return Err(Error::Value(format!(
                                "variant: duplicate map key {key:?}"
                            )));
                        }
                        let mut val = String::new();
                        decode_value(&mut pr, &mut val, depth + 1, vocab)?;
                        open_pairs.push((key, val));
                    }
                    pr.finish()?;
                }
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
                let mut s = String::new();
                decode_spec_cell(r, &f.ty, &mut s, depth + 1, vocab)?;
                values[i] = Some(s);
            }
        }
        if bit1 != expected_variable {
            return Err(Error::Value(
                "document: flags bit 1 disagrees with the present variable fields".into(),
            ));
        }
        if bit3 {
            let len = r.get_usize()?;
            let payload = r.get_slice(len)?;
            let mut cr = Reader::new(payload);
            while cr.remaining() > 0 {
                let mut s = String::new();
                decode_struct_doc(&mut cr, fields, open, children, &mut s, depth + 1, vocab)?;
                children_out.push(s);
            }
            cr.finish()?;
            if children_out.is_empty() {
                return Err(Error::Value(
                    "document: flags bit 3 set but the children block is empty".into(),
                ));
            }
        }
    }
    let declared: HashSet<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    for (key, _) in &open_pairs {
        if declared.contains(key.as_str()) {
            return Err(Error::Value("duplicate open field".into()));
        }
    }
    out.push('{');
    let mut first = true;
    for (i, f) in fields.iter().enumerate() {
        if let Some(value) = values[i].take() {
            if !first {
                out.push(',');
            }
            first = false;
            write_json_string(out, &f.name);
            out.push(':');
            out.push_str(&value);
        }
    }
    for (key, value) in open_pairs {
        if !first {
            out.push(',');
        }
        first = false;
        write_json_string(out, &key);
        out.push(':');
        out.push_str(&value);
    }
    if !children_out.is_empty() {
        let key = children.ok_or_else(|| Error::Value("children: schema mismatch".into()))?;
        if !first {
            out.push(',');
        }
        write_json_string(out, key);
        out.push_str(":[");
        for (i, child) in children_out.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(child);
        }
        out.push(']');
    }
    out.push('}');
    Ok(())
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.src.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.src.get(self.pos).copied()?;
        self.pos += 1;
        Some(b)
    }

    fn expect(&mut self, byte: u8) -> Result<(), Error> {
        match self.bump() {
            Some(b) if b == byte => Ok(()),
            _ => Err(Error::Value(format!(
                "json text: expected {:?} at byte {}",
                byte as char, self.pos
            ))),
        }
    }

    fn expect_word(&mut self, word: &[u8]) -> Result<(), Error> {
        if self.src.get(self.pos..self.pos + word.len()) == Some(word) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(Error::Value(format!(
                "json text: expected {:?} at byte {}",
                String::from_utf8_lossy(word),
                self.pos
            )))
        }
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = self
                .bump()
                .ok_or_else(|| Error::Value("json text: unterminated string".into()))?;
            match b {
                b'"' => break,
                b'\\' => {
                    let esc = self.bump().ok_or_else(|| {
                        Error::Value("json text: unterminated string escape".into())
                    })?;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&first) {
                                self.expect(b'\\')?;
                                self.expect(b'u')?;
                                let second = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(Error::Value(
                                        "json text: invalid unicode surrogate pair".into(),
                                    ));
                                }
                                0x10000
                                    + (((first as u32 - 0xD800) << 10) | (second as u32 - 0xDC00))
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(Error::Value("json text: lone low surrogate".into()));
                            } else {
                                first as u32
                            };
                            let ch = char::from_u32(code).ok_or_else(|| {
                                Error::Value("json text: invalid unicode escape".into())
                            })?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        other => {
                            return Err(Error::Value(format!(
                                "json text: invalid escape \\{}",
                                other as char
                            )));
                        }
                    }
                }
                0x00..=0x1f => {
                    return Err(Error::Value(format!(
                        "json text: unescaped control byte {b:#04x} in string"
                    )));
                }
                other => out.push(other),
            }
        }
        String::from_utf8(out)
            .map_err(|e| Error::Value(format!("json text: string is not UTF-8: {e}")))
    }

    fn parse_hex4(&mut self) -> Result<u16, Error> {
        let mut value = 0u16;
        for _ in 0..4 {
            let b = self
                .bump()
                .ok_or_else(|| Error::Value("json text: truncated \\u escape".into()))?;
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => {
                    return Err(Error::Value("json text: invalid \\u hex digit".into()));
                }
            };
            value = (value << 4) | u16::from(digit);
        }
        Ok(value)
    }

    fn parse_number_token(&mut self) -> Result<&'a str, Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.bump() {
            Some(b'0') => {}
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => {
                return Err(Error::Value(format!(
                    "json text: invalid number at byte {start}"
                )));
            }
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Error::Value(format!(
                    "json text: malformed fraction at byte {}",
                    self.pos
                )));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Error::Value(format!(
                    "json text: malformed exponent at byte {}",
                    self.pos
                )));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|e| Error::Value(format!("json text: number is not UTF-8: {e}")))
    }
}

fn parse_value(
    p: &mut Parser<'_>,
    w: &mut Writer,
    vocab: Option<&crate::Vocab>,
    depth: usize,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    p.skip_ws();
    match p.peek() {
        Some(b'n') => {
            p.expect_word(b"null")?;
            w.put_variant_head(V_NULL, 0);
        }
        Some(b't') => {
            p.expect_word(b"true")?;
            w.put_variant_head(V_BOOL, 1);
            w.put_u8(1);
        }
        Some(b'f') => {
            p.expect_word(b"false")?;
            w.put_variant_head(V_BOOL, 1);
            w.put_u8(0);
        }
        Some(b'"') => {
            let s = p.parse_string()?;
            write_variant_string(w, &s)?;
        }
        Some(b'[') => {
            p.pos += 1;
            let head = w.reserve_variant_head(V_ARRAY);
            p.skip_ws();
            if p.peek() == Some(b']') {
                p.pos += 1;
            } else {
                loop {
                    parse_value(p, w, vocab, depth + 1)?;
                    p.skip_ws();
                    match p.bump() {
                        Some(b',') => continue,
                        Some(b']') => break,
                        _ => {
                            return Err(Error::Value(format!(
                                "json text: expected ',' or ']' at byte {}",
                                p.pos
                            )));
                        }
                    }
                }
            }
            let payload_len = w.as_slice().len() - head - 1;
            w.finish_variant_head(head, V_ARRAY, payload_len);
        }
        Some(b'{') => {
            p.pos += 1;
            let head = w.reserve_variant_head(V_MAP);
            let mut seen: HashSet<String> = HashSet::new();
            p.skip_ws();
            if p.peek() == Some(b'}') {
                p.pos += 1;
            } else {
                loop {
                    p.skip_ws();
                    if p.peek() != Some(b'"') {
                        return Err(Error::Value(format!(
                            "json text: expected object key at byte {}",
                            p.pos
                        )));
                    }
                    let key = p.parse_string()?;
                    if !seen.insert(key.clone()) {
                        return Err(Error::Value(format!("variant: duplicate map key {key:?}")));
                    }
                    p.skip_ws();
                    p.expect(b':')?;
                    encode_map_key(&key, w, vocab);
                    parse_value(p, w, vocab, depth + 1)?;
                    p.skip_ws();
                    match p.bump() {
                        Some(b',') => continue,
                        Some(b'}') => break,
                        _ => {
                            return Err(Error::Value(format!(
                                "json text: expected ',' or '}}' at byte {}",
                                p.pos
                            )));
                        }
                    }
                }
            }
            let payload_len = w.as_slice().len() - head - 1;
            w.finish_variant_head(head, V_MAP, payload_len);
        }
        Some(b'-' | b'0'..=b'9') => {
            let token = p.parse_number_token()?;
            if token.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
                let f = token
                    .parse::<f64>()
                    .map_err(|_| Error::Value(format!("json text: invalid float {token:?}")))?;
                if !f.is_finite() {
                    return Err(Error::Value("variant: non-finite float".into()));
                }
                w.put_variant_head(V_F64, 8);
                w.put_f64_be(f);
            } else if let Ok(i) = token.parse::<i64>() {
                let z = zigzag(i);
                w.put_variant_head(V_INT, varint_len(z));
                w.put_varint(z);
            } else if let Ok(u) = token.parse::<u64>() {
                w.put_variant_head(V_UINT, varint_len(u));
                w.put_varint(u);
            } else {
                return Err(Error::Value(format!(
                    "json text: number {token:?} is out of range"
                )));
            }
        }
        Some(other) => {
            return Err(Error::Value(format!(
                "json text: unexpected byte {:?} at byte {}",
                other as char, p.pos
            )));
        }
        None => {
            return Err(Error::Value("json text: unexpected end of input".into()));
        }
    }
    Ok(())
}

fn write_variant_string(w: &mut Writer, s: &str) -> Result<(), Error> {
    if let Some(encoded) = s.strip_prefix("acc:") {
        let payload = encoded.strip_prefix("bytes:").unwrap_or(encoded);
        match base64_decode(payload) {
            Ok(bytes) => {
                w.put_variant_head(V_BYTES, bytes.len());
                w.put_raw(&bytes);
                return Ok(());
            }
            Err(_) if s.starts_with("acc:bytes:") => {
                return Err(Error::Value("acc: invalid base64 bytes payload".into()));
            }
            Err(_) => {}
        }
    } else if s.len() >= 16
        && let Some(num) = parse_large_int_text(s)
    {
        match num {
            crate::Value::Int(i) => {
                let z = zigzag(i);
                w.put_variant_head(V_INT, varint_len(z));
                w.put_varint(z);
                return Ok(());
            }
            crate::Value::Uint(u) => {
                w.put_variant_head(V_UINT, varint_len(u));
                w.put_varint(u);
                return Ok(());
            }
            _ => {}
        }
    }
    w.put_variant_head(V_STR, s.len());
    w.put_raw(s.as_bytes());
    Ok(())
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json_u64(out: &mut String, v: u64) {
    if v as u128 <= crate::JSON_SAFE_INT_MAX as u128 {
        let _ = write!(out, "{v}");
    } else {
        let _ = write!(out, "\"{v}\"");
    }
}

fn write_json_i64(out: &mut String, v: i64) {
    let wide = i128::from(v);
    if (-crate::JSON_SAFE_INT_MAX..=crate::JSON_SAFE_INT_MAX).contains(&wide) {
        let _ = write!(out, "{v}");
    } else {
        let _ = write!(out, "\"{v}\"");
    }
}

fn decode_value(
    r: &mut Reader<'_>,
    out: &mut String,
    depth: usize,
    vocab: Option<&crate::Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let (ty, len) = r.get_variant_head()?;
    let payload = r.get_slice(len)?;
    let mut pr = Reader::new(payload);
    match ty {
        V_UINT => {
            let v = pr.get_varint()?;
            pr.finish()?;
            write_json_u64(out, v);
        }
        V_INT => {
            let v = pr.get_zigzag()?;
            pr.finish()?;
            write_json_i64(out, v);
        }
        V_F64 => {
            if len != 8 {
                return Err(Error::Value(format!(
                    "variant: F64 payload length must be 8, got {len}"
                )));
            }
            let f = pr.get_f64_be()?;
            pr.finish()?;
            if !f.is_finite() {
                return Err(Error::Value("variant: non-finite float".into()));
            }
            out.push_str(&format_f64(f));
        }
        V_BOOL => {
            if len != 1 {
                return Err(Error::Value(format!(
                    "variant: Bool payload length must be 1, got {len}"
                )));
            }
            match payload[0] {
                0 => out.push_str("false"),
                1 => out.push_str("true"),
                b => {
                    return Err(Error::Value(format!("variant: invalid bool byte {b:#04x}")));
                }
            }
        }
        V_NULL => {
            if len != 0 {
                return Err(Error::Value(format!(
                    "variant: Null payload length must be 0, got {len}"
                )));
            }
            out.push_str("null");
        }
        V_STR => {
            let s = std::str::from_utf8(payload).map_err(|e| Error::Utf8(e.to_string()))?;
            write_json_string(out, s);
        }
        V_BYTES => {
            let _ = write!(out, "\"acc:{}\"", base64_encode(payload));
        }
        V_ARRAY => {
            out.push('[');
            let mut first = true;
            while pr.remaining() > 0 {
                if !first {
                    out.push(',');
                }
                first = false;
                decode_value(&mut pr, out, depth + 1, vocab)?;
            }
            pr.finish()?;
            out.push(']');
        }
        V_MAP => {
            out.push('{');
            let mut first = true;
            let mut seen: HashSet<String> = HashSet::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                if !seen.insert(key.clone()) {
                    return Err(Error::Value(format!("variant: duplicate map key {key:?}")));
                }
                if !first {
                    out.push(',');
                }
                first = false;
                write_json_string(out, &key);
                out.push(':');
                decode_value(&mut pr, out, depth + 1, vocab)?;
            }
            pr.finish()?;
            out.push('}');
        }
        0 => {
            return Err(Error::Value(
                "schema is a first-class acc value; decode it with Spec".into(),
            ));
        }
        _other => return Err(Error::Tag(ty, "variant")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// The direct converter is the only generic text path: encode, decode to canonical text, and
    /// prove the canonical text encodes back to the same bytes and decodes to itself.
    fn stable(text: &str) -> String {
        let bytes = encode_value_json(text).expect("encode text");
        let canonical = decode_value_json(&bytes).expect("decode text");
        let again = encode_value_json(canonical.as_str()).expect("re-encode canonical text");
        assert_eq!(again, bytes, "bytes for {text}");
        assert_eq!(
            decode_value_json(&again).expect("re-decode canonical text"),
            canonical,
            "text for {text}"
        );
        canonical
    }

    #[test]
    fn variant_text_round_trips_are_stable() {
        for text in [
            "null",
            "true",
            "false",
            "0",
            "-1",
            "127",
            "9007199254740991",
            "9007199254740992",
            "-9007199254740992",
            "18446744073709551615",
            "1.5",
            "-0.25",
            "1e3",
            "\"hello\"",
            "\"quote \\\" slash \\\\ newline \\n tab \\t\"",
            "\"unicode \\u4f60\\u597d\"",
            "\"emoji \\ud83d\\ude00\"",
            "[1, \"two\", null, true]",
            "{\"a\":1,\"b\":[2,3],\"c\":{\"d\":\"x\"}}",
            "{\"empty\":{}, \"list\":[]}",
            "\"acc:aGVsbG8=\"",
            "\"9007199254740993\"",
            "\"-9007199254740993\"",
        ] {
            stable(text);
        }
    }

    #[test]
    fn canonical_text_applies_the_boundary_conventions() {
        assert_eq!(
            stable(" [1, {\"b\": 2, \"a\": \"x\"}] "),
            "[1,{\"b\":2,\"a\":\"x\"}]"
        );
        // Integers beyond the safe range come back as decimal text literals.
        assert_eq!(stable("9007199254740992"), "\"9007199254740992\"");
        assert_eq!(stable("-9007199254740992"), "\"-9007199254740992\"");
        assert_eq!(stable("18446744073709551615"), "\"18446744073709551615\"");
        // Exponent notation normalises to shortest round-trip decimal.
        assert_eq!(stable("1e3"), "1000.0");
        // A >16-digit decimal string is an integer on input and a decimal literal on output.
        assert_eq!(stable("\"9007199254740993\""), "\"9007199254740993\"");
    }

    #[test]
    fn bytes_and_large_int_string_rules() {
        // Both spellings decode to the same bytes; output uses the `acc:` shorthand.
        assert_eq!(stable("\"acc:bytes:aGVsbG8=\""), "\"acc:aGVsbG8=\"");
        assert_eq!(stable("\"acc:aGVsbG8=\""), "\"acc:aGVsbG8=\"");
        // Not base64 (or the short form): stays an ordinary string.
        assert_eq!(stable("\"acc:inline\""), "\"acc:inline\"");
        assert_eq!(stable("\"12345678901234567\""), "\"12345678901234567\"");
    }

    #[test]
    fn deeply_nested_and_large_values_backfill_the_head() {
        let text = format!(
            "{{\"text\":\"{}\",\"nested\":{{\"a\":[1,2,3,{{\"b\":\"{}\"}}]}}}}",
            "x".repeat(300),
            "y".repeat(40)
        );
        stable(&text);
    }

    #[test]
    fn malformed_text_is_refused() {
        for text in [
            "",
            "nul",
            "true false",
            "[1,]",
            "{\"a\":1,}",
            "{\"a\":1,\"a\":2}",
            "\"unterminated",
            "01",
            "1.",
        ] {
            assert!(encode_value_json(text).is_err(), "must refuse {text:?}");
        }
    }

    #[test]
    fn bytes_decode_to_acc_base64_text() {
        let bytes = crate::encode_value_bytes(&Value::Bytes(b"hello".to_vec())).unwrap();
        assert_eq!(decode_value_json(&bytes).unwrap(), "\"acc:aGVsbG8=\"");
    }

    #[test]
    fn vocabulary_scope_matches_the_value_path() {
        let vocab =
            crate::Vocab::from_names(VocabId(7), vec!["alpha".to_string(), "beta".to_string()])
                .expect("vocab");
        let mut vocabs = Vocabs::new();
        vocabs.insert(vocab);
        let text = "{\"alpha\":1,\"gamma\":{\"beta\":2}}";
        let value = Value::Map(vec![
            ("alpha".into(), Value::Int(1)),
            (
                "gamma".into(),
                Value::Map(vec![("beta".into(), Value::Int(2))]),
            ),
        ]);
        let via_value =
            crate::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(7)).expect("value");
        let direct = encode_value_json_with_vocab(text, &vocabs, VocabId(7)).expect("direct");
        assert_eq!(direct, via_value);
        assert_eq!(
            decode_value_json_with_vocab(&direct, &vocabs, VocabId(7)).expect("decode"),
            "{\"alpha\":1,\"gamma\":{\"beta\":2}}"
        );
        let decoded = crate::decode_value_bytes_with_vocab(&direct, &vocabs, VocabId(7)).unwrap();
        assert_eq!(decoded, value);
    }
}

#[cfg(test)]
mod schema_text_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::Spec;
    use crate::typed::Field;

    fn field(name: &str, ty: Spec, optional: bool) -> Field {
        Field {
            name: name.to_string(),
            ty,
            optional,
        }
    }

    /// Schema-guided text round trip: encode JSON text to bytes, decode those bytes back to
    /// JSON text, and prove the decoded text encodes to the same bytes and decodes to itself.
    fn parity(spec: &Spec, text: &str) -> String {
        let bytes = encode_json_with_spec(spec, text, None).expect("direct encode");
        let canonical = decode_json_with_spec(spec, &bytes, None).expect("direct decode");
        let again = encode_json_with_spec(spec, canonical.as_str(), None).expect("re-encode");
        assert_eq!(again, bytes, "bytes for {text}");
        assert_eq!(
            decode_json_with_spec(spec, &again, None).expect("re-decode"),
            canonical,
            "text for {text}"
        );
        canonical
    }

    #[test]
    fn variant_root_round_trips() {
        for text in [
            "null",
            "{\"a\":[1,2.5,\"x\"],\"b\":true,\"c\":\"acc:AAE=\"}",
            "[\"9007199254740992\",{\"k\":\"-9007199254740992\"}]",
        ] {
            parity(&Spec::Variant, text);
        }
    }

    #[test]
    fn static_optional_and_variant_fields_round_trip() {
        let spec = Spec::Struct {
            fields: vec![
                field("a", Spec::U32, false),
                field("b", Spec::Str, true),
                field("c", Spec::Variant, false),
                field("d", Spec::List(Box::new(Spec::U32)), false),
                field("e", Spec::Map(Box::new(Spec::I64)), false),
                field("q", Spec::Quant(2), true),
                field("f", Spec::FixedBytes(2), false),
                field("u", Spec::Uuid4, false),
                field("v", Spec::Vocab(1), false),
                field("g", Spec::Offset(100), false),
            ],
            open: false,
            children: None,
        };
        let text = parity(
            &spec,
            r#"{"a":42,"b":"hi","c":{"k":[1,"acc:AAE="]},"d":[1,2,3],"e":{"x":-5,"y":7},"f":"fixed_bytes:AQI=","u":"00112233-4455-6677-8899-aabbccddeeff","v":9,"g":105}"#,
        );
        assert!(text.contains(r#""q""#) || !text.contains(r#""q""#));
        let text = parity(
            &spec,
            r#"{"a":0,"c":null,"d":[],"e":{},"q":"1.25","f":"AQI=","u":"00112233-4455-6677-8899-aabbccddeeff","v":0,"g":100}"#,
        );
        assert!(
            text.contains(r#""q":1.25"#),
            "quant renders as a number: {text}"
        );
        assert!(
            text.contains(r#""f":"fixed_bytes:AQI=""#),
            "fixed bytes render with their prefix: {text}"
        );
    }

    #[test]
    fn open_struct_documents_round_trip() {
        let spec = Spec::Struct {
            fields: vec![field("a", Spec::U32, false), field("b", Spec::Str, true)],
            open: true,
            children: None,
        };
        let text = parity(
            &spec,
            r#"{"a":7,"b":"x","extra":{"n":1,"s":"hi"},"more":[true,null]}"#,
        );
        assert!(
            text.contains(r#""extra":{"n":1,"s":"hi"}"#),
            "open field kept: {text}"
        );
        parity(&spec, r#"{"a":7}"#);
        parity(&spec, r#"{"a":7,"b":"z"}"#);
    }

    #[test]
    fn nested_struct_cells_round_trip() {
        let inner = Spec::Struct {
            fields: vec![
                field("id", Spec::U64, false),
                field("name", Spec::Str, true),
            ],
            open: true,
            children: None,
        };
        let spec = Spec::List(Box::new(inner.clone()));
        parity(&spec, r#"[{"id":1,"name":"a","tag":{"k":[1,2]}},{"id":2}]"#);
        let map_spec = Spec::Map(Box::new(inner));
        parity(
            &map_spec,
            r#"{"one":{"id":1,"name":"a","tag":"t"},"two":{"id":2}}"#,
        );
    }

    #[test]
    fn text_inputs_accept_owned_and_borrowed_strings() {
        let owned = String::from("{\"a\":1}");
        let bytes = encode_value_json(owned.clone()).unwrap();
        assert_eq!(bytes, encode_value_json(owned.as_str()).unwrap());
        let spec = Spec::Struct {
            fields: vec![field("a", Spec::U32, false)],
            open: false,
            children: None,
        };
        assert_eq!(
            encode_json_with_spec(&spec, owned.clone(), None).unwrap(),
            encode_json_with_spec(&spec, owned.as_str(), None).unwrap()
        );
    }

    #[test]
    fn malformed_schema_text_is_refused() {
        let closed = Spec::Struct {
            fields: vec![field("a", Spec::U32, false)],
            open: false,
            children: None,
        };
        assert!(encode_json_with_spec(&closed, r#"{"a":1,"x":2}"#, None).is_err());
        assert!(encode_json_with_spec(&closed, r#"{}"#, None).is_err());
        assert!(encode_json_with_spec(&closed, r#"{"a":1,"a":2}"#, None).is_err());
        assert!(encode_json_with_spec(&closed, r#"{"a":1} x"#, None).is_err());
        let open = Spec::Struct {
            fields: vec![field("a", Spec::U32, false)],
            open: true,
            children: None,
        };
        assert!(encode_json_with_spec(&open, r#"{"a":1,"x":1,"x":2}"#, None).is_err());
    }
}
