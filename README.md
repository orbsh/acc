# acc

> **Languages:** English (primary) · [中文](README.zh-CN.md)

acc is a schema-driven binary wire format. The name is from *aggregate*: one encoding aggregates a value, the schema that describes it, and (through a vocabulary) the names it uses.

## Layers

- **Declared values** — closed types encode their fields by the schema: a presence bitmap for optional fields, positional values in declaration order, no field names, no type bytes, no frame lengths. `AccWire` generates the codec for Rust types.
- **The generic value layer** — an arbitrary JSON-shaped value (null, bool, int, uint, float, string, bytes, array, map) carries a one-byte type tag, then its payload. This is the schema-less escape hatch.
- **Records** — a struct array in the generic layer: the field names are written once, then one tagged value list per row. Self-describing, no external schema.
- **Typed records** — a schema-bearing record batch: the type descriptor travels in the batch, so cells carry no type tag; optional fields use a per-row presence bitmap; nested structs, lists and maps recurse.

A framed message is one version byte (`VERSION`) followed by the encoded value. Integers are unsigned LEB128 varints and signed integers are zigzag varints; overlong varints are refused.

## Ideas

These are the properties the format is built around.

1. **Declared values carry no field ids.** Protobuf spends a field tag per present field to buy schema evolution and skipping unknown fields. When both ends already share a closed schema, that id is pure overhead: acc's declared values are positional, with one presence bitmap and no per-field tag at all.

2. **The schema is written in acc itself.** A type descriptor is a tree of the generic value layer (`str`, `uint`, `{"struct": [...]}`, `{"list": ...}`). Schemas nest, compare, hash and travel with the data using the same decoder — no external IDL is required, and there is no second wire format for the schema.

3. **Typed rows have no per-cell tags.** Once a batch declares its schema, each cell follows its declared type: strings and bytes carry only a length prefix, integers are varints, fixed-width values are raw, and an optional field costs one bit in the row's presence bitmap. Nested structures recurse with the same rule.

4. **Struct arrays stay self-describing.** `Records` writes the shape once per batch instead of repeating keys per row (what JSON, CBOR and MessagePack do for a list of maps), without requiring a schema to live outside the batch (what protobuf, Avro, FlatBuffers and Parquet need). The schema-bearing typed batch makes the same trade with types instead of tags.

5. **JSON Schema is an interchange format, not the definition.** The acc schema tree is the primary form. It converts to and from JSON Schema in both directions, nested schemas included (`struct` → object + required, optional → omitted from required, list → array, map → additionalProperties, dynamic → any). JSON repeats keys per row and the schema per object, which is acceptable for an interchange representation and not something the binary side tries to imitate.

6. **A vocabulary interface makes map keys numeric.** Repeated map keys can be replaced by numeric ids resolved through a scoped vocabulary the caller owns and passes out of band. Each vocabulary has a `VocabId` scope with its own id space (ids start at 1, never reused); the consuming site declares the scope id at encode/decode time, the table is never inside the encoded value, and the table is either static or append-only. Structures do not need this: a typed record batch keeps its field names in the schema header once, so the vocabulary serves the dynamic map surface only.

7. **Where it stops.** acc is not an ordered key encoding (use fixed-width big-endian or prefix-monotonic integers where byte order must equal value order), not columnar, and deliberately not forward-compatible by field-skipping: a closed schema evolves by a version or schema identity, not by paying a tag on every field.

## Layout

- `crates/acc` — the codec: framing, declared-value traits (`Encode`, `Decode`, `Fields`, `Schema`), the generic value layer, `Records`, and typed records.
- `crates/acc_derive` — the `AccWire` derive generating `Encode`, `Decode`, `Fields` and `Schema` for Rust types.

## Consumers

- fluxen — the renderer's wire protocol and action vocabulary.
- reflux — Python bindings and the Rust SDK over the same codec.
- DevTools — a wasm decoder over the generic value layer.
- okm — evaluates the value layer and typed rows as a payload encoding (okm's own keys stay in okm's order-preserving key encoding).

## History

Split out of `fluxen`'s `crates/acc` (history preserved) on 2026-12-21. The original format decision is ADR 0080 in the fluxen repository; the format's own decisions live in [docs/adr](docs/adr/README.md).
