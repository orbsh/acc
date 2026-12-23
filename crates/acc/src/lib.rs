//! acc — the schema-driven binary wire format (ADR 0080).
//!
//! Layers that share this crate:
//!
//! * **Declared values** — closed types encode their fields by the schema: a presence bitmap
//!   for optional fields, positional values in declaration order, no field names, no type
//!   bytes, and no frame lengths (`acc_derive::AccWire` generates `Encode` / `Decode` for Rust
//!   types). This layer is untouched by ADR-0014.
//! * **The variant layer** — the self-describing, schema-less value layer (`variant`): one head
//!   byte `payload_len << 4 | type` (payload 0..14 inline, 15 = escape vint), then the payload;
//!   payload lengths bound every value so a subtree is skipped from its head alone. `Records`
//!   stays a struct array in this layer.
//! * **Struct documents** — schema-driven records (`Spec::Struct`): ordered regions
//!   (`fixed | flags | bitmap | optional fixed | root variant segment | variable cells`), cells
//!   with no tag and no length (fixed width) or self-delimiting cells (variable width). Optional
//!   fields ride a presence bitmap; an open root half is one variant value.
//! * **Typed collections** — a schema-bearing homogeneous container: `[schema value][container
//!   kind byte][data area]`; `TypedRecords` is the `array` case over a struct schema. A schema is
//!   a first-class acc value: tag `TAG_SCHEMA = 0` followed by the compact schema grammar (kinds
//!   0..25, kind 25 is a reference into a caller-owned [`SchemaVocab`]).
//!
//! A framed message on the wire is one version byte (`VERSION`) followed by the encoded value.
//! `vint` is the unsigned prefix-monotonic variable integer (first-byte leading ones give the
//! width, payload big-endian, byte order equals value order); signed fixed fields are
//! two's-complement big-endian and the variant layer's signed integers are ZigZag vints over the
//! same layout; non-minimal widths are refused.
//!
//! Vocabulary scopes (ADR-0003/ADR-0012) live in `vocab`: map keys carry their own form in one
//! key vint (`0` = inline string, `n >= 1` = vocabulary id). Encoding resolves against the
//! caller-owned tables read-only and never interns; allocation is the caller's.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]

use serde_json::{Map, Number, Value as JsonValue};
use std::collections::{HashMap, HashSet};
use std::fmt;

mod access;
mod json_schema;
pub use json_text::{
    decode_json_with_spec, decode_value_json, decode_value_json_with_vocab, encode_json_with_spec,
    encode_value_json, encode_value_json_with_vocab,
};
mod json_text;
mod schema_vocab;
mod typed;
mod value;
mod vocab;
pub use access::{
    FieldSpan, decode_field, field_span, remove_field, replace_field, write_field_in_place,
};
pub use schema_vocab::{SchemaVocab, SchemaVocabs};
pub use typed::{
    Field, IntEncoding, Options, Spec, TypedCell, TypedDocument, TypedOpenDocument, TypedRecords,
    decode_typed_bytes, decode_typed_bytes_with, decode_typed_document_cell,
    decode_typed_document_cell_with, decode_value_with_spec, decode_with_spec, encode_typed_bytes,
    encode_typed_bytes_with, encode_typed_document_cell, encode_typed_document_cell_with,
    encode_value_with_spec, encode_with_spec,
};
pub use value::Value;
pub use vocab::{Vocab, VocabId, Vocabs};

/// Wire format version: the first byte of every framed message (frames and uplink outflows).
/// v10 is the ADR-0014 storage-first value model: schema kinds, variant head bytes, document
/// regions, per-entry map keys and typed collections. Fluxen action-schema changes do not move
/// this byte; fluxen owns its protocol version separately (fluxen ADR-0084).
pub const VERSION: u8 = 10;

