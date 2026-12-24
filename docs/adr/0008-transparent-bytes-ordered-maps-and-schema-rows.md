# 0008 — Transparent bytes, ordered maps, and caller-supplied schema rows

> **Languages:** English (primary) · [中文](0008-transparent-bytes-ordered-maps-and-schema-rows.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `Spec::Bytes`, ordered maps, native `Value` codec (`encode_value_with_spec`/`decode_value_with_spec`), JSON boundary (JSON text converters, ADR-0017; the `encode_with_spec`/`decode_with_spec` JSON-tree pair was removed by ADR-0018), wire `VERSION = 8`.

## Context

An external document store (okm's v2 experiment) wants to use acc for its value encoding without
growing an extension-type registry in acc. Its declared fields are a closed set of okm-specific
types (fixed-width integers, Quant/Offset wrappers, UUIDs, VarInt, Vector, Vocab ids) whose
semantics belong to okm's own schema, and its dynamic fields are an open map of runtime values
whose names live in an okm field-name dictionary. Two acc gaps blocked that:

1. acc had no binary cell type. The generic value layer reserved tag 8 for bytes but refused to
   decode it, and `Spec` could not say "these bytes are opaque, with a fixed width or a length
   prefix".
2. The value tree's map sorted keys by default. The document store's map order is insertion
   order (a documented API and wire contract), not key order.
3. Every schema-bearing acc API carried its root schema inside the batch. A per-KV-entry row
   cannot pay for a schema header per row; the schema can live in the store's metadata face,
   just like the compiled declaration path already does for fluxen.

## Decision

1. **`Spec::Bytes(Option<usize>)` is a transparent byte cell.** `None` = variable length: a
   length varint followed by the raw bytes. `Some(n)` = exactly n bytes, no prefix; the position
   is fixed by the schema and the width is checked. The schema kind is `11`, followed by a width
   code (`0` = variable, `n + 1` = fixed n). acc never interprets the content: okm maps its
   `U8`/`U16`/`U32`/`U64`/`Quant`/`Offset`/`Vocab`/`Uuid`/`FixedBytes` fields to fixed byte cells
   and `Str`/`Bytes`/`VarInt`/`Vector` to variable cells, and keeps the type semantics in
   `CollectionSchema`.
2. **JSON boundary for binary values.** Typed `Bytes` cells hold standard padded base64 strings
   in the JSON row form; the wire is raw bytes. The generic value layer's reserved tag 8 is now
   `Bytes` (length varint + raw bytes), represented in JSON as the tagged string
   `acc:bytes:<base64>`. Base64 is boundary-only — never the storage encoding. (Literal strings
   beginning `acc:bytes:` are reserved by this convention.)
3. **Maps preserve insertion order.** `acc::Value::Map` is an ordered pair list (ADR-0018), so
   encoding and decoding preserve the order the caller built or the wire carried. Map equality is
   order-sensitive; re-encoding a decoded map reproduces the bytes.
4. **A schema can be supplied out of band.** `encode_value_with_spec(spec, value, vocab)` and
   `decode_value_with_spec(spec, bytes, vocab)` encode/decode one native `acc::Value` with no
   schema bytes in the output. `Option<&mut Vocab>` / `Option<&Vocab>` is the map-key vocabulary scope for `Dynamic`
   cells; the caller declares it. The existing `TypedRecords` self-describing batch API and
   ADR-0007's root-inline rule are unchanged.
5. **No extension kind or codec registry.** Transparent bytes cover every okm-specific type
   without acc knowing it; core exchange remains self-describing, and okm-internal rows keep the
   semantic mapping in okm's metadata.

## Consequences

- `VERSION` 7 → 8; existing inline schemas are byte-identical apart from the version byte, but
  the generic value layer can now emit tag 8 and map encoding order follows insertion order.
- `Spec::Bytes` appears in JSON Schema as `{"type":"string","x-acc-kind":"bytes"}` with an
  optional `x-acc-len` for fixed width; descriptor form is `"bytes"` / `{"bytes": n}`.
- Downstream fluxen/reflux need a version-byte/golden update and a decision on ordered maps;
  acc's main line moves to v8 with this change.
- Map order becomes a caller-visible wire fact; tests lock byte equality across a decode/re-encode
  round trip.

`acc::Value` (`Null`, `Bool`, `Int`, `Uint`, `Float`, `Str`, `Bytes`, `List`, and insertion-ordered `Map` pairs) is the only value tree (ADR-0018). `encode_value_with_spec` / `decode_value_with_spec` consume and produce it directly: no JSON tree, no base64, distinct signed and unsigned integers (including zero), and raw bytes cells. JSON text (`encode_json_with_spec` / `decode_json_with_spec`) and the optional `serde` feature are the boundary; base64 (`acc:bytes:<base64>` and padded typed bytes strings) exists only there. Tests for base64 are boundary-conversion tests, not storage tests.
