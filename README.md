# acc

> **Languages:** English (primary) · [中文](README.zh-CN.md)

acc is a schema-driven binary wire format. The name is from *aggregate*: one encoding aggregates a value, the schema that describes it, and (through a vocabulary) the names it uses.

## The main selling point: the schema is acc

The schema is not an external IDL and not a second wire format: it is a first-class acc value with tag 0 (`TAG_SCHEMA`), followed by its own compact schema grammar — a kind byte per node (kinds 0..26: null, bool, sized integers and floats, fixed and transparent bytes, uuid4/uuid7, vocab/quant/offset/vint wrappers, str, bytes, list, map, struct, enum, variant, or kind 26 = a reference into a caller-owned schema vocabulary), field names and an optional bit for structs, nested as deep as the data. The root schema stays inline for self-description; nested compound schemas may be referenced (kind byte plus vint id, two bytes for small ids) when the caller declares the schema vocabulary scope. It travels with the data, compares, hashes, is read by the same `Reader`/`Writer`, and nests as deep as the data does (struct in struct, list of struct, map of struct). A typed record batch is fully self-describing: it carries its own schema, nothing has to be registered before decoding, and there is no separate schema channel to keep in sync. The JSON-shaped descriptor tree produced by `Spec::to_value` / `Spec::from_value` is a display and interchange form, not the wire form. The self-describing layers also ship with a generic wasm decoder (`crates/acc-wasm`) that reads value bytes and typed record batches without any vocabulary. JSON Schema exists only as an interchange representation of that tree.

## Layers

- **Declared values** — closed types encode their fields by the schema: a presence bitmap for optional fields, positional values in declaration order, no field names, no type bytes, no frame lengths. `AccWire` generates the codec for Rust types (untouched by the v10 value model). Declared containers include `Vec<T>` and the insertion-ordered `Map<T>` (ADR-0021): a map cell is a count followed by per-entry keys in the ADR-0012 key grammar (inline string by default, vocabulary id via `encode_with_vocab`/`decode_with_vocab`) and the typed value cells.
- **Direct typed Rust values** — `AccTyped` generates the v11 struct-document layout (`TypedDocument` / `TypedCell`) straight from Rust structs and enums (enum variants map to the closed `enum` schema kind: unit = `null`, newtype = payload schema, named/tuple = `struct`), with one-byte optimistic `payload_len` backfill and no JSON or `acc::Value` tree. Layout choices are a runtime `Options` value: `Options::default()` (or `Options::COMPACT`) writes unsigned integers as vints, `Options::FIXED` keeps their declared fixed widths, `with_int_encoding` derives a variant from a preset; `encode_typed_bytes_with` / `decode_typed_bytes_with` take it (the plain `encode_typed_bytes` / `decode_typed_bytes` use the default) and nested types follow the same options. The older `AccWire` declared layer stays untouched. `#[acc(open)]` on the struct declares the schema's open root variant segment (not an encoding option): closed structs encode/decode as `T` and reject unknown fields; open structs implement `TypedOpenDocument` and their API shape is `(T, Value)` (extras is a variant map; empty map/`Null` means no root segment; no heap allocation). The open/closed bit lives in the schema, never inferred per value; fully dynamic data uses `Spec::Variant` / `acc::Value`.
- **The variant layer** — an arbitrary self-describing value (null, bool, uint, int, f64, string, bytes, array, ordered map) carries one head byte `payload_len << 4 | type` (payload 0..14 inline, 15 = escape vint), then its payload; containers are length-delimited without a count, and every value is skippable from its head. This is the schema-less escape hatch. The normal path uses the native `acc::Value` tree (`encode_value_with_spec`/`decode_value_with_spec`); JSON is a boundary, not a working tree. JSON text can cross straight to/from acc bytes without either tree at both layers: `encode_value_json` / `decode_value_json` (and `_with_vocab`) for the schema-less variant layer, and `encode_json_with_spec` / `decode_json_with_spec` for every `Spec` shape (static/optional/variant fields, root variant, open structs) — one pass, per-container head backfill (ADR-0017). `acc` has no `serde_json` dependency: a serde host enables the optional `serde` feature on `acc::Value` (`Serialize`/`Deserialize` under the same JSON-boundary conventions), and `value_to_json_text` renders a value tree as JSON text (ADR-0018).
- **Struct documents** — schema-driven records: one byte string of ordered regions (`fixed | flags | presence bitmap | optional fixed | root variant segment | variable cells | children block`), cells with no tag, fixed cells with no length, variable cells self-delimiting. An open root half is one variant value, and a struct may declare a self-recursive `children` block (ADR-0020): an anonymous ordered child list of the same node schema, keyed only at the Value/JSON boundary (default `children`).
- **Records** — a struct array in the variant layer: the field names are written once, then one variant value list per row. Self-describing, no external schema.
- **Typed collections / Typed records** — a schema-bearing homogeneous container: `[schema value][container kind byte (array or map)][data area]`; `TypedRecords` is the array case over a struct schema. The type descriptor travels in the batch, cells carry no type tag, optional fields use a per-row presence bitmap, nested structs/lists/maps recurse.