/// Maximum nesting depth of a schema tree and of the values that follow it.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("unexpected end of input")]
    Eof,
    #[error("invalid utf-8: {0}")]
    Utf8(String),
    #[error("varint is not minimal")]
    OverlongVarint,
    #[error("varint overflows u64")]
    VarintOverflow,
    #[error("invalid tag {0:#04x}: {1}")]
    Tag(u8, &'static str),
    #[error("invalid variant {0} for {1}")]
    Variant(u8, &'static str),
    #[error("invalid value: {0}")]
    Value(String),
    #[error("trailing bytes after value")]
    Trailing,
    #[error("unsupported wire version {0}")]
    Version(u8),
    #[error("write failed: {0}")]
    Write(String),
}

// ---------------------------------------------------------------------------------------------
// Writer / Reader
// ---------------------------------------------------------------------------------------------

/// Prefix byte for width `w` (1..=8): `w-1` leading ones then a zero terminator; width 9 is 0xFF.
fn varint_prefix(w: usize) -> u8 {
    if w >= 9 {
        0xff
    } else {
        ((!(0xffffu16 >> (w - 1))) >> 8) as u8
    }
}

/// Narrowest width (1..=9) whose payload holds `v`: width 1 carries 7 bits, then each extra
/// byte adds 7 payload bits up to width 8 (56 bits); width 9 carries the full 64-bit value.
fn varint_width(v: u64) -> usize {
    if v >= 1u64 << 56 {
        return 9;
    }
    let mut w = 1usize;
    loop {
        let payload_bits = (w - 1) * 8 + (8 - w);
        if v < 1u64 << payload_bits {
            return w;
        }
        w += 1;
    }
}

/// Width in bytes of the prefix-monotonic encoding of `v` (1..=9).
pub(crate) fn varint_len(v: u64) -> usize {
    varint_width(v)
}

/// Zigzag mapping for variant signed integers.
pub(crate) fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// Bytes spent on a variant head carrying a payload of `payload_len` bytes.
pub(crate) fn variant_head_len(payload_len: usize) -> usize {
    if payload_len < 15 {
        1
    } else {
        1 + varint_len(payload_len as u64)
    }
}

#[derive(Debug, Default)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Adopt an existing buffer (cleared) so a loop that emits many frames reuses one allocation.
    pub fn with_buffer(mut buf: Vec<u8>) -> Self {
        buf.clear();
        Self { buf }
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub fn put_u8(&mut self, b: u8) {
        self.buf.push(b);
    }

    pub fn put_raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Prefix-monotonic unsigned varint (ADR-0011): width `w` in 1..=9 has `w-1` leading ones
    /// followed by a zero terminator in its first byte; `w = 9` is `0xFF` plus the full 8-byte
    /// big-endian `u64`. Payload bits are big-endian within the width, so byte order equals
    /// value order.
    pub fn put_varint(&mut self, v: u64) {
        let w = varint_width(v);
        if w == 9 {
            self.buf.push(0xff);
            self.buf.extend_from_slice(&v.to_be_bytes());
            return;
        }
        self.buf
            .push(varint_prefix(w) | ((v >> ((w - 1) * 8)) as u8 & ((0xffu16 >> w) as u8)));
        let low = v & ((1u64 << ((w - 1) * 8)) - 1);
        let lb = low.to_be_bytes();
        self.buf.extend_from_slice(&lb[8 - (w - 1)..]);
    }

    pub fn put_usize(&mut self, v: usize) {
        self.put_varint(v as u64);
    }

    /// Zigzag: 0→0, −1→1, 1→2, −2→3, … so small magnitudes take one byte either way.
    pub fn put_zigzag(&mut self, v: i64) {
        self.put_varint(zigzag(v));
    }

    pub fn put_str(&mut self, s: &str) {
        self.put_usize(s.len());
        self.buf.extend_from_slice(s.as_bytes());
    }

    pub fn put_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// IEEE 754 big-endian, used by the v10 variant layer and schema cells (ADR-0014).
    pub fn put_f64_be(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn put_f32_be(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    /// Reserve one byte for a variant head before its payload is written; pair with
    /// [`Writer::finish_variant_head`] to fill the payload length (backfilling the escape vint when the
    /// payload is 15 bytes or longer). The JSON-text encoder uses this to write straight from text
    /// without an intermediate tree or a second sizing pass.
    pub(crate) fn reserve_variant_head(&mut self, ty: u8) -> usize {
        let pos = self.buf.len();
        self.buf.push(ty);
        pos
    }

    /// Fill a reserved variant head with the payload length now that the payload is written.
    pub(crate) fn finish_variant_head(&mut self, pos: usize, ty: u8, payload_len: usize) {
        if payload_len < 15 {
            self.buf[pos] = ((payload_len as u8) << 4) | ty;
            return;
        }
        let width = varint_len(payload_len as u64);
        let old_len = self.buf.len();
        self.buf.resize(old_len + width, 0);
        self.buf.copy_within(pos + 1..old_len, pos + 1 + width);
        self.buf[pos] = 0xf0 | ty;
        let mut encoded = Writer::new();
        encoded.put_usize(payload_len);
        self.buf[pos + 1..pos + 1 + width].copy_from_slice(&encoded.buf);
    }

    /// Write a variant head byte, using the escape form when the payload is 15 bytes or more.
    pub fn put_variant_head(&mut self, ty: u8, payload_len: usize) {
        if payload_len < 15 {
            self.put_u8(((payload_len as u8) << 4) | ty);
        } else {
            self.put_u8(0xf0 | ty);
            self.put_usize(payload_len);
        }
    }

    /// Reserve one byte for a `payload_len` vint and return its position; the caller writes the
    /// payload after it and calls [`Writer::finish_payload_len`]. The reservation is optimistic:
    /// small payloads fill the byte in place, while a payload needing a wider vint shifts the
    /// payload right once. No temporary container buffer is involved.
    pub fn reserve_payload_len(&mut self) -> usize {
        let pos = self.buf.len();
        self.buf.push(0);
        pos
    }

    /// Fill the placeholder reserved by [`Writer::reserve_payload_len`] with the byte length of
    /// the payload written after it, widening the vint and shifting that payload when needed.
    pub fn finish_payload_len(&mut self, pos: usize) -> Result<(), Error> {
        let payload_len = self.buf.len() - pos - 1;
        let width = varint_width(payload_len as u64);
        if width == 1 {
            self.buf[pos] = payload_len as u8;
            return Ok(());
        }
        let extra = width - 1;
        let old_len = self.buf.len();
        self.buf.resize(old_len + extra, 0);
        self.buf.copy_within(pos + 1..old_len, pos + 1 + extra);
        let mut encoded = Writer::new();
        encoded.put_usize(payload_len);
        if encoded.buf.len() != width {
            return Err(Error::Value("payload_len: vint width overflow".into()));
        }
        self.buf[pos..pos + width].copy_from_slice(&encoded.buf);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn get_u8(&mut self) -> Result<u8, Error> {
        let b = *self.data.get(self.pos).ok_or(Error::Eof)?;
        self.pos += 1;
        Ok(b)
    }

    pub fn get_slice(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::Eof)?;
        let slice = self.data.get(self.pos..end).ok_or(Error::Eof)?;
        self.pos = end;
        Ok(slice)
    }

    pub fn get_varint(&mut self) -> Result<u64, Error> {
        let first = self.get_u8()?;
        let w = first.leading_ones() as usize + 1;
        let value = if w == 9 {
            let bytes = self.get_slice(8)?;
            let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
            u64::from_be_bytes(arr)
        } else {
            let bytes = self.get_slice(w - 1)?;
            let payload_bits = (w - 1) * 8 + (8 - w);
            let hi = (first & ((0xffu16 >> w) as u8)) as u64;
            let mut low: u64 = 0;
            for &b in bytes {
                low = (low << 8) | b as u64;
            }
            (hi << (payload_bits - (8 - w))) | low
        };
        // Minimal encoding: the width must be the narrowest one that holds the value.
        if varint_width(value) != w {
            return Err(Error::OverlongVarint);
        }
        Ok(value)
    }

    pub fn get_usize(&mut self) -> Result<usize, Error> {
        let v = self.get_varint()?;
        usize::try_from(v).map_err(|_| Error::VarintOverflow)
    }

    pub fn get_zigzag(&mut self) -> Result<i64, Error> {
        let z = self.get_varint()?;
        Ok(((z >> 1) as i64) ^ -((z & 1) as i64))
    }

    pub fn get_str(&mut self) -> Result<String, Error> {
        let len = self.get_usize()?;
        let bytes = self.get_slice(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|e| Error::Utf8(e.to_string()))
    }

    pub fn get_f64(&mut self) -> Result<f64, Error> {
        let bytes = self.get_slice(8)?;
        let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
        Ok(f64::from_le_bytes(arr))
    }

    pub fn get_f64_be(&mut self) -> Result<f64, Error> {
        let bytes = self.get_slice(8)?;
        let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::Eof)?;
        Ok(f64::from_be_bytes(arr))
    }

    pub fn get_f32_be(&mut self) -> Result<f32, Error> {
        let bytes = self.get_slice(4)?;
        let arr: [u8; 4] = bytes.try_into().map_err(|_| Error::Eof)?;
        Ok(f32::from_be_bytes(arr))
    }

    /// Read one variant head byte and return `(type, payload_len)`; the payload follows.
    pub fn get_variant_head(&mut self) -> Result<(u8, usize), Error> {
        let head = self.get_u8()?;
        let ty = head & 0x0f;
        let hi = head >> 4;
        let len = if hi == 15 {
            self.get_usize()?
        } else {
            hi as usize
        };
        Ok((ty, len))
    }

    /// Reject trailing bytes: one value occupies the whole input.
    pub fn finish(&self) -> Result<(), Error> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(Error::Trailing)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Traits
// ---------------------------------------------------------------------------------------------

/// Encode into the `acc` wire.
pub trait Encode {
    fn encode(&self, w: &mut Writer) -> Result<(), Error>;
}

/// Decode from the `acc` wire.
pub trait Decode: Sized {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error>;
}

/// The struct-level half of the encoding: the presence bitmap and the positional fields.
///
/// Used by the packed headers (a node header or an action header carries the first bits of the
/// payload's bitmap in the spare bits of the kind byte) and by `Encode` / `Decode` themselves.
pub trait Fields: Sized {
    const OPTIONALS: usize;
    /// Bit `i` set = optional field `i` (in declaration order) is present.
    fn presence(&self) -> u64;
    /// Write the field values in declaration order: required values, and present optional values.
    fn encode_fields(&self, w: &mut Writer) -> Result<(), Error>;
    /// Read the field values in declaration order using `bits` for optional presence.
    fn decode_fields(r: &mut Reader<'_>, bits: u64) -> Result<Self, Error>;
}

/// Write `m` presence bits as `ceil(m/8)` bytes, LSB first.
pub fn write_bits(w: &mut Writer, bits: u64, m: usize) {
    let bytes = m.div_ceil(8);
    for i in 0..bytes {
        w.put_u8(((bits >> (8 * i)) & 0xff) as u8);
    }
}

/// Read `m` presence bits as `ceil(m/8)` bytes, LSB first.
pub fn read_bits(r: &mut Reader<'_>, m: usize) -> Result<u64, Error> {
    let bytes = m.div_ceil(8);
    let mut bits = 0u64;
    for i in 0..bytes {
        let b = r.get_u8()?;
        bits |= (b as u64) << (8 * i);
    }
    Ok(bits)
}

// ---------------------------------------------------------------------------------------------
// Primitive impls
// ---------------------------------------------------------------------------------------------

impl Encode for bool {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_u8(u8::from(*self));
        Ok(())
    }
}

impl Decode for bool {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        match r.get_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(Error::Tag(b, "bool")),
        }
    }
}

impl Encode for String {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_str(self);
        Ok(())
    }
}

