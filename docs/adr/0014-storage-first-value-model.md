# 0014 — Storage-first value model: okm's types in one document layout

> **Languages:** English (primary) · [中文](0014-storage-first-value-model.zh-CN.md)

**Status:** Proposed (2026-12-21) — value-proposition-level refactor proposal awaiting confirmation; lands as one breaking change in the next wire version (`VERSION` 10). It absorbs ADR-0012 (per-entry map key form) and ADR-0013 (length-carrying head, skippable generic values); their surviving rules are restated below, the rest of the wire layout is replaced.

## Context

acc is okm's payload and storage format. Its current shape grew serialization-first: a generic value layer whose values all carry type tags, schema-driven cells that are opaque `Spec::Bytes` cells interpreted by okm's side codec (`okm-core/src/v2/types.rs`), and a schema whose own type vocabulary is much narrower than okm's value model (`okm-value/src/value.rs` `Variant` plus okm's field wrappers). That is the wrong priority for a format whose primary job is storage:

- okm stores one document per primary key and reads whole value slices; storage needs fixed-width fields at schema-computed offsets with zero copy, optional fields without sentinel hacks, mixed declared + open documents in one byte string, random access by schema offset and by length skip, and compact small rows.
- Processing/serialization (typed batches, frames) and generic/dynamic values (open fields, JSON/wasm interchange) are second and third surfaces on the same types — they must be served, not used to pick the layout.
- okm's type model already knows the shapes storage needs: static-width integers, floats, fixed byte arrays, uuids, vocabulary ids, fixed-point and offset arithmetic, varint, typed vectors, strings/bytes, plus a widthless dynamic `Variant` (unsigned/signed minimal big-endian, str, bytes, bool, null, array, map). acc should adopt that vocabulary instead of forcing okm to wrap everything in `Bytes`.

## Decision

### 1. Types: okm's vocabulary as acc's schema kinds

Fixed-width kinds (byte width is a schema constant; a cell is raw bytes, no tag, no length):

| kind | width | wire |
|---|---|---|
| `bool` | 1 | 0/1 |
| `u8` `u16` `u32` `u64` | 1 / 2 / 4 / 8 | unsigned big-endian |
| `i8` `i16` `i32` `i64` | 1 / 2 / 4 / 8 | two's-complement big-endian |
| `f32` `f64` | 4 / 8 | IEEE 754 big-endian |
| `fixed_bytes(N)` | N | raw N bytes |
| `uuid4` `uuid7` | 16 | raw 16 bytes (semantic kinds over fixed bytes) |
| `vocab<W>` (W ∈ 1,2,4,8,16) | W | unsigned BE id into the field's caller-owned data vocabulary |
| `quant<P>` | 8 | fixed-point i64 (value × 10^P) |
| `offset(base)` | 4 | u32 displacement from a schema-fixed base (logical i64) |
| `reverse<T>` | width of T | bit-flipped fixed scalar (descending order in ordered bytes) |
| `null` | 0 | nothing stored |

Variable-width kinds (cell rules in §2):

| kind | notes |
|---|---|
| `str` | UTF-8, length-delimited |
| `bytes` | raw bytes, length-delimited |
| `varint<u16\|u32\|u64>` | unsigned prefix-monotonic varint (ADR-0011); order-preserving; self-delimiting |
| `list<T>` | homogeneous typed list (okm `Vector<T>` is this kind; fixed-width elements pack without per-element frames) |
| `map<V>` | string-semantic keys with per-entry key form (§3); not a list convention |
| `struct { fields }` | named fields, optional bitmap, recursive document layout (§2) |
| `dynamic` | self-describing generic value (§2) |

Coverage of okm's value model: `Variant`'s `U8` `U16` `U32` `U64` `I64` `F64` `Str` `Bytes` `Bool` `Null` `Array` `Map` map to the fixed integer kinds, `f64`, `str`, `bytes`, `bool`, `null`, `list<dynamic>`, `map<dynamic>`; okm's wrappers land as `vocab<W>`, `varint<W>`, `quant<P>`, `offset(base)`, `reverse<T>`, `uuid4`/`uuid7`, `fixed_bytes(N)`, and `Vector<T>` becomes `list<T>`. Consumer-only wrappers (`Secret`, `Ref`/`Refs` key embedding) stay consumer semantics on top of fixed bytes or a declared relation, not acc kinds.

