# PLAN

> **Languages:** English (primary) · [中文](PLAN.zh-CN.md)

Each phase ties back to an ADR; a design detail lives in its ADR, a checkbox lives here.

## Phase 0 — extracted workspace (landed)

- [x] Split `crates/acc` out of fluxen with its history; add `crates/acc_derive` for the `AccWire` derive (ADR-0001).
- [x] Remotes `github-fjord:orbsh/acc` (fetch) and `iffy.me:ai/acc` (push); independent versioning starting at v0.2.0.

## Phase 1 — schema-bearing typed records (ADR-0002)

- [x] `Spec` descriptor tree: `null`/`bool`/`int`/`uint`/`float`/`str`/`dynamic`, `list`, `map`, `struct` with named optional fields; encoded as a tagged compact schema value (ADR-0006) with the JSON descriptor form kept as conversion/presentation; depth cap 64; duplicate field names rejected.
- [x] `TypedRecords { schema, rows }`: wire `[schema][row count][rows]`; top-level schema must be a struct; tag-free cells; per-struct presence bitmap over optional fields; rows and nested structs are `acc::Value` maps, absent optional keys omitted on decode.
- [x] Encode errors for missing required fields, unknown fields, wrong cell kind, and malformed schema; decode errors for truncated input and invalid schema.
- [x] Tests: round trips of every kind, nested structs, lists/maps of structs, optional bitmap both states, error cases, and a size check against `Records` on the repeated-row case (no per-cell tag).
- [x] Docs synced: README layers (typed records is already listed), ADR-0002 status.

## Phase 2 — vocabulary interface (ADR-0003)

- [x] Scoped vocabularies: `VocabId` (scope), `Vocab` (static `from_names` with ids at position + 1; append-only `new` + `intern`; ids start at 1, 0 invalid, never reused), `Vocabs` out-of-band registry.
- [x] Consumer declares the scope id at the encode/decode site: `encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`, `TypedRecords::encode_with_vocab` / `decode_with_vocab`; id-keyed maps use `TAG_MAP_VOCAB` (10 in v5, shifted to 11 in v6 by ADR-0006); `VERSION` 4 → 5.
- [x] Vocabulary is for maps only; structs and `Spec` keep field names in their schema header (no vocab schema form). Refusal paths: unknown scope, unknown key id, duplicate key id, scope-less decode of `TAG_MAP_VOCAB`.
- [x] Tests lock inline and id byte layouts, scope separation, id stability, nested maps, typed-record dynamic cells, and caller guidance for cached bytes is recorded in ADR-0003.

## Phase 3 — schema interchange (ADR-0004)

- [x] `Spec::to_json_schema` / `Spec::from_json_schema`: nested conversion of every kind (struct → object + properties + required + `additionalProperties: false` + `x-acc-order`, optional → omitted from required, `uint` → `x-acc-kind: "uint"`, list → `items`, map → `additionalProperties`, dynamic → `true`, scalars → JSON types).
- [x] Import accepts the structural subset (including `{}`/annotation-only as dynamic, closed objects as structs, `additionalProperties` objects as maps), ignores annotations, and refuses unsupported keywords, union types, tuple items, `false`, open objects with properties, and malformed extensions instead of dropping them.
- [x] Tests: export shape, nested round trip, extension-driven ordering/required, fallback order without `x-acc-order`, dynamic inputs, refusal list, depth cap in both directions; mapping and lossy spots recorded in ADR-0004.

## Phase 4 — consumers (tracked in their repositories)