impl Decode for String {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.get_str()
    }
}

impl Encode for str {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_str(self);
        Ok(())
    }
}

macro_rules! unsigned {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, w: &mut Writer) -> Result<(), Error> {
                w.put_varint(*self as u64);
                Ok(())
            }
        }
        impl Decode for $t {
            fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
                let v = r.get_varint()?;
                <$t>::try_from(v).map_err(|_| Error::Value(format!(
                    "{} out of range for {}", v, stringify!($t)
                )))
            }
        }
    )*};
}
unsigned!(u8, u16, u32, u64, usize);

macro_rules! signed {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, w: &mut Writer) -> Result<(), Error> {
                w.put_zigzag(*self as i64);
                Ok(())
            }
        }
        impl Decode for $t {
            fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
                let v = r.get_zigzag()?;
                <$t>::try_from(v).map_err(|_| Error::Value(format!(
                    "{} out of range for {}", v, stringify!($t)
                )))
            }
        }
    )*};
}
signed!(i8, i16, i32, i64);

impl Encode for f64 {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_f64(*self);
        Ok(())
    }
}

impl Decode for f64 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.get_f64()
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_usize(self.len());
        for item in self {
            item.encode(w)?;
        }
        Ok(())
    }
}

impl<T: Encode> Encode for [T] {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_usize(self.len());
        for item in self {
            item.encode(w)?;
        }
        Ok(())
    }
}

impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        (**self).encode(w)
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let len = r.get_usize()?;
        // Bound the pre-allocation by the remaining bytes: each item takes at least one byte.
        let cap = len.min(r.remaining());
        let mut out = Vec::with_capacity(cap);
        for _ in 0..len {
            out.push(T::decode(r)?);
        }
        Ok(out)
    }
}

impl<T: Encode, const N: usize> Encode for [T; N] {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        for item in self {
            item.encode(w)?;
        }
        Ok(())
    }
}

impl<T: Decode, const N: usize> Decode for [T; N] {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut items = Vec::with_capacity(N);
        for _ in 0..N {
            items.push(T::decode(r)?);
        }
        items
            .try_into()
            .map_err(|_| Error::Value("fixed array length mismatch".into()))
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        match self {
            None => {
                w.put_u8(0);
                Ok(())
            }
            Some(v) => {
                w.put_u8(1);
                v.encode(w)
            }
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        match r.get_u8()? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(r)?)),
            b => Err(Error::Tag(b, "option")),
        }
    }
}

impl<T: Encode> Encode for Box<T> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        (**self).encode(w)
    }
}

impl<T: Decode> Decode for Box<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        Ok(Box::new(T::decode(r)?))
    }
}

// ---------------------------------------------------------------------------------------------
// The generic value layer (serde_json::JsonValue)
// ---------------------------------------------------------------------------------------------

/// The schema value marker (ADR-0006): a schema as data (`Spec`). The variant type nibble 0 is
/// reserved for it, so a variant decoder refuses it.
pub(crate) const TAG_SCHEMA: u8 = 0;

/// Variant layer type nibbles (ADR-0013, ADR-0014). Type 0 is reserved for the schema value.
pub(crate) const V_UINT: u8 = 1;
pub(crate) const V_INT: u8 = 2;
pub(crate) const V_F64: u8 = 3;
pub(crate) const V_BOOL: u8 = 4;
pub(crate) const V_NULL: u8 = 5;
pub(crate) const V_STR: u8 = 6;
pub(crate) const V_BYTES: u8 = 7;
pub(crate) const V_ARRAY: u8 = 8;
pub(crate) const V_MAP: u8 = 9;

/// Standard base64 (with padding) used at JSON boundaries for bytes cells.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decode standard base64 (with padding) back to bytes.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, Error> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let raw = text.as_bytes();
    if !raw.len().is_multiple_of(4) {
        return Err(Error::Value(
            "acc: base64 length is not a multiple of 4".into(),
        ));
    }
    let mut out = Vec::with_capacity(raw.len() / 4 * 3);
    for (index, chunk) in raw.chunks(4).enumerate() {
        let last = index + 1 == raw.len() / 4;
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        if pad > 0 && (!last || pad > 2) {
            return Err(Error::Value("acc: invalid base64 padding".into()));
        }
        let a = val(chunk[0]).ok_or_else(|| Error::Value("acc: invalid base64 character".into()))?
            as u32;
        let b = val(chunk[1]).ok_or_else(|| Error::Value("acc: invalid base64 character".into()))?
            as u32;
        let c = if chunk[2] == b'=' {
            0
        } else {
            val(chunk[2]).ok_or_else(|| Error::Value("acc: invalid base64 character".into()))?
                as u32
        };
        let d = if chunk[3] == b'=' {
            0
        } else {
            val(chunk[3]).ok_or_else(|| Error::Value("acc: invalid base64 character".into()))?
                as u32
        };
        if chunk[2] == b'=' && chunk[3] != b'=' {
            return Err(Error::Value("acc: invalid base64 padding".into()));
        }
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

pub(crate) fn encode_map_key(name: &str, w: &mut Writer, vocab: Option<&Vocab>) {
    if let Some(id) = vocab.and_then(|v| v.id_of(name)) {
        w.put_varint(id);
    } else {
        w.put_varint(0);
        w.put_str(name);
    }
}

/// Bytes spent on one map entry key in the per-entry key grammar.
pub(crate) fn map_key_len(name: &str, vocab: Option<&Vocab>) -> usize {
    if let Some(id) = vocab.and_then(|v| v.id_of(name)) {
        varint_len(id)
    } else {
        1 + varint_len(name.len() as u64) + name.len()
    }
}

fn ensure_unique_variant_pairs(pairs: &[(String, Value)]) -> Result<(), Error> {
    if pairs.len() <= 16 {
        for i in 0..pairs.len() {
            for j in 0..i {
                if pairs[i].0 == pairs[j].0 {
                    return Err(Error::Value(format!(
                        "variant: duplicate map key {:?}",
                        pairs[i].0
                    )));
                }
            }
        }
    } else {
        let mut seen = HashSet::with_capacity(pairs.len());
        for (k, _) in pairs {
            if !seen.insert(k.as_str()) {
                return Err(Error::Value(format!("variant: duplicate map key {k:?}")));
            }
        }
    }
    Ok(())
}

pub(crate) fn decode_map_key(r: &mut Reader<'_>, vocab: Option<&Vocab>) -> Result<String, Error> {
    let key = r.get_varint()?;
    if key == 0 {
        r.get_str()
    } else {
        let vocab = vocab
            .ok_or_else(|| Error::Value(format!("map key id {key} needs a vocabulary scope")))?;
        vocab
            .name(key)
            .map(str::to_owned)
            .ok_or_else(|| Error::Value(format!("vocabulary {}: unknown key id {key}", vocab.id())))
    }
}

fn variant_payload_len(v: &Value, depth: usize, vocab: Option<&Vocab>) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    Ok(match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Uint(u) => varint_len(*u),
        Value::Int(i) => varint_len(zigzag(*i)),
        Value::Float(f) => {
            if !f.is_finite() {
                return Err(Error::Value("variant: non-finite float".into()));
            }
            8
        }
        Value::Str(s) => s.len(),
        Value::Bytes(b) => b.len(),
        Value::List(items) => {
            let mut len = 0usize;
            for item in items {
                len += variant_total_len(item, depth + 1, vocab)?;
            }
            len
        }
        Value::Map(pairs) => {
            let mut len = 0usize;
            for (k, val) in pairs {
                len += map_key_len(k, vocab);
                len += variant_total_len(val, depth + 1, vocab)?;
            }
            len
        }
    })
}