**Dynamic values are widthless; fixed widths live in schema cells.** The generic value layer's type set is okm's dynamic vocabulary (UInt, Int, F64, Str, Bytes, Bool, Null, Array, Map): integers there are minimal big-endian — unsigned drops leading zero bytes (never empty), signed is the shortest sign-extended two's-complement run — bounded by the head's length; they are variable-*width* big-endian, not prefix varints. A typed `u32` field is its fixed 4 bytes in the fixed section; a dynamic value that came from a `u32` reads back as UInt (okm's widening rule, ADR-0010).

**Signed numbers: no ZigZag.** A varint is an unsigned variable-length encoding (here prefix-monotonic, byte order = numeric order). ZigZag is not a varint; it is a signed→unsigned bijection laid before an unsigned varint so small magnitudes stay short, and it destroys numeric order (so it cannot ride an ordered key). The model has no ZigZag: fixed signed fields are two's-complement BE fixed width; dynamic signed values are minimal sign-extended BE bounded by the head length; the space-saving unsigned field type is `varint<uT>`; signed values with a known window use `offset(base)` or a fixed width. A signed compact ordered encoding is a future wrapper decision, not a default.

Endianness is big-endian for every fixed-width number (okm's wire); the old acc f64 little-endian and okm-vs-acc mismatch disappears.

### 2. One document layout, regions inside one value

A struct-rooted document (a storage row, or a nested struct) is one byte string of ordered regions — no second slot or segment, no offsets stored:

```text
[fixed section]       required fixed-width fields, declaration order, raw bytes
[presence bitmap]     ceil(optional_fields / 8) bytes, LSB first; omitted when the schema has no optional fields
[optional fixed]      present optional fixed-width fields, declaration order, raw bytes
[var_len varint]      only when the schema has variable fields AND a dynamic field that is present
[variable cells]      present variable-width fields, declaration order, each self-delimiting
[dynamic value]       the single dynamic field (if present), last: one generic value
```

- Fixed fields start at byte 0 of the document; each field's offset is a schema constant (affine over the widths of required fixed fields). Optional fixed fields are packed over the present ones in declaration order; offsets are computed by the bitmap plus schema widths (at most 64 optional fields, so bitmap arithmetic is bounded), and absent optionals contribute zero bytes. No optional region length is stored.
- Composites (`list`, `map`, nested `struct`) are variable cells even if all their leaves are fixed; a nested struct encodes its own document layout inside its frame. (A statically sized composite can be promoted to the fixed section later if measurement wants it.)
- Variable cells are tag-free (the schema knows the type) and self-delimiting:
  - `str` = `[len varint][UTF-8]`; `bytes` = `[len varint][raw]` (the length is the frame);
  - `varint<T>` = the prefix-monotonic varint bytes alone (self-delimiting by its prefix; no frame);
  - `list<T>` = `[payload_len varint][element cells...]`: fixed-width elements are packed, variable elements self-delimit by their own cell rule; the element count is derived from the payload, not stored;
  - `map<V>` = `[payload_len varint][key value cell...]` entries walk until the payload is consumed; no count;
  - nested `struct` = `[payload_len varint][nested document]`;
  - `dynamic` = one generic value (its head already carries the length; no outer frame).
- The generic value layer (dynamic cells, `Records`, JSON/wasm interchange) keeps ADR-0013's head byte `[len:4][type:4]`: type nibble = okm's dynamic vocabulary (0 reserved for the schema value, remaining nibbles free), payload length 0..14 bytes inline or `15` + escaping varint; payload is bounded and must be consumed exactly; containers (`Array`, `Map`) are length-delimited payloads of elements / entries with no count; map entries use §3's key grammar; every generic value is skippable from its head. `MAX_DEPTH = 64` applies on both writers and readers.
- A `struct` schema has at most one `dynamic` field; it is always the last region and rides the presence bitmap. A root schema of `dynamic` (a table with no declared fields) encodes the generic value alone, with no regions or bitmap.

**Do optional, variable, and dynamic regions each need their own length?** No region carries a length except where one is needed for a jump:

- Optional fixed region: no length — the bitmap plus schema widths give its extent and every offset.
- Variable region: no section length by default — the schema plus bitmap say which cells are present and each cell self-delimits, so forward parsing and per-field skip are O(1) per cell. The single `var_len` varint exists only when a dynamic region follows variable fields, so a reader can jump over all variable cells to the dynamic value without walking them.
- Dynamic region: no length — its generic head carries the payload length, and it is the last region (document end bound it as well).

**Can region locators live at the tail?** A fixed-width tail directory (e.g. u32 `var_len`, or per-field offsets) is possible, but rejected as the default: the variable start is already schema+bitmap arithmetic, a prefix `var_len` costs 1–3 bytes only on documents that have both variable and dynamic halves while a footer costs fixed bytes on every document, streamed rows (`TypedRecords`) have no total row length so a tail footer breaks forward parsing, and the store hands whole value slices so tail-first access saves at most one read. A footer directory stays a recorded option if per-variable-field offsets are ever measured to be needed on large documents.

Writer shape: lengths needed for frames (`str`/`bytes`/containers/nested struct/`var_len`) are computed by a sizing pass over the in-memory value (or from the value's slices), then the emit pass writes borrowed slices directly; no scratch buffer per container. Decoding is one forward pass; random access is schema arithmetic plus per-cell frame lengths.

### 3. Map is its own type, not an nTLV array

`map<V>` is a distinct type from `list<T>`; a map is string-keyed semantically (insertion order preserved, equality by content) and is never encoded as an array of name-tagged frames. Its wire is a length-delimited payload of entries, and each entry's key carries its own form as a varint (ADR-0012): `0` → inline string (`[len varint][UTF-8]`), `n ≥ 1` → vocabulary id in the active scope. Hot keys cost one id byte; cold keys and overflow keys stay inline strings; one map mixes both. The key grammar is identical in the schema-driven `map<V>` cell and in the generic `Map` value. Scope-less decode accepts maps whose keys are all inline strings and refuses an id key; duplicate keys are checked by resolved name across both forms; vocabulary tables are caller-owned, out of band, ids from 1, never renumbered. There is no `id = 0` array convention and no `(id, type, len, value)` frame list.

### 4. The schema is an acc value; its embedding points are explicit

The schema remains a first-class acc value (`TAG_SCHEMA = 0` plus the compact kind grammar), extended to the kinds in §1: the kind byte space is 0..127 (bit 7 stays the struct-field optional flag), wrapper kinds carry their params (`fixed_bytes(N)`, `vocab<W>`, `quant<P>`, `offset(base)`, `reverse<inner>`, `varint<W>`), compound kinds carry their nested schema, struct carries field count and names. Limits: depth 64, duplicate field names refused, ≤64 optional fields per struct, no recursive schemas (a schema is a finite tree; a schema-vocabulary ref expands to a finite tree; ADR-0007's kind 10 stays).

Allowed embedding points — and only these:

1. **Batch/document header.** A self-describing batch or standalone document is `[schema value][rows or value bytes]` (`TypedRecords`, and a single-document wrapper); schema-vocabulary refs may compress repeated compound schemas, the root stays inline, one schema per batch.
2. **Declared `schema` field kind.** A document field may be declared with the `schema` kind and carry a schema value as data (metadata rows, child-schema registries); the outer schema types that position explicitly.
3. **Out of band (the storage default).** Table metadata (okm meta face / declaration) carries the schema; row bytes carry none.

A `dynamic` generic value still refuses `TAG_SCHEMA = 0` (a schema cannot hide inside an untyped value); a schema cannot contain itself; a schema-vocabulary ref requires the declared scope.

### 5. What acc keeps

The refactor replaces the value type set and the document layout; these existing features remain part of the proposition: schema-as-value with JSON-descriptor conversion and JSON Schema interchange (ADR-0004, 0006); schema-vocabulary refs (ADR-0007); caller-owned vocabularies with scopes and static/append-only tables (ADR-0003) extended per-entry (ADR-0012); tag-free schema-driven cells and the per-struct presence bitmap (ADR-0002); out-of-band schema codecs and the native value tree with JSON/base64 only at the boundary (ADR-0008); the dynamic field/root placements (ADR-0010); ordered maps and transparent bytes; prefix-monotonic varints (ADR-0011); random field access in core (ADR-0009) now backed by schema offsets and head lengths; typed record batches and the legacy `Records` batch; the declared-value layer (`AccWire` derive, `Fields`/`Schema` descriptors, `vocab_json`) used by fluxen — untouched by this refactor; the generic wasm decoder and PyO3 binding; strict validation (depth, non-minimal varints, duplicate names/keys, bounded payloads); the version byte, release discipline and bilingual ADR docs.

### 6. Migration and confirmation points

One breaking landing, `VERSION` 9 → 10: it absorbs PLAN Phase 9/10 (ADR-0012/0013's surviving rules are included above; their remaining layout is replaced). Schema bytes change (new kinds and params, okm types become typed kinds instead of `Bytes` cells), every document layout changes (regions above), every generic value changes (head byte), and every consumer re-goldens: okm v2 (document codec, type mapping, meta schema), fluxen/reflux (currently on v8 — they jump v8 → v10), acc-wasm + Node golden, `bindings/acc-py`. The declared `AccWire` layer does not change.

Points to confirm before implementation:

1. Type list and wrappers: the kinds in §1 (including `f32`, `uuid4`/`uuid7`, `vocab<W>`, `quant<P>`, `offset(base)`, `reverse<T>`, `varint<W>`, `list<T>` as okm's `Vector<T>`), and dropping ZigZag.
2. Big-endian for all fixed-width numbers and floats; dynamic integers widthless minimal big-endian (okm's dynamic wire) rather than prefix varints.
3. Region order `fixed | bitmap | optional fixed | var_len? | variable cells | dynamic`; `var_len` only before a present dynamic region; no tail footer.
4. One `dynamic` field per struct, always last; root `dynamic` has no regions.
5. Schema embedding points exactly as the three in §4 (including the `schema` field kind).
6. Single `VERSION` 10 landing together with the okm/fluxen/reflux/wasm/py cutover.
