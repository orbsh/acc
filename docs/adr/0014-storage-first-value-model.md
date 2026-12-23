# 0014 — Storage-first value model: okm's value layer moves into acc

> **Languages:** English (primary) · [中文](0014-storage-first-value-model.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed in `crates/acc/src` as wire `VERSION` 10: schema kinds 0..25, struct document regions, the variant head byte with head-length skip, per-entry map keys resolved read-only against caller vocabularies, typed collections (`TypedRecords` is the array case), and the v10 wrappers; tests in `crates/acc/tests/` (`wire_v10.rs` pins the reference bytes). Byte-level normative reference: [docs/internals/wire-format.md](../internals/wire-format.md). Terminology: `varint` → **`vint`**; the self-describing value type `dynamic` → **`variant`**; `dynamic` remains only as an adjective ("no static schema at this position"). The okm document/ADR move (§5) and downstream cutovers remain tracked in PLAN Phase 11.

## Context and ownership

acc is okm's value format. okm keeps keys, organization (slots, faces, dictionaries, indexes/reduces/path), queries and algorithms; **the value side moves out of okm into acc**: value types, schema, wrappers, variants, vocabularies, document/collection layouts and their codecs. okm-value's value vocabulary (`Variant`, `Dict`, wrappers, dynamic-segment codec) and okm's encoding documents/ADRs move to acc; okm stays a consumer of value bytes and keeps only what is coupled to its key space.

The current acc grew serialization-first (generic values with per-cell tags, schema cells as opaque `Spec::Bytes` interpreted by an okm-side codec, a narrow schema vocabulary). Storage needs okm's value vocabulary directly: fixed-width fields at schema offsets (zero copy), optional fields without sentinels, mixed declared + open documents in one byte string, random access by schema offset and length skip, compact small rows. Serialization and generic values are supported surfaces over the same types, not the design driver.

## Decision

### 0. Terminology

| term | meaning |
|---|---|
| `vint` | unsigned prefix-monotonic variable-length integer (was `varint`, ADR-0011). Renamed so it does not collide with `variant`. |
| `variant` | the self-describing, schema-less value layer (was `Dynamic` / generic value): type tags + payload, readable with no schema. Same word as Parquet/Snowflake VARIANT. |
| `struct` | a schema-driven record/document (named fields, optional bitmap, regions below). A dynamic position with a schema supplied is a struct. |
| `dynamic` | an adjective only: "no static schema at this position"; encoded as a `variant` when no schema is supplied, or as a `struct` / typed `collection` when one is. Not a type kind, not a tag. |
| `collection` | a schema-bearing homogeneous container: schema (or schema-vocab ref) + container kind (`array` / `map`) + data area. The only self-describing place a schema embeds. |

### 1. Types: okm's vocabulary as acc's schema kinds

Fixed-width kinds (width is a schema constant; cell is raw bytes, no tag, no length):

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
| `null` | 0 | nothing stored |

Variable-width kinds:

| kind | notes |
|---|---|
| `str` | UTF-8, length-delimited |
| `bytes` | raw bytes, length-delimited |
| `vint<u16\|u32\|u64>` | unsigned prefix-monotonic variable integer; order-preserving; self-delimiting |
| `list<T>` | homogeneous typed list (okm `Vector<T>` is this kind; fixed-width elements pack with no per-element frames) |
| `map<V>` | string-semantic keys with per-entry key form (§3); not a list convention |
| `struct { fields }` | named fields, optional bitmap, recursive document layout (§2) |
| `variant` | self-describing value: usable as a field, a list/map element, or the root open half |

Coverage: okm-value `Variant`'s `U8` `U16` `U32` `U64` `I64` `F64` `Str` `Bytes` `Bool` `Null` `Array` `Map` map to the fixed integer kinds, `f64`, `str`, `bytes`, `bool`, `null`, `list<variant>`, `map<variant>` (or typed `list<T>`/`map<V>` when a schema is known); wrappers land as `vocab<W>`, `vint<W>`, `quant<P>`, `offset(base)`, `uuid4`/`uuid7`, `fixed_bytes(N)`, and `Vector<T>` becomes `list<T>`. Consumer-only wrappers (`Secret`, `Ref`/`Refs` key embedding) stay consumer semantics over fixed bytes / declared relations. Order transforms (`Reverse<T>`, sign-flip key prefixes) are key-layer concerns: they stay in okm with key encoding, not in acc's value schema (acc values are not compared by byte order).

**Signed numbers, ZigZag, vint.** A vint is an unsigned variable-length encoding (prefix-monotonic: byte order = numeric order), so a signed value rides one only after a signed→unsigned mapping. There are three ways and they differ in what they trade: **ZigZag** (`i -> (i << 1) ^ (i >> 63)`) makes small magnitudes of both signs stay one byte and is branchless, but destroys numeric order — right for `variant` values (not key material), wrong for ordered bytes; **sign-flip** (`i -> (i as uN) ^ sign_bit`) keeps signed byte order but maps every negative to the top of the range, so -1 becomes a nine-byte vint — order without compactness; **fixed-width two's complement** is what ordered schema fields already have from their width, no mapping at all. Decision: fixed-width signed schema fields are two's-complement big-endian with no ZigZag (order comes from width and, for keys, the caller's key transform); unsigned space-saving fields use `vint<uT>`; signed values in a known window use `offset(base)` or a fixed width; there is no signed vint field type. The `variant` layer carries integers as **vint**: unsigned as-is, signed ZigZag-mapped over vint — the only ZigZag use, confirmed (variant values are not key material).

Endianness is big-endian for every fixed-width number (okm's wire); old acc f64 little-endian goes away.

### 2. One document layout, regions inside one value

A struct-rooted document (a storage row, or a nested struct) is one byte string of ordered regions — no second slot or segment, no stored offsets, no tail directory:

```text
[fixed section]        required fixed-width fields, declaration order, raw bytes
[flags byte]           present iff the schema is flexible (optional fields, variable fields, or an open root variant half):
                         bit 0  any optional field is present -> presence bitmap follows
                         bit 1  variable section is non-empty
                         bit 2  root variant segment is present
                         bits 3..7 reserved (must be 0)
[presence bitmap]      ceil(optional_fields / 8) bytes, LSB first; only when bit 0 is set (else every optional is absent)
[optional fixed]       present optional fixed-width fields, declaration order, raw bytes
[root variant segment] one variant value iff bit 2 is set (its head carries the payload length); the open half of an okm row
[variable cells]       present variable-width fields, declaration order; each self-delimiting by its schema kind
```

- Fixed fields start at byte 0; each offset is a schema constant. Optional fixed fields are packed over the present ones in declaration order; offsets come from the bitmap plus schema widths (≤64 optional fields, bounded arithmetic). Absent optionals add zero bytes. A schema with no optional, variable, or open-root field has no flags byte and no bitmap.
- **Every region is optional; the layout degrades to the schema.** A struct with only fixed fields is just the fixed section (no flags byte). A struct with only a root open half and no declared fields is not wrapped in flags/regions at all — it normalizes to a root `variant` schema and its document is one `variant` value, JSON-shaped. The flags byte exists only when the schema has declared struct fields and is flexible; when present, bit 0 controls whether the bitmap exists and bits 1–2 say whether the later regions exist. An empty fixed section simply means the next region starts at byte 0.
- **The framing discriminator is the schema, not a head byte.** The caller always knows which it holds: without a schema the bytes are a `variant` and start with the variant head byte; with a schema (out of band or a collection header) they are laid out by the schema's regions, and the flags byte only refines which schema-allowed regions this document actually carries. No in-band byte decides "fixed vs flags vs variant"; a document cannot be misread as a variant because a variant is read without a schema, and an in-band schema copy exists only as the collection header / schema value.
- **Order inside the optional half.** Fixed-width optionals sit in their own region ahead of the root variant and the variable cells; variable-width and `variant`-typed optionals are present frames inside the later regions, gated by the same bitmap in declaration order. So the optional half is fixed-first, variable-after, exactly like the required fields.
- Composites (`list`, `map`, nested `struct`) are variable cells even if all leaves are fixed; a nested struct encodes its own document layout inside its frame. (A statically sized composite may be promoted to the fixed section later if measurement asks.)
- Variable cells are tag-free and self-delimiting: `str` = `[len vint][UTF-8]`; `bytes` = `[len vint][raw]`; `vint<T>` = the vint bytes alone; `list<T>` = `[payload_len vint][element cells...]` (fixed elements packed, variable elements self-delimiting per cell rule, element count derived); `map<V>` = `[payload_len vint][key value cell...]` (no count); nested `struct` = `[payload_len vint][nested document]`; a `variant`-typed field = one variant value whose head carries its length (no extra frame).
- **Fields vs the root open half.** A field may be declared `variant` and is then an ordinary self-delimiting variable cell (any number of them). Independently, a struct schema may declare an open root half (okm's dynamic segment): that one is the root-level `variant` segment above, last among the regions before the variable cells, with its existence in flags bit 2. A root schema of `variant` (a table with no declared fields) encodes that variant alone, with no regions, flags or bitmap.
- **Each region's length? None.** Existence comes from the flags byte; extents come from schema constants + bitmap (optional fixed), the variant head length (root variant), and the document/frame end plus each cell's self-delimitation (variable section). Placing the root variant segment before the variable cells makes it a schema+bitmap offset (no header reads to reach the open half, skipped by its head length); the variable cells sit last, bounded by the document/frame end. Putting the root variant last would also need no section length — the variable cells self-delimit, so a reader walks their frame headers to reach the variant — but it costs one header read per present variable field on every open-half access; the earlier placement is the default (four flagged regions above), and last is the alternative if declared cold fields dominate access.
- The `variant` layer keeps ADR-0013's head byte `[len:4][type:4]`: type nibble = okm's dynamic vocabulary (0 reserved for schema, free nibbles later), payload length 0..14 bytes inline or `15` + escaping vint; payload bounded and consumed exactly; containers (`array`, `map`) are length-delimited payloads of elements / entries with no count; map entries use §3's key grammar; every variant value is skippable from its head. `MAX_DEPTH = 64` on both writers and readers.
- Writer: lengths needed for frames are computed by a sizing pass over the in-memory value, then the emit pass writes borrowed slices directly; no scratch buffer per container. Decoding is one forward pass; random access is schema arithmetic plus each cell's own length.

**Why the layout is this way.** The alternatives weighed against it:

- **Optional fields: presence bitmap over per-field tags and over reserved slots.** The bitmap is `ceil(optional_fields / 8)` bytes — 1 B for up to 8 optionals, 8 B at the 64-optional schema cap — and it is written only when flags bit 0 says some optional is present, so an all-absent row pays one byte. Per-field tags (protobuf-style) cost about one field-number byte per present field since the schema already supplies the type; they beat the bitmap only when the present count is below `ceil(N/8)` (at N = 64, 8 present fields break even, saving bounded at a few bytes a row). The structural loss is heavier: a tagged layout makes a fixed field's offset a walk result instead of a schema constant, so zero-copy, the offset arithmetic behind `field_span` / `decode_field` / in-place writes, and bounded skip all go; and the unknown-field skipping a tag also buys is useless here because an acc struct is schema-strict (unknown fields are errors, nothing is skipped). Reserved slots (every optional keeps its full width, a sentinel marks absence) keep constant offsets and make any fixed field writable in place, but the row pays the full schema width: 60 optional `u64` columns with one present cost 480 B against 1 + 8 bitmap + 8 value, and there is no universal sentinel — `u8` / `u64` use their full range, so absence needs either domain erosion (NaN-boxing style) or a presence map again; sparse rows also stretch across cache lines and cost scan bandwidth to save a bit test and a bounded (≤64) width sum. In-place rewrite is the only case where reserved slots pay; not enough against the sparse blow-up.
- **Bitmap size is derived, not stored.** The optional count is a schema constant, so `ceil(N/8)` is one too; writing the size into flags would store a derived value that must agree with the schema (one more consistency refusal) and break "no stored sizes". Flags bit 0 already carries the adaptation that matters: no present optional means no bitmap bytes at all. Truncating trailing zero bitmap bytes was considered and dropped: it needs a length field and saves at most 7 bytes on an extreme sparse row.
- **Presence bits cover optional fields only.** Required variable cells exist in every document and carry no bit; the bit on an optional variable cell cannot be dropped, because absence differs from a present empty value (`str` `""`, an empty `list` / `map`, a present `variant` `Null` are values; absence is key absence, ADR-0002) and a zero length cannot tell the two apart.
- **The flags byte sits right after the fixed section.** The fixed section's width is a schema constant, so flags, then the bitmap (a schema constant too) and the optional fixed cells start at computed offsets; variable cells are self-delimiting and sit last, bounded by the document/frame end, so "sum variable lengths to find flags" never arises. Per-region offsets in flags were considered and rejected: every region start is already derivable (constants + bitmap, variant head length), a stored offset costs a varint per region per row, the writer must backfill it, any length-changing edit invalidates the later ones (breaking in-place write and `replace_field`), decoding adds a consistency check, and it does not remove the frame walk needed to reach one specific variable cell.

### 3. Map is its own type, not an nTLV array

`map<V>` is distinct from `list<T>`; keys are semantically strings (insertion order preserved, equality by content); never encoded as an array of name-tagged frames. A length-delimited payload of entries; each entry's key is a vint with its own form (ADR-0012): `0` → inline string (`[len vint][UTF-8]`), `n ≥ 1` → vocabulary id in the active scope (ids from 1, caller-owned, out of band, never renumbered). Hot keys cost one id byte; cold and overflow keys stay inline; one map mixes both. The same key grammar serves schema-driven `map<V>` cells and variant `Map` values. Scope-less decode accepts all-inline maps and refuses id keys; duplicate keys are checked by resolved name across both forms; there is no `id = 0` array convention and no `(id, type, len, value)` frame list.

### 4. The schema is an acc value; embedding is collection-scoped

The schema stays a first-class acc value (`TAG_SCHEMA = 0` plus the compact kind grammar), extended to §1's kinds: kind byte space 0..127 (bit 7 stays the struct-field optional flag), wrapper kinds carry params (`fixed_bytes(N)`, `vocab<W>`, `quant<P>`, `offset(base)`, `vint<W>`), compound kinds carry nested schemas, struct carries field count and names. Limits: depth 64, duplicate field names refused, ≤64 optional fields per struct, no recursive schemas (a schema is a finite tree; a schema-vocabulary ref expands to one; schema-vocabulary refs stay (ADR-0007), kind 25 in this numbering).

A schema that describes a single value inside itself is pointless — a `variant` is cheaper — so embedding is at **collection** scope and only there:

1. **Typed collection** (self-describing, schema-bearing): header = `[schema value | schema-vocabulary ref]`, then container kind (`array` or `map`), then the data area — elements (array) or keyed entries (map) encoded by the schema's cell rules. One schema governs every element; a `TypedRecords` batch is the `array` case (schema + rows); the `map` case carries keyed values under one schema.
2. **Out of band** (the storage default): table metadata (okm meta face / declaration) carries the schema; row bytes are structs with no schema bytes.

There is no `schema` field kind; a schema cannot hide inside a `variant` (variant layer refuses type 0), cannot contain itself, and a schema-vocab ref needs its declared scope.

### 5. What acc keeps, and what stays in okm

acc owns and keeps: schema-as-value with JSON-descriptor/JSON Schema interchange; schema-vocabulary refs; caller-owned vocabularies (scopes, static/append-only, per-entry key form); tag-free schema-driven cells and presence bitmap; typed collections/batches and `Records`; variant layer with head-length skip; out-of-band schema codec and native value tree (JSON/base64 only at the boundary); ordered maps, transparent bytes; prefix-monotonic vint; random field access in core; strict validation; declared-value layer (`AccWire` derive, `Fields`/`Schema`/`vocab_json`, used by fluxen); wasm decoder and PyO3 binding; version byte and release discipline.

okm keeps: keys and key layout (segments/faces/slots), namespace and field-name dictionaries and their storage faces, declaration/plan machinery, indexes/reduces/path indexes, queries and algorithms. On value bytes okm is only a consumer; okm-value types are replaced by acc types.

**Documents and ADRs to move from okm to acc** on landing (with `.zh-CN.md` twins): okm ADR-0004 (value side and wrappers), ADR-0012 (object model / dynamic segment — the field-name vocabulary *faces* stay okm; split or move with an okm pointer), ADR-0018 (storage values are native), ADR-0032 (Vocab<N> categorical values — value-encoding part), ADR-0057 (dynamic segment block table), ADR-0060 (entry header byte and codec crate), ADR-0092 (declared payload typed column), ADR-0093 (value encoding v2 merged acc document); `docs/internals/dynamic-segment.md` (retired stub), the value-encoding sections of `MODELING.md`, and the module docs of `okm-value` (`value.rs`, `segment.rs`, `varint.rs`, wrappers). Key/face/query ADRs stay in okm. okm-value's value vocabulary becomes acc code (okm-value re-exports acc or dissolves into okm's consumption layer) — recorded against this ADR.

### 6. Migration and confirmation points

One breaking landing, `VERSION` 9 → 10: absorbs PLAN Phase 9/10 (ADR-0012/0013's surviving rules included above); the terminology changes (`varint` → `vint`, `Dynamic` → `variant`, `collection`) land in code and docs in the same commit series. Schema bytes change (new kinds/params, okm types as typed kinds instead of `Bytes`), document layout changes (regions above), variant values change (head byte, vint integers, per-entry map keys). The acc crate implementation landed with tests (`crates/acc/tests/wire_v10.rs`); downstream re-golden (okm v2, fluxen/reflux, acc-wasm + Node golden, `bindings/acc-py`) remains tracked in PLAN Phase 11. The `AccWire` declared layer is untouched.

Decisions as landed:

1. Terminology: `vint`, `variant`, `struct`, `collection`; `dynamic` as adjective only.
2. Types/wrappers in §1 and big-endian everywhere; `variant` integer = vint, signed variant = ZigZag over vint (fixed-width signed fields stay two's-complement BE with no ZigZag).
3. Document layout: `fixed | flags byte | bitmap? | optional fixed | root variant segment | variable cells`; no per-region lengths, no `var_len`, no tail directory; root variant before variable cells by default (last is the measured alternative); flags bits optional/variable/variant-present with the flags byte only for declared-field, flexible schemas; framing is chosen by "schema supplied or not", not by a head byte.
4. Field-level `variant` fields are ordinary self-delimiting variable cells; the open half is additionally a root-level variant segment; one open half per struct.
5. Schema embedding only via typed collection (`[schema|ref][array|map][data area]`) and out of band; no `schema` field kind.
6. Single `VERSION` 10 landing done in acc; the okm move list (§5) and downstream cutovers remain tracked in PLAN Phase 11.