/// Total encoded bytes of one variant value (head plus payload).
pub(crate) fn variant_total_len(
    v: &Value,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    let payload = variant_payload_len(v, depth, vocab)?;
    Ok(variant_head_len(payload) + payload)
}

/// Payload bytes of a variant map over borrowed entries (the open-root segment).
fn variant_map_pairs_payload_len(
    pairs: &[(&str, &Value)],
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let mut payload = 0usize;
    for (k, val) in pairs {
        payload += map_key_len(k, vocab);
        payload += variant_total_len(val, depth + 1, vocab)?;
    }
    Ok(payload)
}

/// Encode a variant map over borrowed entries directly (no intermediate `Value::Map` clone).
pub(crate) fn encode_variant_map_pairs(
    pairs: &[(&str, &Value)],
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    let payload = variant_map_pairs_payload_len(pairs, depth, vocab)?;
    w.put_variant_head(V_MAP, payload);
    for (k, val) in pairs {
        encode_map_key(k, w, vocab);
        encode_variant(val, w, depth + 1, vocab)?;
    }
    Ok(())
}

/// Encode one native value into the self-describing variant layer (ADR-0013/0014):
/// `head = len << 4 | type`, escape `0xF0 | type` + vint len for payloads of 15+ bytes.
/// A sizing pass computes the payload length so the payload is written straight into `w`
/// (no per-value temporary buffer or copy).
pub(crate) fn encode_variant(
    v: &Value,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match v {
        Value::Null => {
            w.put_variant_head(V_NULL, 0);
            Ok(())
        }
        Value::Bool(b) => {
            w.put_variant_head(V_BOOL, 1);
            w.put_u8(u8::from(*b));
            Ok(())
        }
        Value::Uint(u) => {
            w.put_variant_head(V_UINT, varint_len(*u));
            w.put_varint(*u);
            Ok(())
        }
        Value::Int(i) => {
            let z = zigzag(*i);
            w.put_variant_head(V_INT, varint_len(z));
            w.put_varint(z);
            Ok(())
        }
        Value::Float(f) => {
            if !f.is_finite() {
                return Err(Error::Value("variant: non-finite float".into()));
            }
            w.put_variant_head(V_F64, 8);
            w.put_f64_be(*f);
            Ok(())
        }
        Value::Str(s) => {
            w.put_variant_head(V_STR, s.len());
            w.put_raw(s.as_bytes());
            Ok(())
        }
        Value::Bytes(b) => {
            w.put_variant_head(V_BYTES, b.len());
            w.put_raw(b);
            Ok(())
        }
        Value::List(items) => {
            let mut len = 0usize;
            for item in items {
                len += variant_total_len(item, depth + 1, vocab)?;
            }
            w.put_variant_head(V_ARRAY, len);
            for item in items {
                encode_variant(item, w, depth + 1, vocab)?;
            }
            Ok(())
        }
        Value::Map(pairs) => {
            ensure_unique_variant_pairs(pairs)?;
            let mut len = 0usize;
            for (k, val) in pairs {
                len += map_key_len(k, vocab);
                len += variant_total_len(val, depth + 1, vocab)?;
            }
            w.put_variant_head(V_MAP, len);
            for (k, val) in pairs {
                encode_map_key(k, w, vocab);
                encode_variant(val, w, depth + 1, vocab)?;
            }
            Ok(())
        }
    }
}

pub(crate) fn decode_variant(
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<Value, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let head = r.get_u8()?;
    let ty = head & 0x0f;
    let hi = head >> 4;
    let len = if hi == 15 {
        r.get_usize()?
    } else {
        hi as usize
    };
    let payload = r.get_slice(len)?;
    let mut pr = Reader::new(payload);
    let value = match ty {
        V_UINT => Value::Uint(pr.get_varint()?),
        V_INT => Value::Int(pr.get_zigzag()?),
        V_F64 => {
            if len != 8 {
                return Err(Error::Value(format!(
                    "variant: F64 payload length must be 8, got {len}"
                )));
            }
            let f = pr.get_f64_be()?;
            if !f.is_finite() {
                return Err(Error::Value("variant: non-finite float".into()));
            }
            Value::Float(f)
        }
        V_BOOL => {
            if len != 1 {
                return Err(Error::Value(format!(
                    "variant: Bool payload length must be 1, got {len}"
                )));
            }
            match pr.get_u8()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                b => return Err(Error::Value(format!("variant: invalid bool byte {b:#04x}"))),
            }
        }
        V_NULL => {
            if len != 0 {
                return Err(Error::Value(format!(
                    "variant: Null payload length must be 0, got {len}"
                )));
            }
            Value::Null
        }
        V_STR => {
            let bytes = pr.get_slice(len)?;
            let s = std::str::from_utf8(bytes)
                .map_err(|e| Error::Utf8(e.to_string()))?
                .to_owned();
            Value::Str(s)
        }
        V_BYTES => {
            let bytes = pr.get_slice(len)?;
            Value::Bytes(bytes.to_vec())
        }
        V_ARRAY => {
            let mut items = Vec::new();
            while pr.remaining() > 0 {
                items.push(decode_variant(&mut pr, depth + 1, vocab)?);
            }
            Value::List(items)
        }
        V_MAP => {
            let mut pairs = Vec::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                let val = decode_variant(&mut pr, depth + 1, vocab)?;
                pairs.push((key, val));
            }
            ensure_unique_variant_pairs(&pairs)?;
            Value::Map(pairs)
        }
        0 => {
            return Err(Error::Value(
                "schema is a first-class acc value; decode it with Spec".into(),
            ));
        }
        _other => return Err(Error::Tag(head, "variant")),
    };
    pr.finish()?;
    Ok(value)
}

/// Skip one variant value from its head alone (unknown types included): the payload length
/// bounds the span, so path walks over a variant jump non-target subtrees in O(1).
pub(crate) fn skip_variant(r: &mut Reader<'_>) -> Result<(), Error> {
    let (_, len) = r.get_variant_head()?;
    let _ = r.get_slice(len)?;
    Ok(())
}

pub(crate) const JSON_SAFE_INT_MAX: i128 = 9_007_199_254_740_991;

/// Render a signed integer as a JSON number when it fits JSON's exact integer range
/// (±(2^53 - 1), the safe integer range of an f64), otherwise as a decimal text literal.
pub(crate) fn json_i64(n: i64) -> JsonValue {
    let v = n as i128;
    if (-JSON_SAFE_INT_MAX..=JSON_SAFE_INT_MAX).contains(&v) {
        JsonValue::Number(Number::from(n))
    } else {
        JsonValue::String(n.to_string())
    }
}

/// Unsigned counterpart of [`json_i64`].
pub(crate) fn json_u64(n: u64) -> JsonValue {
    if n as u128 <= JSON_SAFE_INT_MAX as u128 {
        JsonValue::Number(Number::from(n))
    } else {
        JsonValue::String(n.to_string())
    }
}

/// u128 counterpart for the 16-byte `vocab<16>` id (still a number wrapper).
pub(crate) fn json_u128(n: u128) -> JsonValue {
    if n <= JSON_SAFE_INT_MAX as u128 {
        JsonValue::Number(Number::from(n as u64))
    } else {
        JsonValue::String(n.to_string())
    }
}

