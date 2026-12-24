# 0017 — Direct JSON text ↔ acc bytes

> **Languages:** English (primary) · [中文](0017-direct-json-text.zh-CN.md)

**Status:** Accepted (2026-12-23) — landed in `crates/acc/src/json_text.rs` (`encode_value_json` / `decode_value_json` with vocab variants for the schema-less variant layer, `encode_json_with_spec` / `decode_json_with_spec` for every `Spec` shape) and `Writer::reserve_variant_head` / `finish_variant_head`; tests in the module (`schema_text_tests` for schema parity). No wire change; `VERSION` stays 10.

## Context

JSON text is the cross-language boundary for embedded runtimes: aura's steel and lua carriers, and other languages without an acc SDK, keep a JSON-shaped value model so the embedded language stays simple. That boundary deserves a direct conversion, not a detour through two value trees. The tree-based JSON boundary (`encode_value_bytes` / `decode_value_bytes`, `encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`) takes a `serde_json::Value`: JSON text is parsed into a serde tree first, then the variant encoder runs a sizing pass over that tree because serde nodes carry no encoded length. For an edge that holds JSON text on one side and acc variant bytes on the other (a script's frame payload, an addon delta), those two intermediate trees are pure tax: text → serde tree → sizing scan → bytes, and bytes → tree → text on the way back.

## Decision

Add direct text ↔ acc-byte entry points at both the schema-less variant layer and every `Spec` shape:

- `encode_value_json(text: impl Into<Cow<'_, str>>) -> Result<Vec<u8>, Error>` and `encode_value_json_with_vocab(text, &Vocabs, VocabId)` parse the JSON text in one recursive pass and write variant bytes straight into the `Writer`; `&str`, `String` and `Cow` are accepted without forcing a copy for borrowed text. Every container reserves one byte for its variant head, children write behind it, and `finish_variant_head` fills the payload length when the container closes — shifting the payload once to insert the escape vint when the payload is 15 bytes or longer (the same one-byte optimistic backfill as ADR-0015). No `serde_json::Value` tree, no `acc::Value` tree, no second sizing pass.
- `decode_value_json(bytes: &[u8]) -> Result<String, Error>` and `decode_value_json_with_vocab(bytes, &Vocabs, VocabId)` walk the variant bytes and write JSON text directly: the same boundary rules as the tree path (integers outside JSON's safe range as decimal strings, non-finite floats refused, variant bytes as `acc:<base64>` strings, legacy `acc:` and ≥16-char decimal-int string handling, vocabulary key ids), no intermediate value tree.
- Duplicate object keys in JSON text are refused by the direct encoder (the binary decoder and acc::Value encoder already refuse them); the serde tree path's last-wins behaviour is not reproduced.
- Schema-guided entry points `encode_json_with_spec(spec, text: impl Into<Cow<'_, str>>, vocab) -> Result<Vec<u8>, Error>` and `decode_json_with_spec(spec, bytes, vocab) -> Result<String, Error>` cover every `Spec` shape — static and optional fields, a declared `variant` field, a root `variant`, and a `Struct { open: true }` document with its root variant segment; the schema-less variant layer is only the `Spec::Variant` subset. The native typed API (`encode_value_with_spec` / `decode_value_with_spec`, ADR-0018) defines the typed boundary conventions; the direct path matches its bytes and JSON text. The encoder parses each struct object into per-field encoded buffers (or open-variant values) and assembles the document in its wire layout (fixed, flags/bitmap, optional fixed, open root variant segment, variable cells); list/map/struct payload lengths backfill at container close, with no value tree and no sizing traversal.

## Consequences

- The module tests pin the canonical JSON text and the byte round trip for every boundary rule (integers, decimal literals, both bytes spellings, vocabulary keys in `json_text::tests`; static/optional/variant fields, root variants, open documents and nested struct cells in `schema_text_tests`); duplicate-key JSON is refused.
- Callers that already hold JSON text skip both intermediate trees and the sizing traversal; a payload's per-container length is known when the container closes rather than recomputed by its ancestors.
- Float text uses `ryu` shortest round-trip spelling on the decode side and std `str::parse::<f64>` on the encode side; there is no serde tree and no serde impl call.
