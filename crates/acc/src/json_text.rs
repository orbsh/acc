//! Direct JSON text ↔ acc variant bytes (ADR-0017).
//!
//! The long-standing JSON boundary (`encode_value_bytes` / `decode_value_bytes`) takes and
//! returns `serde_json::Value`: JSON text is first parsed into a tree and the tree's lengths are
//! then recomputed by a sizing pass. This module walks the text and the acc bytes directly in
//! one pass each — every container reserves a one-byte variant head, its children write straight
//! behind it, and the head is filled with the payload length when the container closes
//! (backfilling the escape vint only when the payload is 15 bytes or longer). No `serde_json`
//! tree, no `acc::Value` tree, no second sizing traversal, no `serde` impls.

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::{
    Error, MAX_DEPTH, Reader, Vocabs, VocabId, V_ARRAY, V_BOOL, V_BYTES, V_F64, V_INT, V_MAP,
    V_NULL, V_STR, V_UINT, Writer, base64_decode, base64_encode, decode_map_key, encode_map_key,
    parse_large_int_text, varint_len, vocab::scope_error, zigzag,
};

/// Parse JSON text straight into unframed acc variant bytes (no schema, no vocabulary).
pub fn encode_value_json(text: &str) -> Result<Vec<u8>, Error> {
    encode_text(text, None)
}

/// [`encode_value_json`] under a vocabulary scope for map keys (the same key grammar as
/// [`crate::encode_value_bytes_with_vocab`]).
pub fn encode_value_json_with_vocab(
    text: &str,
    vocabs: &Vocabs,
    id: VocabId,
) -> Result<Vec<u8>, Error> {
    let vocab = vocabs.get(id).ok_or_else(|| scope_error(id))?;
    encode_text(text, Some(vocab))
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
                                    + (((first as u32 - 0xD800) << 10)
                                        | (second as u32 - 0xDC00))
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(Error::Value(
                                    "json text: lone low surrogate".into(),
                                ));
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
                        return Err(Error::Value(format!(
                            "variant: duplicate map key {key:?}"
                        )));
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
                let f = token.parse::<f64>().map_err(|_| {
                    Error::Value(format!("json text: invalid float {token:?}"))
                })?;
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
            let number = serde_json::Number::from_f64(f)
                .ok_or_else(|| Error::Value("variant: non-finite float".into()))?;
            out.push_str(&number.to_string());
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
                    return Err(Error::Value(format!(
                        "variant: invalid bool byte {b:#04x}"
                    )));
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
            let s = std::str::from_utf8(payload)
                .map_err(|e| Error::Utf8(e.to_string()))?;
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
                    return Err(Error::Value(format!(
                        "variant: duplicate map key {key:?}"
                    )));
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
    use serde_json::Value as JsonValue;

    fn parity(text: &str) {
        let value: JsonValue = serde_json::from_str(text).expect("json");
        let via_tree = crate::encode_value_bytes(&value).expect("encode tree");
        let direct = encode_value_json(text).expect("encode text");
        assert_eq!(direct, via_tree, "bytes for {text}");
        let back_tree = crate::decode_value_bytes(&direct).expect("decode tree");
        let expected = serde_json::to_string(&back_tree).expect("json text");
        let direct_back = decode_value_json(&direct).expect("decode text");
        assert_eq!(direct_back, expected, "text for {text}");
    }

    #[test]
    fn variant_text_round_trips_match_the_tree_path() {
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
            parity(text);
        }
    }

    #[test]
    fn bytes_and_large_int_string_rules_match_the_tree_path() {
        parity("\"acc:bytes:aGVsbG8=\"");
        parity("\"acc:inline\"");
        parity("\"12345678901234567\"");
    }

    #[test]
    fn deeply_nested_and_large_values_backfill_the_head() {
        let big = serde_json::json!({
            "text": "x".repeat(300),
            "nested": {"a": [1, 2, 3, {"b": "y".repeat(40)}]},
        });
        parity(&serde_json::to_string(&big).unwrap());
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
        let bytes = crate::encode_value_bytes(&serde_json::json!("acc:bytes:aGVsbG8=")).unwrap();
        assert_eq!(decode_value_json(&bytes).unwrap(), "\"acc:aGVsbG8=\"");
    }

    #[test]
    fn vocabulary_scope_matches_the_tree_path() {
        let vocab = crate::Vocab::from_names(VocabId(7), vec!["alpha".to_string(), "beta".to_string()])
            .expect("vocab");
        let mut vocabs = Vocabs::new();
        vocabs.insert(vocab);
        let text = "{\"alpha\":1,\"gamma\":{\"beta\":2}}";
        let value: JsonValue = serde_json::from_str(text).unwrap();
        let via_tree =
            crate::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(7)).expect("tree");
        let direct = encode_value_json_with_vocab(text, &vocabs, VocabId(7)).expect("direct");
        assert_eq!(direct, via_tree);
        assert_eq!(
            decode_value_json_with_vocab(&direct, &vocabs, VocabId(7)).expect("decode"),
            serde_json::to_string(&crate::decode_value_bytes_with_vocab(&direct, &vocabs, VocabId(7)).unwrap()).unwrap()
        );
    }
}