/// Parse a JSON number or a decimal text literal into a signed integer.
pub(crate) fn parse_json_i64(v: &JsonValue) -> Result<i64, Error> {
    match v {
        JsonValue::Number(n) => n
            .as_i64()
            .ok_or_else(|| Error::Value(format!("expected a signed integer, got {n}"))),
        JsonValue::String(s) => s
            .parse::<i64>()
            .map_err(|_| Error::Value(format!("expected a signed integer, got {s:?}"))),
        _ => Err(Error::Value("expected a signed integer".into())),
    }
}

/// Parse a JSON number or a decimal text literal into an unsigned integer.
pub(crate) fn parse_json_u64(v: &JsonValue) -> Result<u64, Error> {
    match v {
        JsonValue::Number(n) => n
            .as_u64()
            .ok_or_else(|| Error::Value(format!("expected an unsigned integer, got {n}"))),
        JsonValue::String(s) => s
            .parse::<u64>()
            .map_err(|_| Error::Value(format!("expected an unsigned integer, got {s:?}"))),
        _ => Err(Error::Value("expected an unsigned integer".into())),
    }
}

/// Parse a JSON number or a decimal text literal into a u128 (wide vocab ids).
pub(crate) fn parse_json_u128(v: &JsonValue) -> Result<u128, Error> {
    match v {
        JsonValue::Number(n) => n
            .as_u64()
            .map(|u| u as u128)
            .ok_or_else(|| Error::Value(format!("expected an unsigned integer, got {n}"))),
        JsonValue::String(s) => s
            .parse::<u128>()
            .map_err(|_| Error::Value(format!("expected an unsigned integer, got {s:?}"))),
        _ => Err(Error::Value("expected an unsigned integer".into())),
    }
}

/// Parse a JSON number or a decimal text literal into a finite f64.
pub(crate) fn parse_json_f64(v: &JsonValue) -> Result<f64, Error> {
    let f = match v {
        JsonValue::Number(n) => n
            .as_f64()
            .ok_or_else(|| Error::Value(format!("expected a number, got {n}")))?,
        JsonValue::String(s) => s
            .parse::<f64>()
            .map_err(|_| Error::Value(format!("expected a number, got {s:?}")))?,
        _ => return Err(Error::Value("expected a number".into())),
    };
    if !f.is_finite() {
        return Err(Error::Value("non-finite float".into()));
    }
    Ok(f)
}

pub(crate) fn json_to_variant_value(v: &JsonValue) -> Result<Value, Error> {
    Ok(match v {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                Value::Uint(u)
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(Error::Value("variant: non-finite float".into()));
                }
                Value::Float(f)
            } else {
                return Err(Error::Value(format!("unrepresentable number {n}")));
            }
        }
        JsonValue::String(s) => {
            if let Some(encoded) = s.strip_prefix("acc:") {
                let encoded = encoded.strip_prefix("bytes:").unwrap_or(encoded);
                match base64_decode(encoded) {
                    Ok(bytes) => Value::Bytes(bytes),
                    Err(_) if s.starts_with("acc:bytes:") => {
                        return Err(Error::Value("acc: invalid base64 bytes payload".into()));
                    }
                    Err(_) => Value::Str(s.clone()),
                }
            } else if s.len() >= 16
                && let Some(number) = parse_large_int_text(s)
            {
                number
            } else {
                Value::Str(s.clone())
            }
        }
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(json_to_variant_value(item)?);
            }
            Value::List(out)
        }
        JsonValue::Object(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (k, val) in map {
                pairs.push((k.clone(), json_to_variant_value(val)?));
            }
            Value::Map(pairs)
        }
    })
}

pub(crate) fn variant_value_to_json(v: &Value) -> Result<JsonValue, Error> {
    Ok(match v {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Int(i) => json_i64(*i),
        Value::Uint(u) => json_u64(*u),
        Value::Float(f) => Number::from_f64(*f)
            .map(JsonValue::Number)
            .ok_or_else(|| Error::Value("variant: non-finite float".into()))?,
        Value::Str(s) => JsonValue::String(s.clone()),
        Value::Bytes(bytes) => JsonValue::String(format!("acc:{}", base64_encode(bytes))),
        Value::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(variant_value_to_json(item)?);
            }
            JsonValue::Array(out)
        }
        Value::Map(pairs) => {
            let mut map = Map::new();
            let mut seen = std::collections::BTreeSet::new();
            for (k, val) in pairs {
                if !seen.insert(k.as_str()) {
                    return Err(Error::Value(format!("variant: duplicate map key {k:?}")));
                }
                map.insert(k.clone(), variant_value_to_json(val)?);
            }
            JsonValue::Object(map)
        }
    })
}