A framed message is one version byte (`VERSION`, currently 12) followed by the encoded value. Value tag 0 is the schema value (schema kind 26 is a schema-vocabulary reference). The variant layer type nibbles are 1 uint, 2 int (ZigZag vint), 3 f64, 4 bool, 5 null, 6 str, 7 bytes, 8 array, 9 map; type 0 is reserved and 10..15 are free. Map keys carry their own form in one key vint: `0` followed by `[len vint][UTF-8]` is an inline string, `n >= 1` is a vocabulary id; the same grammar serves variant maps and schema-driven `map<V>`. Fixed-width schema numbers are big-endian; `vint` is the unsigned prefix-monotonic variable integer (width from the first byte's leading 1-bits, big-endian payload, so byte order equals value order), and the variant layer's signed integers are ZigZag vints over the same layout; non-minimal vint widths are refused. `Spec::FixedBytes(N)` is fixed-width raw bytes, `Spec::Bytes` is length-prefixed raw bytes.

JSON boundary conventions: integers outside JSON's exact f64 integer range (±(2^53 - 1)) are written as decimal text literals (and either form is accepted on input); numeric wrappers (`offset`, `quant`, `vocab`, `vint`) convert to their logical number first (`offset` to the absolute i64, `quant` to the decimal with P places), then follow the same rule. `uuid4`/`uuid7` are RFC 4122 hyphenated text. Typed binary cells are `<kind>:<base64>` (`bytes:...`, `fixed_bytes:...`); unknown/transparent variant bytes are `acc:<base64>`. Time-related kinds use RFC 3339 text.

Byte-level layout reference: [docs/internals/wire-format.md](docs/internals/wire-format.md).

## Declaring schemas

There is no runtime `CollectionSchema` object: a schema is a `Spec` value, or a Rust type that emits one. The declaration surface has four shapes, chosen by what travels on the wire:

| API | declared by | schema on the wire | shape |
|---|---|---|---|
| `AccTyped` derive | Rust structs and enums (`#[derive(AccTyped)]`; structs closed by default, `#[acc(open)]` for an open root variant segment; enums become the closed `enum` kind; options are an `Options` value passed to encode/decode) | out of band (`typed_spec(&opts)`; open schema via `TypedOpenDocument`) | one v11 struct document or nested cell; closed is `T`, open is `(T, Value)`; `encode_typed_bytes[_with]` / `TypedCell::encode_typed_cell` |
| `TypedRecords` | explicit `Spec` + `acc::Value` row maps | inline header: `[schema value][array kind byte 0x01][data area]` | self-describing typed collection (array over a struct schema), encoded with `encode_frame` or `Encode` |
| `Records` | field names + variant-row cells | self-describing variant shape (names once, then variant values) | schema-less homogeneous rows; no `Spec` |
| `AccWire` derive | Rust types; generated `Encode`/`Decode`/`Fields`/`Schema` | out of band; `vocab_json` exports the descriptor tree | closed declared values (fluxen's action list and `Outflow`) |

`TypedRecords` is the collection entry point:

```rust
use acc::{Field, Spec, TypedRecords, Value};

let schema = Spec::structure(vec![
    Field { name: "slot".into(), ty: Spec::Str, optional: false },
    Field { name: "price".into(), ty: Spec::U64, optional: true },
]);
let batch = TypedRecords {
    schema,
    rows: vec![Value::Map(vec![
        ("slot".into(), Value::Str("a".into())),
        ("price".into(), Value::Uint(3)),
    ])],
};
let bytes = acc::encode_frame(&batch)?; // VERSION + schema + array kind + rows
```

`Spec` can be built from literals (`Spec::U32`, `Spec::List`, `Spec::Struct { fields, open, children }`, `Spec::Enum { variants }`), from the JSON descriptor (`Spec::from_value`) or from JSON Schema (`Spec::from_json_schema`); the JSON form is interchange/display, not the wire form. The descriptor grammar has its own reference: [docs/schema-descriptor.md](docs/schema-descriptor.md). Rows of `TypedRecords` are `acc::Value` maps keyed by field name, not `AccTyped` values; an `AccTyped` type's schema is available through `T::typed_spec(&opts)`, but no adapter turns its values into `TypedRecords` rows. The wire grammar also defines a `map` collection container (`0x02`), while the current Rust API exposes the array case (`TypedRecords`) only. `Records` is the schema-less alternative when columns have no common type or no schema is wanted. The byte layout for both is in [docs/internals/wire-format.md](docs/internals/wire-format.md) §7; the decision is ADR-0014 §4.

## Ideas

These are the properties the format is built around; the first is the one the rest follow from.

1. **The schema is written in acc itself, tagged first, and it nests.** Tag 0 is a first-class schema value with its own compact grammar, so schema and data share one `Reader`/`Writer` and one versioned format: no external IDL, no second wire format for types, no schema registry to consult before decoding. Nesting is not a special feature — struct in struct, list of struct, map of struct are ordinary nodes in that schema tree — and the same tree is what compares, hashes, converts to JSON Schema and travels in a batch header. The generic JSON-shaped map form of a schema (`Spec::to_value`) is for display and interchange only.

2. **Declared values carry no field ids.** Protobuf spends a field tag per present field to buy schema evolution and skipping unknown fields. When both ends already share a closed schema, that id is pure overhead: acc's declared values are positional, with one presence bitmap and no per-field tag at all.

3. **Typed rows have no per-cell tags.** Once a batch declares its schema, each cell follows its declared type: strings carry only a length prefix, integers are varints, fixed-width values are raw, and an optional field costs one bit in the row's presence bitmap. Nested structures recurse with the same rule.

4. **Struct arrays stay self-describing.** `Records` writes the shape once per batch instead of repeating keys per row (what JSON, CBOR and MessagePack do for a list of maps), without requiring a schema to live outside the batch (what protobuf, Avro, FlatBuffers and Parquet need). The schema-bearing typed batch makes the same trade with types instead of tags.

5. **JSON Schema is an interchange format, not the definition.** The acc schema tree is the primary form. `Spec::to_json_schema` and `Spec::from_json_schema` convert in both directions, nested schemas included: `struct` → object with `properties`/`required`/`additionalProperties: false`, optional → omitted from `required`, list → `items`, map → `additionalProperties`, variant → `true`, scalars → their JSON types; a closed `enum` has no form in the accepted subset so export refuses it. JSON Schema objects carry no field order, so the order travels in `x-acc-order`; signedness and widths that JSON conflates travel in `x-acc-kind`. Import accepts only that structural subset and rejects keywords it cannot honour (patterns, enums, refs, open objects with declared fields) instead of dropping them.

6. **A vocabulary interface makes map keys numeric.** Repeated map keys can be replaced by numeric ids resolved through a scoped vocabulary the caller owns and passes out of band. Each vocabulary has a `VocabId` scope with its own id space (ids start at 1, never reused); the consuming site declares the scope id at encode/decode time, the table is never inside the encoded value, and the table is either static or append-only. The form is per entry, not per map: a key vint of `0` introduces an inline string, `n >= 1` is an id, so hot keys cost one byte and cold/overflow keys stay inline in the same map. Encoding resolves against the tables read-only and never interns; allocation is the caller's. Structures do not need this: a typed record batch keeps its field names in the schema header once. A separate schema vocabulary does the same for compound schema subtrees: `SchemaVocab`/`SchemaVocabs` (same scoped, out-of-band, id-from-1, static or append-only shape, own registry so ids cannot collide with key names) backs schema kind 26 references; the root schema stays inline.

7. **One declaration, switchable encoding options.** A typed Rust declaration encodes under a runtime `Options` value: the default (compact) writes unsigned integers as vints, smaller on the wire; `Options::FIXED` keeps them at their declared widths, predictable cells for storage and direct access; `Options::default().with_int_encoding(...)` derives a variant from a preset. Options are data — a table declaration, a config value or a generated caller can carry one — and they apply to the whole document (nested types follow the same value). Presets are `Options::COMPACT` and `Options::FIXED`; a new knob is a new `Options` field with a `with_*` setter, never a new profile name or a derive attribute. The exported `Spec` records the resulting kinds.

8. **Where it stops.** acc's unsigned vints are prefix-monotonic (byte order equals value order), but acc is not an ordered key encoding: fixed-width signed fields are two's-complement (no sign flip), the variant layer's signed integers are ZigZag, lengths and presence bitmaps are not keys, and records/maps keep their caller order. Order transforms belong to the consuming key layer. Use a dedicated ordered encoding when the whole key must sort by bytes. acc is not columnar and deliberately not forward-compatible by field-skipping: a closed schema evolves by a version or schema identity, not by paying a tag on every field.

## Layout

- `crates/acc` — the codec: framing, declared-value traits (`Encode`, `Decode`, `Fields`, `Schema`), the generic value layer, `Records`, typed records, vocabularies, random top-level field access (`access.rs`) and the JSON Schema interchange.
- `crates/acc-wasm` — the generic wasm decoder for the self-describing layers (generic values and `TypedRecords`), with a JS loader, a Node test and the committed `acc_wasm.wasm`.
- `crates/acc_derive` — the `AccWire` derive generating `Encode`, `Decode`, `Fields` and `Schema` for Rust types, and the `AccTyped` derive generating `TypedDocument` / `TypedCell` (or `TypedOpenDocument` under `#[acc(open)]`) for the v11 typed layout, including enums.

## Consumers

- fluxen — the renderer's wire protocol and action vocabulary.
- reflux — Python bindings and the Rust SDK over the same codec.
- DevTools — fluxen's Chrome extension decodes fluxen's vocabulary with its own typed wasm; acc ships the generic decoder for self-describing layers (ADR-0005).
- okm — uses the value layer and typed rows as its payload encoding (okm's own keys stay in okm's order-preserving key encoding; the v2 merged document is decided, see okm ADR-0093).

## Versioning

Releases are tagged `v0.<wire>.<patch>`: the minor number is the wire `VERSION` byte (`v0.10.x` is wire version 10) and the patch number moves only when the wire version stays the same. A wire change always moves the minor (`0.10` → `0.11`); under Cargo's 0.x rules `^0.10` does not accept `0.11`, so a wire change is never a compatible upgrade. Rust API additions and fixes that keep the wire bytes unchanged ride a patch release. The major stays 0 while the Rust API is still settling; declaring 1.0, or moving the wire version into the major position (`v10.0.x`), is a separate decision — once a compatible minor bump can no longer carry a wire break, the wire version has to be the major number.

## History

Split out of `fluxen`'s `crates/acc` (history preserved) on 2026-12-21. The original format decision is ADR 0080 in the fluxen repository; the format's own decisions live in [docs/adr](docs/adr/README.md).
