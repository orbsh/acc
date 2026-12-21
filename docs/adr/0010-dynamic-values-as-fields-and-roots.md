# 0010 — Dynamic values can be fields or roots

> **Languages:** English (primary) · [中文](0010-dynamic-values-as-fields-and-roots.zh-CN.md)

**Status:** Accepted (2026-12-21) — clarifies the existing `Spec::Dynamic` layer; no wire change (`VERSION` 8). Release revision `v0.6.1` carries the native value, random-access and dynamic-root clarifications.

## Context

The okm v2 document layout needs the open/dynamic part in two shapes: as one optional field beside
declared cells in a mixed table, and as the whole document for a table that declares no payload
fields. The retired okm two-slot layout stored that half in a separate block table under slot
`0x01`. acc's generic value layer already had `Spec::Dynamic`, but the construction rules were not
written down as a decision: whether `Dynamic` can be a root, whether it can be a field, how its
keys get a vocabulary, and how its values line up with okm's `Variant`.

## Decision

1. **`Spec::Dynamic` is an ordinary schema node.** It is valid as the root `Spec`, as a struct
   field (required or optional), and as the inner type of a list or map. It uses the generic value
   encoding (one type tag per value; `Bytes` raw; insertion-ordered maps; `TAG_MAP_VOCAB` for
   vocabulary-keyed maps). No new kind or frame byte is introduced.
2. **As a field.** An optional `Dynamic` field rides the struct presence bitmap: absent omits its
   bytes; present writes one dynamic value in declaration order. okm's mixed tables use the
   optional field `__okm_dynamic__`; static-only rows omit it and skip the field-name vocabulary
   on read.
3. **As a root.** A table with no declared payload fields uses `Spec::Dynamic` as its root. The
   row value is the dynamic map itself — no struct wrapper and no presence bitmap. Its first byte
   is the map tag (with a vocabulary scope, `TAG_MAP_VOCAB = 11`). okm's dynamic-only tables use
   this form with the field-name vocabulary at the root.
4. **Vocabulary scope at every dynamic map.** The caller passes a `Vocab` scope at encode/decode;
   every map inside a `Dynamic` value (root or nested, including inside lists) writes keys as
   varint ids (from 1) and resolves them through that scope. There is still no schema or key name
   table inside the value. Unknown ids and missing scopes are errors.
5. **Alignment with okm's `Variant`.** The adapter maps unsigned `Variant` values to `Value::Uint`
   and back to `Variant::U64`, signed to `Value::Int`/`Variant::I64`, `Variant::Bytes` to raw
   `Value::Bytes` (no base64), and ordered `Dict` to ordered `Value::Map`. This is the same widening
   rule as okm's old dynamic-segment reader; declared okm field types stay transparent
   `Spec::Bytes` cells with their exact widths. The okm field-name dictionary faces `0x02`/`0x03`
   are loaded in id order into the acc `Vocab` scope (acc ids start at 1; the ordered table is the
   mapping).
6. **Random-access boundary.** `access.rs` (ADR-0009) addresses top-level fields of
   `Spec::Struct`. A root `Spec::Dynamic` row is read/written through the whole-value codec;
   dynamic-map path addressing can be added to the access layer later without changing the wire.

## Consequences

Dynamic storage is one concept with two placements; the "separate slot for dynamic data" is not
part of acc and is retired in okm v2. The same vocabulary mechanism serves a dynamic field and a
dynamic root, and dynamic-only tables need no static part declared. The generic value layer's
integer widening is intentional and matches okm; callers needing a narrower dynamic width carry
it as transparent bytes interpreted by their own layer.

Tests: `crates/acc/tests/transparent_bytes.rs` (dynamic field/root map with vocabulary, ordered
maps, bytes, native int sign), `crates/acc/tests/random_access.rs` (struct-field random access);
okm v2 `dynamic_only_table_uses_root_level_field_name_vocab` covers the root form end to end.