/// A variant JSON string holding a decimal integer outside JSON's safe range is the text-literal
/// form of a large acc integer; small all-digit strings stay ordinary strings.
fn parse_large_int_text(s: &str) -> Option<Value> {
    if s.is_empty() {
        return None;
    }
    let (negative, digits) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else {
        (false, s)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if negative {
        let i = s.parse::<i64>().ok()?;
        ((i as i128).unsigned_abs() > JSON_SAFE_INT_MAX as u128).then_some(Value::Int(i))
    } else {
        let u = s.parse::<u64>().ok()?;
        (u as u128 > JSON_SAFE_INT_MAX as u128).then_some(Value::Uint(u))
    }
}

enum JsonNum {
    Int(i64),
    Uint(u64),
    Float(f64),
}

fn json_num_parts(n: &Number) -> Result<JsonNum, Error> {
    if let Some(i) = n.as_i64() {
        Ok(JsonNum::Int(i))
    } else if let Some(u) = n.as_u64() {
        Ok(JsonNum::Uint(u))
    } else if let Some(f) = n.as_f64() {
        if !f.is_finite() {
            return Err(Error::Value("variant: non-finite float".into()));
        }
        Ok(JsonNum::Float(f))
    } else {
        Err(Error::Value(format!("unrepresentable number {n}")))
    }
}

fn json_string_variant_len(s: &str) -> Result<usize, Error> {
    if let Some(encoded) = s.strip_prefix("acc:") {
        let payload = encoded.strip_prefix("bytes:").unwrap_or(encoded);
        return match base64_decode(payload) {
            Ok(bytes) => Ok(bytes.len()),
            Err(_) if s.starts_with("acc:bytes:") => {
                Err(Error::Value("acc: invalid base64 bytes payload".into()))
            }
            Err(_) => Ok(s.len()),
        };
    }
    if s.len() >= 16
        && let Some(num) = parse_large_int_text(s)
    {
        return Ok(match num {
            Value::Int(i) => varint_len(zigzag(i)),
            Value::Uint(u) => varint_len(u),
            _ => s.len(),
        });
    }
    Ok(s.len())
}

fn variant_json_payload_len(
    v: &JsonValue,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    Ok(match v {
        JsonValue::Null => 0,
        JsonValue::Bool(_) => 1,
        JsonValue::Number(n) => match json_num_parts(n)? {
            JsonNum::Int(i) => varint_len(zigzag(i)),
            JsonNum::Uint(u) => varint_len(u),
            JsonNum::Float(_) => 8,
        },
        JsonValue::String(s) => json_string_variant_len(s)?,
        JsonValue::Array(items) => {
            let mut len = 0usize;
            for item in items {
                len += variant_json_total_len(item, depth + 1, vocab)?;
            }
            len
        }
        JsonValue::Object(map) => {
            let mut len = 0usize;
            for (k, val) in map {
                len += map_key_len(k, vocab);
                len += variant_json_total_len(val, depth + 1, vocab)?;
            }
            len
        }
    })
}

pub(crate) fn variant_json_total_len(
    v: &JsonValue,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<usize, Error> {
    let payload = variant_json_payload_len(v, depth, vocab)?;
    Ok(variant_head_len(payload) + payload)
}

pub(crate) fn encode_variant_json(
    v: &JsonValue,
    w: &mut Writer,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    match v {
        JsonValue::Null => {
            w.put_variant_head(V_NULL, 0);
            Ok(())
        }
        JsonValue::Bool(b) => {
            w.put_variant_head(V_BOOL, 1);
            w.put_u8(u8::from(*b));
            Ok(())
        }
        JsonValue::Number(n) => match json_num_parts(n)? {
            JsonNum::Int(i) => {
                let z = zigzag(i);
                w.put_variant_head(V_INT, varint_len(z));
                w.put_varint(z);
                Ok(())
            }
            JsonNum::Uint(u) => {
                w.put_variant_head(V_UINT, varint_len(u));
                w.put_varint(u);
                Ok(())
            }
            JsonNum::Float(f) => {
                w.put_variant_head(V_F64, 8);
                w.put_f64_be(f);
                Ok(())
            }
        },
        JsonValue::String(s) => {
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
                return match num {
                    Value::Int(i) => {
                        let z = zigzag(i);
                        w.put_variant_head(V_INT, varint_len(z));
                        w.put_varint(z);
                        Ok(())
                    }
                    Value::Uint(u) => {
                        w.put_variant_head(V_UINT, varint_len(u));
                        w.put_varint(u);
                        Ok(())
                    }
                    _ => {
                        w.put_variant_head(V_STR, s.len());
                        w.put_raw(s.as_bytes());
                        Ok(())
                    }
                };
            }
            w.put_variant_head(V_STR, s.len());
            w.put_raw(s.as_bytes());
            Ok(())
        }
        JsonValue::Array(items) => {
            let mut len = 0usize;
            for item in items {
                len += variant_json_total_len(item, depth + 1, vocab)?;
            }
            w.put_variant_head(V_ARRAY, len);
            for item in items {
                encode_variant_json(item, w, depth + 1, vocab)?;
            }
            Ok(())
        }
        JsonValue::Object(map) => {
            let mut len = 0usize;
            for (k, val) in map {
                len += map_key_len(k, vocab);
                len += variant_json_total_len(val, depth + 1, vocab)?;
            }
            w.put_variant_head(V_MAP, len);
            for (k, val) in map {
                encode_map_key(k, w, vocab);
                encode_variant_json(val, w, depth + 1, vocab)?;
            }
            Ok(())
        }
    }
}

pub(crate) fn decode_variant_json(
    r: &mut Reader<'_>,
    depth: usize,
    vocab: Option<&Vocab>,
) -> Result<JsonValue, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Value(format!(
            "variant: nesting exceeds {MAX_DEPTH}"
        )));
    }
    let head = r.get_u8()?;
    let ty = head & 0x0f;
    let hi = head >> 4;
    let len = if hi == 15 {
        r.get_usize()?
    } else {
        hi as usize
    };
    let payload = r.get_slice(len)?;
    let value = match ty {
        V_UINT => {
            let mut pr = Reader::new(payload);
            let v = pr.get_varint()?;
            pr.finish()?;
            json_u64(v)
        }
        V_INT => {
            let mut pr = Reader::new(payload);
            let v = pr.get_zigzag()?;
            pr.finish()?;
            json_i64(v)
        }
        V_F64 => {
            if len != 8 {
                return Err(Error::Value(format!(
                    "variant: F64 payload length must be 8, got {len}"
                )));
            }
            let mut pr = Reader::new(payload);
            let f = pr.get_f64_be()?;
            pr.finish()?;
            if !f.is_finite() {
                return Err(Error::Value("variant: non-finite float".into()));
            }
            Number::from_f64(f)
                .map(JsonValue::Number)
                .ok_or_else(|| Error::Value("variant: non-finite float".into()))?
        }
        V_BOOL => {
            if len != 1 {
                return Err(Error::Value(format!(
                    "variant: Bool payload length must be 1, got {len}"
                )));
            }
            match payload[0] {
                0 => JsonValue::Bool(false),
                1 => JsonValue::Bool(true),
                b => return Err(Error::Value(format!("variant: invalid bool byte {b:#04x}"))),
            }
        }
        V_NULL => {
            if len != 0 {
                return Err(Error::Value(format!(
                    "variant: Null payload length must be 0, got {len}"
                )));
            }
            JsonValue::Null
        }
        V_STR => {
            let s = std::str::from_utf8(payload)
                .map_err(|e| Error::Utf8(e.to_string()))?
                .to_owned();
            JsonValue::String(s)
        }
        V_BYTES => JsonValue::String(format!("acc:{}", base64_encode(payload))),
        V_ARRAY => {
            let mut pr = Reader::new(payload);
            let mut items = Vec::new();
            while pr.remaining() > 0 {
                items.push(decode_variant_json(&mut pr, depth + 1, vocab)?);
            }
            pr.finish()?;
            JsonValue::Array(items)
        }
        V_MAP => {
            let mut pr = Reader::new(payload);
            let mut map = Map::new();
            while pr.remaining() > 0 {
                let key = decode_map_key(&mut pr, vocab)?;
                if map.contains_key(&key) {
                    return Err(Error::Value(format!("variant: duplicate map key {key:?}")));
                }
                let val = decode_variant_json(&mut pr, depth + 1, vocab)?;
                map.insert(key, val);
            }
            pr.finish()?;
            JsonValue::Object(map)
        }
        0 => {
            return Err(Error::Value(
                "schema is a first-class acc value; decode it with Spec".into(),
            ));
        }
        _other => return Err(Error::Tag(head, "variant")),
    };
    Ok(value)
}

fn encode_value(v: &JsonValue, w: &mut Writer) -> Result<(), Error> {
    encode_variant_json(v, w, 1, None)
}

fn decode_value(r: &mut Reader<'_>) -> Result<JsonValue, Error> {
    decode_variant_json(r, 1, None)
}

/// Encode a generic value with map keys resolved read-only against `vocab`: names with an id
/// write that id, everything else writes the inline-string key form. The codec never interns.
fn encode_value_vocab(value: &JsonValue, vocab: &Vocab, w: &mut Writer) -> Result<(), Error> {
    encode_variant_json(value, w, 1, Some(vocab))
}

/// Decode a generic value under one vocabulary scope. Inline-string keys stay legal inside the
/// same map; id keys unknown to the scope are errors.
fn decode_value_vocab(r: &mut Reader<'_>, vocab: &Vocab) -> Result<JsonValue, Error> {
    decode_variant_json(r, 1, Some(vocab))
}

impl Encode for JsonValue {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        encode_value(self, w)
    }
}

impl Decode for JsonValue {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        decode_value(r)
    }
}

impl Encode for Map<String, JsonValue> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        w.put_usize(self.len());
        for (k, v) in self {
            w.put_str(k);
            encode_value(v, w)?;
        }
        Ok(())
    }
}

impl Decode for Map<String, JsonValue> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let len = r.get_usize()?;
        let mut map = Map::new();
        for _ in 0..len {
            let k = r.get_str()?;
            let v = decode_value(r)?;
            map.insert(k, v);
        }
        Ok(map)
    }
}

/// A list of same-shaped records (a struct array): the field names are written once, then one
/// value list per row in that field order. A row writes neither names nor its own width — the
/// header's `keys` give it, and its values stay generic values (each with its own tag).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Records {
    pub keys: Vec<String>,
    pub rows: Vec<Vec<JsonValue>>,
}

