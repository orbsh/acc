# 0006 — The schema is a first-class tagged value with its own encoding

> **Languages:** English (primary) · [中文](0006-schema-is-a-tagged-compact-value.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/lib.rs` (`TAG_SCHEMA = 0`, shifted generic tags, `VERSION = 6`), `crates/acc/src/typed.rs` (compact schema grammar), `crates/acc-wasm` rebuilt.

## Context

ADR-0002 made the schema an acc value by encoding `Spec` through the generic value layer: a map
`{"struct":[{"name":…,"type":"str"}…]}` with generic tags and field-name strings such as
`name`/`type`. That proved self-description, but it reuses a JSON-shaped layer for a closed
ten-kind grammar and pays for it: the two-column schema `{slot: str, price: uint}` is 58 bytes
(generic map tags, key strings, arrays, field maps); decoding allocates a `serde_json::Value` tree
first, then validates and converts it to `Spec`. The generic layer also has no way to say "this is
a schema": a schema value looks like any map.

## Decision

1. **Tag 0 is the schema.** The value tag space starts with `TAG_SCHEMA = 0`; the generic
   JSON-shaped value tags shift by one (`TAG_NULL = 1` … `TAG_MAP_VOCAB = 11`). `VERSION` 5 → 6.
2. **Compact schema grammar after the tag.** One byte kind id per node: `null 0`, `bool 1`,
   `int 2`, `uint 3`, `float 4`, `str 5`, `dyn 6`, `list 7`, `map 8`, `struct 9`, `ref 10`
   (ADR-0007). `list`/`map` are
   followed by one nested schema; `struct` is a field count varint, then per field the name
   (length + UTF-8), a kind byte whose bit 7 is the optional flag, and the nested schema for
   compound kinds. Depth cap 64, duplicate field names refused, at most 64 optional fields per
   struct (the row presence bitmap is a u64).
3. **Schema is a first-class value; generic values refuse it.** The generic `decode_value` /
   `decode_value_vocab` paths return an error on tag 0 ("schema is a first-class acc value; decode
   it with Spec"). Schema-aware decoders (`Spec`, `TypedRecords`) read it directly. Encoding and
   decoding no longer build an intermediate JSON map.
4. **The JSON map stays as a conversion form.** `Spec::to_value` / `Spec::from_value` keep the
   `{"struct":[…]}` descriptor shape for display, JSON Schema interchange and tests, but it is not
   the wire form. `Spec::encode` / `Spec::decode` use the tagged compact form.
5. **The typed batch layout keeps its shape.** `[TAG_SCHEMA][schema][row count][row]*`; rows and
   their presence bitmaps are untouched.

## Alternatives considered

- **Keep the generic-map schema (ADR-0002 as written).** Works, but 58 B vs 16 B for the
  two-column schema, plus a generic Value allocation/validation pass before every batch decode;
  rejected.
- **Allocate the schema tag at the end (11).** Rejected: the schema is the format's
  self-description, so it owns the first tag and generic values follow.
- **No tag, compact grammar only in the TypedRecords header.** Shorter by one byte, but the schema
  would not be a first-class value and a generic decoder could not recognize or refuse it;
  rejected.
- **Let the generic JSON value decoder accept tag 0 and lower it to a map.** Would lose the tag on
  re-encode and make a schema look like a generic value; rejected.

## Consequences

- Schema wire: the two-column `{slot: str, price: uint}` header shrinks from 58 B to 16 B; the
  87-row `TypedRecords` batch shrinks from 2 388 B to 2 346 B (vs `Records` 2 516 B). Fixed
  overhead against `Records` drops from 46 B to 4 B, so typed batches win much earlier.
- Every generic value byte changes its tag byte (all generic tags shifted by one); v5 frames are
  refused by v6 decoders. Consumers rebuild and re-golden with the v6 version byte.
- A schema is a proper type: `TAG_SCHEMA` can be recognized wherever a schema value appears, and
  generic JSON value APIs reject it explicitly.
