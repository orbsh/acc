# 0002 — A record batch carries its schema, and the schema is acc

> **Languages:** English (primary) · [中文](0002-record-batches-carry-their-schema.zh-CN.md)

Status: **Accepted** (2026-12-21) — landed: `crates/acc/src/typed.rs` (`Spec`, `TypedRecords`), tests in `crates/acc/tests/typed_records.rs`. Point 2's schema encoding was revised by ADR-0006 (tag 0 + compact schema grammar, wire v6); the JSON map form is now only a conversion/display form.

## Context

`Records` (wire v4) already hoists the field names of a struct array out of the rows: the keys go once, then one value list per row. Each cell is still a generic value, so it carries a type tag, and the schema is nothing more than a list of names.

That is one point on a spectrum. JSON, CBOR and MessagePack repeat the keys on every row; protobuf and Avro put the schema outside the payload and pay field tags or rely on an agreed schema file; columnar formats (Parquet, Arrow) pay a schema elsewhere and gain compression but lose row-at-a-time streaming. When the producer knows the types, the tag on every cell is redundant, and a batch header is the natural place to say them once.

## Decision

1. **A typed record batch is schema + rows.** The wire layout is `[schema][row count][row]*`. The top-level schema must be a `struct`: its fields are the columns, and a row is a JSON object keyed by those field names (the wire writes the cells positionally in declaration order). There is no per-cell type tag and no row length.
2. **The schema is a first-class acc value (ADR-0006).** A `Spec` descriptor is written as tag 0
   (`TAG_SCHEMA`) followed by a compact schema grammar: one kind byte per node (struct, list, map,
   scalar), a field count and field names with an optional bit for structs, nested arbitrarily
   (struct in struct, list of structs, map of structs). It travels inside the batch, is read by the
   format's own reader/writer, and needs no external IDL and no second line format for types. The
   JSON-shaped descriptor tree (`Spec::to_value` / `Spec::from_value`) is a display and JSON Schema
   interchange form, not the wire form. Compound subtrees may be referenced through a caller-owned
   schema vocabulary (kind 10, ADR-0007); the root stays inline. The descriptor vocabulary:
   - simple kinds as strings: `null`, `bool`, `int` (signed zigzag varint), `uint` (unsigned prefix-monotonic varint, ADR-0011), `float` (f64 little-endian), `str` (length varint + UTF-8), `dynamic` (the generic value layer, tag included);
   - `{"list": <spec>}`, `{"map": <spec>}` (string keys, values of `<spec>`);
   - `{"struct": [{"name": <str>, "type": <spec>, "optional": true}...]}` — `optional` is written only when true.
   - Depth limit 64; duplicate field names in one struct are rejected; `bytes` waits for a value currency that can carry binary bytes (the current JSON value cannot emit the reserved tag).
3. **Tag-free cells follow the declared type.** `null` writes nothing; `bool` one byte; `int`/`uint` varints; `float` eight bytes; `str` a length prefix and its bytes; lists and maps a count then elements keyed by the map's own order; structs a presence bitmap (only over optional fields, LSB first, `ceil(optional_fields / 8)` bytes — the same bitmap rule as declared values) followed by the required and present optional cells in declaration order. A struct value in the Rust currency is a JSON object keyed by field names at every level (top-level row and nested struct alike).
4. **Absence is key absence.** An optional field is present if and only if the object carries its key; a missing key is absent (its bit stays clear, no bytes are written), and decoding omits absent keys from the object. A key present with JSON `null` is a value: it is an encode error unless the field's spec is `null` or `dynamic`, where a present null is encodable and distinct from absence. A required field's key must be present; unknown keys are rejected.
5. **The untyped `Records` stays.** A batch whose shapes vary per row, or whose consumer does not know the fields, stays on `Records` (names once, tagged cells). Typed batches are for the repeated-shape case; neither replaces the other.
6. **JSON Schema is an interchange, not the definition.** Conversion in both directions (nested included) maps `struct` to an object with `required`, `optional` to omission from `required`, `list` to an array, `map` to `additionalProperties`, `dynamic` to an unconstrained schema, the scalar kinds to their JSON types. `x-acc-order` carries the declaration order (JSON Schema objects carry none) and `x-acc-kind: "uint"` the unsigned integer kind; the converter with its mapping and refused constructs is ADR-0004.
7. **Wire versions.** Typed records landed at `VERSION` 4 without touching existing encodings;
   the vocabulary map tag of ADR-0003 moved the format to `VERSION` 5; ADR-0006 moves it to
   `VERSION` 6 (schema tag 0 + compact schema grammar, generic value tags shifted by one);
   ADR-0011 moves it to `VERSION` 9 (prefix-monotonic unsigned varint).

## Alternatives considered

- **Field ids on every cell (protobuf style).** Buys evolution and skipping unknown fields; when the schema is in the batch and both ends are closed, it is per-cell overhead that the whole design exists to avoid. Rejected.
- **Schema only outside the payload (Avro/protobuf/Parquet style).** Smallest bytes per batch when the schema is large and reused, but the payload stops being self-describing and every reader needs the schema out of band. A future vocabulary/registered-schema optimization can hoist a repeated schema; the self-contained form is the baseline (see ADR-0003 for out-of-band tables).
- **Columnar typed batch.** Same-type columns compress better and drop per-value tags, but decode becomes non-streaming across columns and random row access needs an index. Different access pattern; rejected for this format.
- **Keeping a tag on every cell and only adding optional types.** Cheaper to build, but leaves the central redundancy (one tag per cell) in place. Rejected.

## Consequences

- Producers pass rows as `acc::Value` maps keyed by field name (`TypedRecords { schema: Spec, rows: Vec<Value> }`); a missing required key, an unknown key, or a cell of the wrong kind is an encode-time error, and decoding returns objects with absent optionals omitted.
- The same schema tree is the input to the JSON Schema converter (ADR-0004); vocabulary stays a map-key mechanism for dynamic maps (ADR-0003) and does not change how structs name their fields.
- A nested schema is a tree, not a reference graph: recursive types are not expressible (a type cannot contain itself). Depth cap 64 is the guard; recursive schemas, if ever needed, introduce named references (the vocabulary work already has the table mechanism).