impl Encode for Records {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        self.keys.encode(w)?;
        w.put_usize(self.rows.len());
        for row in &self.rows {
            if row.len() != self.keys.len() {
                return Err(Error::Value(format!(
                    "records: a row has {} cells, the header names {} fields",
                    row.len(),
                    self.keys.len()
                )));
            }
            for cell in row {
                encode_value(cell, w)?;
            }
        }
        Ok(())
    }
}

impl Decode for Records {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let keys = Vec::<String>::decode(r)?;
        let rows = r.get_usize()?;
        // Bound the pre-allocation by the remaining bytes: each cell takes at least one byte.
        let cap = rows.min(r.remaining());
        let mut out = Vec::with_capacity(cap);
        for _ in 0..rows {
            let mut row = Vec::with_capacity(keys.len());
            for _ in 0..keys.len() {
                row.push(decode_value(r)?);
            }
            out.push(row);
        }
        Ok(Records { keys, rows: out })
    }
}

impl Encode for HashMap<String, String> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        // Sorted by key: the same map always writes the same bytes.
        let mut keys: Vec<&String> = self.keys().collect();
        keys.sort();
        w.put_usize(keys.len());
        for k in keys {
            w.put_str(k);
            if let Some(v) = self.get(k) {
                w.put_str(v);
            }
        }
        Ok(())
    }
}

impl Decode for HashMap<String, String> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        let len = r.get_usize()?;
        let mut map = HashMap::with_capacity(len.min(r.remaining()));
        for _ in 0..len {
            let k = r.get_str()?;
            let v = r.get_str()?;
            map.insert(k, v);
        }
        Ok(map)
    }
}

// ---------------------------------------------------------------------------------------------
// Framing helpers
// ---------------------------------------------------------------------------------------------

/// Encode a framed message: the version byte, then the value.
pub fn encode_frame<T: Encode>(value: &T) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    w.put_u8(VERSION);
    value.encode(&mut w)?;
    Ok(w.into_vec())
}

/// Decode a framed message: check the version byte, decode the value, refuse trailing bytes.
pub fn decode_frame<T: Decode>(bytes: &[u8]) -> Result<T, Error> {
    let Some((&first, rest)) = bytes.split_first() else {
        return Err(Error::Eof);
    };
    if first != VERSION {
        return Err(Error::Version(first));
    }
    let mut r = Reader::new(rest);
    let value = T::decode(&mut r)?;
    r.finish()?;
    Ok(value)
}

/// The generic value layer, unframed: what an addon module receives (data / deltas) and sends back.
pub fn encode_value_bytes(value: &JsonValue) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new();
    encode_value(value, &mut w)?;
    Ok(w.into_vec())
}

/// Decode an unframed generic value (a module payload / delta).
pub fn decode_value_bytes(bytes: &[u8]) -> Result<JsonValue, Error> {
    let mut r = Reader::new(bytes);
    let v = decode_value(&mut r)?;
    r.finish()?;
    Ok(v)
}

/// Encode an unframed generic value under a vocabulary scope: map keys that have an id in the
/// scope's table write that id, every other key writes the inline-string form. The codec is a
/// read-only resolver (`Vocabs` holds the tables out of band); allocation is the caller's.
pub fn encode_value_bytes_with_vocab(
    value: &JsonValue,
    vocabs: &Vocabs,
    id: VocabId,
) -> Result<Vec<u8>, Error> {
    let vocab = vocabs.get(id).ok_or_else(|| vocab::scope_error(id))?;
    let mut w = Writer::new();
    encode_value_vocab(value, vocab, &mut w)?;
    Ok(w.into_vec())
}

/// Decode an unframed generic value under the vocabulary scope `id`; unresolved key ids and an
/// unknown scope id are errors.
pub fn decode_value_bytes_with_vocab(
    bytes: &[u8],
    vocabs: &Vocabs,
    id: VocabId,
) -> Result<JsonValue, Error> {
    let vocab = vocabs.get(id).ok_or_else(|| vocab::scope_error(id))?;
    let mut r = Reader::new(bytes);
    let v = decode_value_vocab(&mut r, vocab)?;
    r.finish()?;
    Ok(v)
}

// ---------------------------------------------------------------------------------------------
// Schema descriptors (the dumpable vocabulary table)
// ---------------------------------------------------------------------------------------------

/// One field in the declaration order that the binary layout uses.
///
/// `child` points at the nested type's descriptor when the field names one of our own schema
/// types. That link is what makes the vocabulary dump a reachability walk from the root types
/// rather than a hand-kept list of type names: a new node kind or a new nested struct arrives
/// in the dump when the derive emits it, with no second place to update.
#[derive(Debug)]
pub struct FieldDesc {
    pub name: &'static str,
    pub ty: &'static str,
    pub optional: bool,
    pub child: Option<fn() -> &'static TypeDesc>,
}

#[derive(Debug)]
pub struct VariantDesc {
    pub name: &'static str,
    pub fields: &'static [FieldDesc],
    /// Nested type descriptors carried by an unnamed (newtype/tuple) variant's fields.
    pub payloads: &'static [fn() -> &'static TypeDesc],
}

/// A type's wire layout: ids are declaration indices (enum variant ids, optional-field bit
/// positions). Emitted by `accrete_macro` beside the codec impls.
#[derive(Debug)]
pub struct TypeDesc {
    pub name: &'static str,
    pub is_enum: bool,
    pub fields: &'static [FieldDesc],
    pub variants: &'static [VariantDesc],
}

/// A type with a wire descriptor. A function rather than an associated const: nested
/// descriptors ride as function pointers, so a cycle through `Accrete`'s children is an address
/// in a `static`, never a recursive constant evaluation.
pub trait Schema {
    fn desc() -> &'static TypeDesc;
}

/// Walk the type graph from `roots` and dump every reachable type's wire layout. Deduplicated
/// by type name and sorted, so the output is stable and extending the schema needs no list edit.
pub fn vocab_json(roots: &[fn() -> &'static TypeDesc]) -> JsonValue {
    fn walk(
        d: &'static TypeDesc,
        out: &mut std::collections::BTreeMap<&'static str, &'static TypeDesc>,
    ) {
        if out.contains_key(d.name) {
            return;
        }
        out.insert(d.name, d);
        for f in d.fields {
            if let Some(child) = f.child {
                walk(child(), out);
            }
        }
        for v in d.variants {
            for f in v.fields {
                if let Some(child) = f.child {
                    walk(child(), out);
                }
            }
            for p in v.payloads {
                walk(p(), out);
            }
        }
    }
    let mut map = std::collections::BTreeMap::new();
    for root in roots {
        walk(root(), &mut map);
    }
    JsonValue::Array(map.values().map(|d| desc_to_json(d)).collect())
}

impl fmt::Display for FieldDesc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.optional {
            write!(f, "{}?: {}", self.name, self.ty)
        } else {
            write!(f, "{}: {}", self.name, self.ty)
        }
    }
}