- [x] fluxen (`8c8cdda`) and reflux (`0b48fc8`) switch from the in-tree copy to a git dependency on acc (v0.3.0, wire VERSION 5); fluxen's devtools decoder and reflux's PyO3 binding pin `acc` from its repository too.
- [x] DevTools wasm decoder depends on acc from this repository (fluxen's `acc_decoder.wasm` rebuilt at 141 500 B with acc v0.3.0); fluxen's extension stays fluxen's (ADR-0005).
- [x] fluxen evaluated typed records for the stamp parameter rows: stays `Records`. The v4 generic-schema batch was 2 388 B vs 2 516 B (~5%); with the v6 compact schema it is 2 346 B vs 2 516 B (170 B, ~6.8%). Still `Records`: template parameters declare names without types, mixed-type columns would degrade to `dyn` and pay tags plus schema overhead, and the change is not byte-compatible with `Records` (fluxen ADR 0037).
- [x] okm evaluates acc's value layer / typed rows as a payload encoding; decision owned by okm.

## Phase 5 — schema as a first-class tagged value (ADR-0006)

- [x] `TAG_SCHEMA = 0` leads the value tag space; generic value tags shifted by one (null 1 … `TAG_MAP_VOCAB` 11); `VERSION` 5 → 6; generic `decode_value` / `decode_value_vocab` reject tag 0.
- [x] Compact schema grammar: per-node kind byte (null 0 … struct 9), struct field count + name + kind/optional byte (bit 7), direct `Spec` encode/decode with no intermediate `Value` tree; depth 64, duplicate names, ≤64 optional fields checked. Two-column schema 58 B → 16 B; 87-row batch 2 388 → 2 346 B.
- [x] `Spec::to_value` / `Spec::from_value` kept as JSON descriptor conversion for display/JSON Schema interchange, not wire.
- [x] Tests lock exact schema bytes (tag 0, kinds, optional bit), reject missing tag / unknown kind / stray optional flag, and generic `Value` refuses tag 0; `crates/acc-wasm` rebuilt and its Node golden updated for v6.

## Phase 6 — schema references via a schema vocabulary (ADR-0007)

- [x] Schema kind 10 (`KIND_REF`) inside the schema grammar: optional flag bit 7 works on refs; compound nodes (`list`/`map`/`struct`) may reference, scalars stay inline; no new value tag (`TAG_SCHEMA` 0 unchanged).
- [x] `SchemaVocab` / `SchemaVocabs` in `crates/acc/src/schema_vocab.rs`: caller-owned scoped table (`VocabId` scope, separate registry from map-key `Vocabs`), ids from 1 (0 invalid), static `from_specs` or append-only `intern`, ids stable, entries validated (depth 64, duplicate fields, ≤64 optionals).
- [x] Encoders write the root schema inline and replace matching nested compounds with 2-byte refs: `Spec::encode_with_schema_vocab`, `TypedRecords::encode_with_schema_vocab`; decoders resolve refs anywhere including a root ref: `Spec::decode_with_schema_vocab`, `TypedRecords::decode_with_schema_vocab`; unknown id, id 0, missing scope, ref-expanded depth > 64 and plain decode of kind 10 all refused.
- [x] `VERSION` 6 → 7; tests in `crates/acc/tests/schema_vocab.rs` (compression + roundtrip, optional refs, scalar never referenced, static/dynamic tables, errors, depth cap); acc-wasm rebuilt and Node golden updated.

## Phase 7 — transparent bytes, ordered maps, caller-supplied schema rows (ADR-0008)

- [x] `Spec::Bytes(Option<usize>)` kind 11 with width code; fixed width checked on encode, variable length prefixed; JSON cells base64; generic tag 8 decodes to `acc:bytes:<base64>`; descriptor/JSON Schema forms.
- [x] Map encode/decode preserves insertion order (the ordered `acc::Value::Map` pair list; `serde_json` `preserve_order` was only needed while the boundary tree was a serde tree, ADR-0018).
- [x] Native `acc::Value` (`encode_value_with_spec`/`decode_value_with_spec`, no JSON/base64 in the normal path; distinct Int/Uint; raw Bytes cells); JSON/base64 forms are the interchange boundary.
- [x] `encode_value_with_spec` / `decode_value_with_spec` (schema supplied out of band, optional map-key vocab scope), exported from the crate root; the earlier JSON-tree pair `encode_with_spec` / `decode_with_spec` was removed by ADR-0018.
- [x] Random field access (ADR-0009): `crates/acc/src/access.rs` — `FieldSpan`, `field_span`, `decode_field`, `replace_field`, `remove_field`, `write_field_in_place`; top-level `Spec::Struct` fields only, no new crate/dependencies; tests `random_access.rs` (5 pass).
- [x] Dynamic values as fields and roots (ADR-0010): `Spec::Dynamic` is a regular node — optional struct field (`__okm_dynamic__`) or root (`Spec::Dynamic` document, first byte `TAG_MAP_VOCAB`), vocab scope at every dynamic map, okm `Variant` widening aligned; no wire change.
- [x] Rev `v0.6.1`: native value codec, random field access and dynamic-root clarifications.
- [x] downstream cutover (fluxen/reflux goldens and version byte).

## Phase 8 — one prefix-monotonic unsigned varint (ADR-0011)

- [x] Replace LEB128 in `Writer::put_varint` / `Reader::get_varint` with okm's prefix-monotonic layout (width from leading ones, big-endian payload, width 9 = `0xFF` + 8-byte `u64`); every schema id, count, length, value, typed cell and access skip uses it.
- [x] Keep ZigZag unchanged on top of the new unsigned encoding; reject truncated input and non-minimal widths.
- [x] `VERSION` 8 → 9; golden/roundtrip tests for width boundaries (`0`, `127`, `128`, `1000`, `16383`, `16384`, `u64::MAX`) and non-minimal rejection in `crates/acc/src/lib.rs`; acc-wasm rebuilt and Node golden updated; rev `v0.7.0`.

## Phase 9 — per-entry map key form (ADR-0012; absorbed by ADR-0014)

- [x] Landed in `VERSION` 10 as part of ADR-0014 (Phase 11): variant map entries use one key vint (`0` + inline string, `n >= 1` vocabulary id), encoding is a read-only resolver, the same key grammar serves schema-driven `map<V>` cells, and the old map-level tag split is retired.

## Phase 10 — the variant head carries the payload length (ADR-0013; absorbed by ADR-0014)

- [x] Landed in `VERSION` 10 as part of ADR-0014 (Phase 11): every variant value has head byte `payload_len << 4 | type` (0..14 inline, 15 = escape vint), payload lengths are bounded and consumed exactly, `str`/`bytes`/`array`/`map` drop their inner length/count, and `skip_variant` skips whole subtrees from the head.

## Phase 11 — storage-first value model, `VERSION` 10 (ADR-0014)

- [x] Schema kinds 0..25 and their parameters: null, bool, u8..u64, i8..i64, f32/f64, fixed_bytes(N), uuid4/uuid7, vocab<W>, quant<P>, offset(base), vint<W>, str, bytes, list<T>, map<V>, struct (with `open` flag), variant, ref (kind 25); big-endian fixed cells; `Spec`/`Value`/JSON Schema/descriptor updates.
- [x] Struct document layout: `fixed | flags | bitmap? | optional fixed | root variant segment | variable cells`; degenerate layouts (fixed-only has no flags; open-only normalizes to root `variant`); flags bits optional/variable/variant-present; no per-region lengths.
- [x] Variant layer: head byte `payload_len << 4 | type` (types 1 uint, 2 int ZigZag vint, 3 f64 BE, 4 bool, 5 null, 6 str, 7 bytes, 8 array, 9 map; 0 reserved for schema, 10..15 free); payload bounds validated; head-length skip.
- [x] Per-entry map keys in variant maps and typed `map<V>` cells (read-only vocabulary resolver; cross-form duplicate detection; unknown id and missing scope refused); typed `list<T>`/`map<V>` cells with `payload_len` frames and fixed-element packing.
- [x] Typed collections: `[schema value][container kind byte][data area]`; `TypedRecords` is the array case over a struct schema; schema-vocabulary refs renumbered to kind 25.
- [x] Tests: `crates/acc/tests/wire_v10.rs` pins the wire-format reference bytes and every v10 kind; existing suites updated (typed records, transparent bytes, random access, schema vocab, vocab, JSON Schema); `cargo test --offline` and `cargo clippy --offline --all-targets` green.
- [x] Docs synced: `docs/internals/wire-format.md` is the single byte reference; `docs/internals/value-codec.md` removed with the v9 format; README/ADR-0012/0013/0014 and module docs updated.
- [x] Downstream cutover: fluxen/reflux pins and goldens, `acc-wasm` rebuild (`acc_wasm.wasm` + Node golden), okm v2 pin and adapter, `bindings/acc-py`, and the okm encoding docs/ADRs listed in ADR-0014 §5 move to acc.

## Phase 12 — runtime encoding options (ADR-0016)

- [x] `Options` value (`int_encoding` knob; `Default` = compact; `Options::COMPACT` / `Options::FIXED`; `with_int_encoding`) replaces `TypedProfile` / the marker presets in `crates/acc/src/typed.rs`.
- [x] `TypedCell` / `TypedDocument` lose the type parameter (`fixed_width(opts)`, `typed_spec(opts)`, encode/decode take `&Options`, threaded with `depth`); `encode_typed_bytes[_with]` / `decode_typed_bytes[_with]`; `*_as::<T, P>` removed.
- [x] `AccTyped` derive drops the profile attribute parser and generated profile methods; `#[acc(...)]` on an `AccTyped` struct is a compile error naming `Options`.
- [x] Tests: profile test rewritten over `Options` (compact/fixed specs and bytes, `Options::FIXED`, builder override); README/README.zh-CN declaration surface and Ideas #7 updated; wire `VERSION` stays 10.

## Phase 13 — enum schema kind and tidy kind numbering (`VERSION` 11, ADR-0019)

- [x] Schema kind renumbering: fixed kinds 0..17 unchanged; variable kinds become 18 `vint`, 19 `str`, 20 `bytes`, 21 `list`, 22 `map`, 23 `struct`, 24 `enum`, 25 `variant`, 26 `ref`; `VERSION` 10 → 11; kind constants, schema grammar, wire docs and fixtures updated; old v10 frames rejected.
- [x] `Spec::Enum { variants: Vec<EnumVariant> }`, `EnumVariant { name, ty }`: schema grammar kind 24 payload = `variant_count` vint (1..=65536) + per variant non-empty unique name + nested payload schema (unit = `Spec::Null`); depth 64 applies; descriptor `to_value`/`from_value` spell `{"enum": [{"name": ..., "type": ...}]}`; `to_json_schema` refuses `Enum`; direct JSON text uses the single-key object `{"Name": <payload>}` (unit `{"Name": null}`).
- [x] Value codec: enum cell = tag (1 byte for count ≤ 256, 2 bytes big-endian for 257..=65536; tag ≥ count refused) + chosen variant's payload cell; unit = tag only; root enum document is the cell (no flags/bitmap); required field in variable cells (flags bit 1, no bitmap bit); optional field in the shared presence bitmap, absent = zero bytes; structs with no enum field keep their exact v10 bytes.
- [x] `AccTyped` derive enums: `TypedCell` + `TypedDocument`; unit / newtype / named / tuple variants (`Spec::Null`, payload schema, `Spec::Struct` with `f0`, `f1`, … for tuple fields); field type mapping resolves `Spec::Enum`; generics still refused; `#[acc(open)]` on an enum refused; `Option<E>` fields work; `Options` does not change tags.
- [x] Tests: schema bytes for kind 24; tag width boundary at 256/257 variants; tag ≥ count refused; root enum document layout vs field enum flags/bitmap (required/optional present/absent); unit/newtype/named/tuple round trips; non-enum struct bytes unchanged vs v10 except `VERSION`; schema vocabulary refs and random field access with enum fields; descriptor and JSON text round trips; JSON Schema refusal; `AccTyped` enum derive tests; `cargo test --offline` and `cargo clippy --offline --all-targets` green.
- [x] Docs synced: `docs/internals/wire-format.md` kind table (0..26) and enum cell/tag rules, `docs/schema-descriptor.md`, README/README.zh-CN schema kinds and declaration surface, module docs; ADR-0019 status Accepted.
- [x] `crates/acc-wasm` rebuilt for wire 11 and Node golden regenerated; release `v0.11.0`.
- [x] Downstream cutover: okm v0.6.6 (+ four binding locks), fluxen v0.9.3 (+ DevTools decoder wasm), reflux v0.6.12, prism v0.6.1, effector/induction/gravity/skiff/ludifex lock follows; aura/krystallizer lock follows (gitignored).

## Phase 14 — struct children block (`VERSION` 12, ADR-0020)

- [x] `Spec::Struct { children: Option<String> }`, `Spec::node`, `DEFAULT_CHILDREN_KEY`; validation refuses an empty key and a field colliding with the key; empty field list allowed only with a children block.
- [x] Schema grammar: struct flags bit 1 + boundary key `[len vint][UTF-8]` before the fields; bits 2..7 reserved; decoder validates.
- [x] Document layout: child-capable structs always flexible; flags bit 3 = children present; trailing region `[payload_len vint][child documents...]` (each child self-delimiting, no per-child prefix); empty region with bit 3 refused; depth bounded by `MAX_DEPTH`.
- [x] Boundaries: `Value` map entry under the key (`Value::List`), JSON text parse/emit under the same key (default `children`, custom key supported), descriptor `"children": "<key>"`, JSON Schema export refuses a children struct, `TopFields`/`TypedRecords` rows keep the block, random access offsets unchanged.
- [x] Tests: `crates/acc/tests/children.rs`; `cargo test --offline` and `cargo clippy --offline --all-targets` green.
- [x] Docs synced: ADR-0020 (anonymous nesting note; graph edges/adjacency need no block), wire-format, schema-descriptor, README twins, ADR index.
- [x] `crates/acc-wasm` rebuilt for wire 12, Node golden updated; release `v0.12.0`.

- [x] Declared layer: `#[acc(children)]` on an `AccWire` struct field sets `TypeDesc.children`; `desc_to_json` adds `"children": true`; wire bytes unchanged; `crates/acc/tests/derive_roundtrip.rs` pins the flag; release `v0.12.1`.

## Phase 15 — declared-layer ordered `Map<T>` (ADR-0021)

- [x] `crates/acc/src/map.rs`: insertion-ordered `Map<T>` (IndexMap semantics, string keys, no new dependency), `encode_with_vocab`/`decode_with_vocab` using the per-entry map key grammar, duplicate-key refusal, optional `serde` feature support.
- [x] `AccWire` derive: unwrap `Map<T>` in `child_desc` so nested declared types stay reachable in `vocab_json`; generic `Map<T>` fields encode via `Encode`/`Decode`.
- [x] Tests: `crates/acc/tests/declared_map.rs` (order, replace/remove, wire bytes, vocab spelling, duplicate/unknown-id errors, `AccWire` struct roundtrip); `cargo test --offline` and clippy green.
- [x] Docs synced: ADR-0021 twins, ADR index, README twins declaration surfaces, module docs; `acc::VERSION` stays 12.

## Landed outside the phases

- [x] Direct Rust typed encoding: `AccTyped` derive, `TypedCell` / `TypedDocument`, optimistic one-byte `payload_len` backfill, and document-level fixed/vint profiles (ADR-0015).
- [x] `crates/acc-wasm` — generic wasm decoder (generic values, typed record batches), JS loader, Node test, committed wasm (ADR-0005); acc-wasm is its own standalone crate built with `--target wasm32-unknown-unknown`.
- [x] Open typed documents: `#[acc(open)]` marks the schema open (`Spec::Struct { open: true }`), derive emits `TypedOpenDocument`, and the Rust shape is `(T, Value)` (variant map/Null extras; empty map or Null writes no root segment; closed stays `T` and rejects unknown fields); the open bit is schema state, not inferred per value; fully dynamic data uses `Spec::Variant` / `acc::Value`.
- [x] Direct JSON text ↔ acc bytes (ADR-0017): the schema-less variant layer uses `encode_value_json` / `decode_value_json` (+ `_with_vocab`); schema-guided `encode_json_with_spec` / `decode_json_with_spec` cover every `Spec` shape (static/optional/variant fields, root variant, open structs and nested struct cells). Per-container head/payload-length backfill; no value tree and no sizing pass; tests in `json_text` (`tests`, `schema_text_tests`) pin the canonical text and byte round trips.
- [x] `acc::Value` is the single value tree; `serde_json` dropped from the dependency graph (dev-dependency only), `ryu` for float text, optional `serde` feature implementing `Serialize`/`Deserialize` on `acc::Value`, `value_to_json_text`; `TypedRecords` rows are `acc::Value` maps; `encode_with_spec`/`decode_with_spec` and the JSON-document cell codec removed (ADR-0018). No wire change; `VERSION` stays 10; `acc-wasm` rebuilt and its Node test passes.
