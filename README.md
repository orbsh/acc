# acc

> **Languages:** English (primary) · [中文](README.zh-CN.md)

acc is a schema-driven binary wire format. The name is from *aggregate*: one encoding aggregates a value, the schema that describes it, and (through a vocabulary) the names it uses.

## The main selling point: the schema is acc

The schema is not an external IDL and not a second wire format: it is a first-class acc value with tag 0 (`TAG_SCHEMA`), followed by its own compact schema grammar — a kind byte per node (struct, list, map, scalar, or kind 10 = a reference into a caller-owned schema vocabulary), field names and an optional bit for structs, nested as deep as the data. The root schema stays inline for self-description; nested compound schemas may be referenced (2 bytes) when the caller declares the schema vocabulary scope. It travels with the data, compares, hashes, is read by the same `Reader`/`Writer`, and nests as deep as the data does (struct in struct, list of struct, map of struct). A typed record batch is fully self-describing: it carries its own schema, nothing has to be registered before decoding, and there is no separate schema channel to keep in sync. The JSON-shaped descriptor tree produced by `Spec::to_value` / `Spec::from_value` is a display and interchange form, not the wire form. The self-describing layers also ship with a generic wasm decoder (`crates/acc-wasm`) that reads value bytes and typed record batches without any vocabulary. JSON Schema exists only as an interchange representation of that tree.

## Layers

- **Declared values** — closed types encode their fields by the schema: a presence bitmap for optional fields, positional values in declaration order, no field names, no type bytes, no frame lengths. `AccWire` generates the codec for Rust types.
- **The generic value layer** — an arbitrary value (null, bool, int, uint, float, string, bytes, array, ordered map) carries a one-byte type tag, then its payload. This is the schema-less escape hatch. The normal path uses the native `acc::Value` tree (`encode_value_with_spec`/`decode_value_with_spec`); `serde_json` forms and base64 are the interchange boundary only.
- **Records** — a struct array in the generic layer: the field names are written once, then one tagged value list per row. Self-describing, no external schema.
- **Typed records** — a schema-bearing record batch: the type descriptor travels in the batch as a tagged schema value (tag 0 + compact schema grammar), so cells carry no type tag; optional fields use a per-row presence bitmap; nested structs, lists and maps recurse.

A framed message is one version byte (`VERSION`, currently 9) followed by the encoded value. Value tag 0 is the schema value (schema kind 10 is a schema-vocabulary reference); the generic value layer tags start at 1 (`TAG_BYTES = 8` is a length-prefixed raw byte string; in JSON it appears as `acc:bytes:<base64>`). Maps keep insertion order. Schema kind 11 is transparent bytes (`Spec::Bytes`, optional fixed width). Unsigned integers use one prefix-monotonic varint (width from the first byte's leading 1-bits, big-endian payload, so byte order equals value order) and signed integers are zigzag varints over the same layout; non-minimal varint widths are refused.

Byte-level layout notes: the current v9 format is in [docs/internals/value-codec.md](docs/internals/value-codec.md); the authoritative reference for the ADR-0014 target format (storage-first value model, `VERSION` 10, implementation pending) is [docs/internals/wire-format.md](docs/internals/wire-format.md).

## Ideas

These are the properties the format is built around; the first is the one the rest follow from.

1. **The schema is written in acc itself, tagged first, and it nests.** Tag 0 is a first-class schema value with its own compact grammar, so schema and data share one `Reader`/`Writer` and one versioned format: no external IDL, no second wire format for types, no schema registry to consult before decoding. Nesting is not a special feature — struct in struct, list of struct, map of struct are ordinary nodes in that schema tree — and the same tree is what compares, hashes, converts to JSON Schema and travels in a batch header. The generic JSON-shaped map form of a schema (`Spec::to_value`) is for display and interchange only.

2. **Declared values carry no field ids.** Protobuf spends a field tag per present field to buy schema evolution and skipping unknown fields. When both ends already share a closed schema, that id is pure overhead: acc's declared values are positional, with one presence bitmap and no per-field tag at all.

3. **Typed rows have no per-cell tags.** Once a batch declares its schema, each cell follows its declared type: strings carry only a length prefix, integers are varints, fixed-width values are raw, and an optional field costs one bit in the row's presence bitmap. Nested structures recurse with the same rule.

4. **Struct arrays stay self-describing.** `Records` writes the shape once per batch instead of repeating keys per row (what JSON, CBOR and MessagePack do for a list of maps), without requiring a schema to live outside the batch (what protobuf, Avro, FlatBuffers and Parquet need). The schema-bearing typed batch makes the same trade with types instead of tags.

5. **JSON Schema is an interchange format, not the definition.** The acc schema tree is the primary form. `Spec::to_json_schema` and `Spec::from_json_schema` convert in both directions, nested schemas included: `struct` → object with `properties`/`required`/`additionalProperties: false`, optional → omitted from `required`, list → `items`, map → `additionalProperties`, dynamic → `true`, scalars → their JSON types. JSON Schema objects carry no field order, so the order travels in `x-acc-order`; signedness that JSON conflates travels in `x-acc-kind: "uint"`. Import accepts only that structural subset and rejects keywords it cannot honour (patterns, enums, refs, open objects with declared fields) instead of dropping them.

6. **A vocabulary interface makes map keys numeric.** Repeated map keys can be replaced by numeric ids resolved through a scoped vocabulary the caller owns and passes out of band. Each vocabulary has a `VocabId` scope with its own id space (ids start at 1, never reused); the consuming site declares the scope id at encode/decode time, the table is never inside the encoded value, and the table is either static or append-only. Structures do not need this: a typed record batch keeps its field names in the schema header once, so the vocabulary serves the dynamic map surface only. A separate schema vocabulary does the same for compound schema subtrees: `SchemaVocab`/`SchemaVocabs` (same scoped, out-of-band, id-from-1, static or append-only shape, own registry so ids cannot collide with key names) backs schema kind 10 references; the root schema stays inline and repeated nested schemas cost two bytes.

7. **Where it stops.** acc's unsigned varints are prefix-monotonic (byte order equals value order), but acc is not an ordered key encoding: signed integers are zigzag, lengths and presence bitmaps are not keys, and records/maps keep their caller order. Use a dedicated ordered encoding when the whole key must sort by bytes. acc is not columnar and deliberately not forward-compatible by field-skipping: a closed schema evolves by a version or schema identity, not by paying a tag on every field.

## Layout

- `crates/acc` — the codec: framing, declared-value traits (`Encode`, `Decode`, `Fields`, `Schema`), the generic value layer, `Records`, typed records, vocabularies, random top-level field access (`access.rs`) and the JSON Schema interchange.
- `crates/acc-wasm` — the generic wasm decoder for the self-describing layers (generic values and `TypedRecords`), with a JS loader, a Node test and the committed `acc_wasm.wasm`.
- `crates/acc_derive` — the `AccWire` derive generating `Encode`, `Decode`, `Fields` and `Schema` for Rust types.

## Consumers

- fluxen — the renderer's wire protocol and action vocabulary.
- reflux — Python bindings and the Rust SDK over the same codec.
- DevTools — fluxen's Chrome extension decodes fluxen's vocabulary with its own typed wasm; acc ships the generic decoder for self-describing layers (ADR-0005).
- okm — uses the value layer and typed rows as its payload encoding (okm's own keys stay in okm's order-preserving key encoding; the v2 merged document is decided, see okm ADR-0093).

## History

Split out of `fluxen`'s `crates/acc` (history preserved) on 2026-12-21. The original format decision is ADR 0080 in the fluxen repository; the format's own decisions live in [docs/adr](docs/adr/README.md).