/// The dumpable form of one type descriptor: names, ids (declaration indices) and field order.
pub fn desc_to_json(d: &TypeDesc) -> JsonValue {
    let fields = |fds: &'static [FieldDesc]| -> Vec<JsonValue> {
        fds.iter()
            .enumerate()
            .map(|(i, fd)| {
                let mut m = Map::new();
                m.insert("name".into(), JsonValue::String(fd.name.into()));
                m.insert("type".into(), JsonValue::String(fd.ty.into()));
                m.insert("optional".into(), JsonValue::Bool(fd.optional));
                if fd.optional {
                    let bit = fds[..i].iter().filter(|f| f.optional).count();
                    m.insert("bit".into(), JsonValue::Number(Number::from(bit)));
                } else {
                    m.insert(
                        "slot".into(),
                        JsonValue::Number(Number::from(
                            fds[..i].iter().filter(|f| !f.optional).count(),
                        )),
                    );
                }
                JsonValue::Object(m)
            })
            .collect()
    };
    let mut m = Map::new();
    m.insert("name".into(), JsonValue::String(d.name.into()));
    m.insert(
        "kind".into(),
        JsonValue::String(if d.is_enum { "enum" } else { "struct" }.into()),
    );
    if d.is_enum {
        let vs: Vec<JsonValue> = d
            .variants
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut vm = Map::new();
                vm.insert("id".into(), JsonValue::Number(Number::from(i)));
                vm.insert("name".into(), JsonValue::String(v.name.into()));
                vm.insert("fields".into(), JsonValue::Array(fields(v.fields)));
                JsonValue::Object(vm)
            })
            .collect();
        m.insert("variants".into(), JsonValue::Array(vs));
    } else {
        m.insert("fields".into(), JsonValue::Array(fields(d.fields)));
    }
    JsonValue::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip_and_width_boundaries() {
        for v in [
            0u64,
            1,
            127,
            128,
            255,
            256,
            16_383,
            16_384,
            2_097_151,
            2_097_152,
            u32::MAX as u64,
            u32::MAX as u64 + 1,
            u64::MAX - 1,
            u64::MAX,
        ] {
            let mut w = Writer::new();
            w.put_varint(v);
            let bytes = w.into_vec();
            let mut r = Reader::new(&bytes);
            assert_eq!(r.get_varint().unwrap(), v, "value {v}");
            r.finish().unwrap();
        }
        // Width boundaries: 127/128 (w1/w2), 16383/16384 (w2/w3), u64::MAX (w9).
        for (v, width) in [
            (0u64, 1usize),
            (127, 1),
            (128, 2),
            (16_383, 2),
            (16_384, 3),
            (1u64 << 56, 9),
            (u64::MAX, 9),
        ] {
            let mut w = Writer::new();
            w.put_varint(v);
            assert_eq!(w.into_vec().len(), width, "value {v}");
        }
    }

    #[test]
    fn varint_golden_prefix_layout() {
        for (v, expected) in [
            (0u64, vec![0x00]),
            (127, vec![0x7f]),
            (128, vec![0x80, 0x80]),
            (1000, vec![0x83, 0xe8]),
            (16_383, vec![0xbf, 0xff]),
            (16_384, vec![0xc0, 0x40, 0x00]),
            (
                u64::MAX,
                vec![0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            ),
        ] {
            let mut w = Writer::new();
            w.put_varint(v);
            let bytes = w.into_vec();
            assert_eq!(bytes, expected, "encoding {v}");
            let mut r = Reader::new(&bytes);
            assert_eq!(r.get_varint().unwrap(), v);
            r.finish().unwrap();
        }
        // Prefix bytes increase with width, so byte order equals value order.
        let values = [0u64, 1, 127, 128, 1000, 16_383, 16_384, u64::MAX];
        let mut encodings: Vec<(u64, Vec<u8>)> = values
            .iter()
            .map(|&v| {
                let mut w = Writer::new();
                w.put_varint(v);
                (v, w.into_vec())
            })
            .collect();
        encodings.sort_by(|a, b| a.1.cmp(&b.1));
        let sorted: Vec<u64> = encodings.into_iter().map(|(v, _)| v).collect();
        assert_eq!(sorted, values);
    }

    #[test]
    fn overlong_varint_is_refused() {
        // 0x80 0x00 = width 2 encoding 0 (below the width's lower bound 128).
        let mut r = Reader::new(&[0x80, 0x00]);
        assert_eq!(r.get_varint(), Err(Error::OverlongVarint));
        // Width 9 prefix carrying a value below 2^56.
        let mut r = Reader::new(&[0xff, 0, 0, 0, 0, 0, 0, 0, 0x7f]);
        assert_eq!(r.get_varint(), Err(Error::OverlongVarint));
        // Truncated payloads are rejected.
        let mut r = Reader::new(&[0x80]);
        assert_eq!(r.get_varint(), Err(Error::Eof));
        let mut r = Reader::new(&[0xff, 0]);
        assert_eq!(r.get_varint(), Err(Error::Eof));
    }

    #[test]
    fn zigzag_small_magnitudes_one_byte() {
        for v in [-64i64, -1, 0, 1, 63] {
            let mut w = Writer::new();
            w.put_zigzag(v);
            assert_eq!(w.into_vec().len(), 1, "zigzag {v}");
        }
        let mut w = Writer::new();
        w.put_zigzag(-1);
        assert_eq!(w.into_vec(), vec![1]);
        let mut w = Writer::new();
        w.put_zigzag(1);
        assert_eq!(w.into_vec(), vec![2]);
        for v in [i64::MIN, -65, 64, i64::MAX] {
            let mut w = Writer::new();
            w.put_zigzag(v);
            let bytes = w.into_vec();
            let mut r = Reader::new(&bytes);
            assert_eq!(r.get_zigzag().unwrap(), v);
            r.finish().unwrap();
        }
    }

    #[test]
    fn records_write_the_field_names_once_and_rows_as_value_lists() {
        let rec = Records {
            keys: vec!["slot".into(), "price".into()],
            rows: vec![
                vec![JsonValue::from("a"), JsonValue::from("1")],
                vec![JsonValue::from("b"), JsonValue::from("2")],
            ],
        };
        let mut w = Writer::new();
        rec.encode(&mut w).unwrap();
        let bytes = w.into_vec();
        assert_eq!(
            bytes.windows(4).filter(|x| *x == b"slot").count(),
            1,
            "the field name appears once in the header, not per row"
        );
        let mut r = Reader::new(&bytes);
        assert_eq!(Records::decode(&mut r).unwrap(), rec);
        r.finish().unwrap();
        // A row whose width disagrees with the header is refused on encode.
        let bad = Records {
            keys: vec!["a".into(), "b".into()],
            rows: vec![vec![JsonValue::from(1)]],
        };
        let mut w = Writer::new();
        assert!(bad.encode(&mut w).is_err());
        // Empty records: no keys, no rows.
        let mut w = Writer::new();
        Records::default().encode(&mut w).unwrap();
        let bytes = w.into_vec();
        let mut r = Reader::new(&bytes);
        assert_eq!(Records::decode(&mut r).unwrap(), Records::default());
        r.finish().unwrap();
    }

    #[test]
    fn value_layer_roundtrip() {
        let v = serde_json::json!({
            "a": 1, "neg": -2, "f": 1.5, "s": "hé", "t": true,
            "arr": [null, false, [1, 2]], "big": "18446744073709551615",
        });
        let bytes = encode_value_bytes(&v).unwrap();
        assert_eq!(decode_value_bytes(&bytes).unwrap(), v);
    }

    #[test]
    fn value_layer_is_small_for_small_numbers() {
        // {"x":1}: map head (len 5, Map) + inline key "x" (0, len 1, 'x') + Int 1 (head, vint).
        let bytes = encode_value_bytes(&serde_json::json!({"x": 1})).unwrap();
        assert_eq!(bytes.len(), 6);
    }

    #[test]
    fn frame_version_is_checked() {
        let bad = VERSION.wrapping_add(1);
        let mut w = Writer::new();
        w.put_u8(bad);
        let bytes = w.into_vec();
        assert!(matches!(
            decode_frame::<JsonValue>(&bytes),
            Err(Error::Version(v)) if v == bad
        ));
    }
}
