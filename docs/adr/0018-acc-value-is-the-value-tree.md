# 0018 — `acc::Value` is the single value tree; `serde_json` is not a dependency

> **Languages:** English (primary) · [中文](0018-acc-value-is-the-value-tree.zh-CN.md)

**Status:** Accepted (2026-12-24) — landed: `acc::Value` carries the generic value layer, the schema descriptors, JSON Schema interchange and `TypedRecords` rows; `serde_json` is out of the dependency graph (dev-dependency only, for test fixtures); `ryu` formats floats; the optional `serde` feature implements `Serialize`/`Deserialize` for `acc::Value`; `encode_with_spec`/`decode_with_spec` and the JSON-document cell codec are removed; `value_to_json_text` is added. No wire change; `VERSION` stays 10.

## Context

`serde_json::Value` had two roles: a generic JSON tree for callers, and the tree the JSON boundary
worked on. Both roles cost more than they returned:

1. It cannot represent acc's value model: no bytes kind (bytes had to travel as base64 strings),
   no signed/unsigned distinction in numbers, and objects are unique-key maps rather than ordered
   pairs. Every boundary conversion was therefore a string convention over a lossy tree.
2. `acc::Value` already existed for the native codec path, so the crate carried two trees, two
   encoders and conversion functions between them, plus a JSON-document cell sizing pass
   (`JsonDocPlan` and friends) that only existed to write typed values from a JSON tree. The
   normal path (`encode_value_with_spec`/`decode_value_with_spec`) took `acc::Value` anyway.
3. A binary format crate should not depend on a JSON parser or a JSON tree for its core.

The direct JSON-text converters (ADR-0017) also still borrowed `serde_json` for scalar parsing and
float spelling, which kept the dependency alive even after the tree was gone.

## Decision

1. **One tree: `acc::Value`.** The generic value layer takes and returns it
   (`encode_value_bytes`/`decode_value_bytes` and their `_with_vocab` forms), and
   `impl Encode/Decode for Value` writes the native variant layer — the codec generated open
   fields use. `TypedRecords { schema, rows }` rows are `Value` maps keyed by field name, each
   row written as one length-prefixed struct cell through the native cell/document codec.
   `Spec::to_value`/`from_value`, `to_json_schema`/`from_json_schema`, `vocab_json` and
   `desc_to_json` produce and consume the same tree (a JSON-shaped `Value` tree for descriptor and
   interchange forms).
2. **JSON is a boundary.** The direct text converters stay the text path: `encode_value_json`/
   `decode_value_json` (variant layer) and `encode_json_with_spec`/`decode_json_with_spec` (every
   `Spec` shape) from ADR-0017. `value_to_json_text` renders a boundary value tree as JSON text.
   The optional `serde` feature implements `Serialize`/`Deserialize` for `acc::Value` under the
   JSON-boundary conventions: integers in JSON's exact range as numbers, wider integers as decimal
   text literals, variant bytes as `acc:<base64>` (and `acc:bytes:` on input), small non-negative
   JSON numbers read as `Int`, duplicate map keys and non-finite floats refused. A small `Uint`
   does not come back as `Uint` through JSON text, because JSON numbers do not name a signedness;
   that is the boundary's documented lossiness, not a wire property.
3. **Floats use `ryu`** for shortest round-trip formatting (the formatter serde_json itself used),
   and std `str::parse::<f64>` for parsing.
4. **Remove the JSON-tree layer.** `encode_with_spec`/`decode_with_spec`, the JSON-document cell
   codec, and the serde_json-based boundary conversion are deleted. `encode_value_with_spec`/
   `decode_value_with_spec` and the text converters cover the same inputs with one tree fewer and
   no sizing pass over a JSON tree.

## Consequences

- `acc` depends on `thiserror` and `ryu` only. `serde` (optional feature) is the only serde
  dependency; `serde_json` stays a dev-dependency for test fixtures.
- Hosts holding JSON text use the direct converters. Serde-based hosts opt into the `serde`
  feature (fluxen's frame codec does) and keep their own JSON library.
- `TypedRecords` rows change type from JSON objects to `Value` maps; the wire bytes are
  unchanged (the fixtures in `crate::acc-wasm` and the tests confirm it).
- JSON text conventions at the boundary are unchanged (ADR-0017): safe-range integers as numbers,
  wider integers as decimal text literals, typed bytes as `bytes:`/`fixed_bytes:`, variant bytes as
  `acc:`, hyphenated uuids, quant decimals.
