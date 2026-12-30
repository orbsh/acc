# The acc wire format — authoritative reference

> **Languages:** English (primary) · [中文](wire-format.zh-CN.md)

**Status:** normative reference for the current format (`VERSION` 11: ADR-0019 adds the closed `enum` kind and renumbers the variable kinds; inside it the ADR-0014 storage-first value model stands; landed in `crates/acc/src`). This is the single place for the byte layout and encoding rules; decisions and their rationale live in [ADR-0014](../adr/0014-storage-first-value-model.md) and the ADRs it absorbs (0012, 0013) and references (0003, 0006, 0007, 0008, 0009, 0011).

## 1. Vocabulary and layers

- **`vint`** — unsigned prefix-monotonic variable-length integer (§2).
- **`variant`** — the self-describing value layer: no schema needed to decode; starts with a head byte carrying type and payload length.
- **`struct`** — a schema-driven record/document: named fields, optional bitmap, ordered regions (§5).
- **`variant` field** — a struct field declared with kind `variant`; an ordinary self-delimiting variable cell holding one variant value.
- **root variant segment** — the open, schema-less half of a struct document (okm's dynamic half): one variant value as a root-level region.
- **`dynamic`** — adjective only ("no static schema at this position"). Encoded as a `variant` without a schema, or as a `struct`/typed `collection` with one.
- **`collection`** — a schema-bearing homogeneous container: `[schema][container kind][data area]`, the only self-describing place a schema embeds (§6).

Two layers share one reader: the **variant layer** (self-delimiting, typed by head bytes) and the **struct/document layer** (typed by a schema, tag-free cells). The caller always knows which one it is reading because it knows whether it has a schema: without a schema the bytes are a `variant`; with a schema (out of band or a collection header) they are laid out by the schema's regions. There is no in-band byte that switches between "struct layout" and "variant"; `TAG_SCHEMA = 0` is the schema value's marker, and type nibble 0 is reserved so a variant can never be mistaken for a schema.

## 2. `vint` — unsigned prefix-monotonic variable integer

Width `w` is 1..=9 bytes. The first byte starts with `w-1` leading one bits followed by a zero terminator for `w ≤ 8`; width 9 is the single byte `0xFF` followed by a full 8-byte big-endian `u64`. The remaining bits of the first byte and the following bytes are the big-endian payload. Width 1 carries 7 bits (`0..127`), each extra byte adds 8 payload bits (`w = 8` carries 56 bits), and width 9 carries all 64 bits. Byte order equals numeric order. Non-minimal widths are refused (`Error::OverlongVarint`).

```text
0                  -> 00
127                -> 7F
128                -> 80 80
1000               -> 83 E8
16383              -> BF FF
2^56 - 1           -> FE FF FF FF FF FF FF FF
u64::MAX           -> FF FF FF FF FF FF FF FF FF
```

Width boundaries: `w = 1` (prefix `0x00`) carries 0..127; `w = 2` (`0x80`) 128..16383; each extra width adds 8 payload bits up to `w = 8` (`0xFE`, max `2^56 - 1`); `w = 9` (`0xFF` + 8-byte BE) carries the rest of `u64`.

### 2.1 Construction

For `v < 2^56`, width `w` is the smallest integer in 1..=8 with `v < 2^((w-1)*8 + (8-w))`; the first byte is `prefix(w) | high payload bits` with `prefix(w) = ((!0xFFFFu16 >> (w-1)) >> 8) as u8`, followed by the remaining `(w-1)` big-endian payload bytes. For `v ≥ 2^56`, width is 9: byte `0xFF` then `v.to_be_bytes()`. Minimal width only; a decoder rejects a width that is not the minimal one for its payload.

### 2.2 ZigZag (variant signed integers only)

`zigzag(i64) = ((i << 1) ^ (i >> 63)) as u64`; inverse: `(z >> 1) as i64 ^ -((z & 1) as i64)`. Used only for `variant` signed integers (`Int`), which are not key material. Fixed-width signed schema fields use two's-complement big-endian and no ZigZag; unsigned space-saving schema fields use `vint<W>` directly; `vint` is never signed.

## 3. Schema value

A schema is a first-class acc value: `TAG_SCHEMA = 0` (one byte `0x00`) followed by the compact schema grammar. A generic variant decoder refuses type nibble 0.

### 3.1 Schema kinds

Kind byte 0..127 (bit 7 is the optional flag only in a struct field's kind byte; elsewhere it must be 0).

| kind | name | payload after the kind byte |
|---|---|---|
| 0 | `null` | none (width 0) |
| 1 | `bool` | none (width 1) |
| 2 | `u8` | none (width 1) |
| 3 | `u16` | none (width 2) |
| 4 | `u32` | none (width 4) |
| 5 | `u64` | none (width 8) |
| 6 | `i8` | none (width 1) |
| 7 | `i16` | none (width 2) |
| 8 | `i32` | none (width 4) |
| 9 | `i64` | none (width 8) |
| 10 | `f32` | none (width 4) |
| 11 | `f64` | none (width 8) |
| 12 | `fixed_bytes(N)` | `N` as vint (1..=usize) |
| 13 | `uuid4` | none (width 16) |
| 14 | `uuid7` | none (width 16) |
| 15 | `vocab<W>` | `W` as vint, one of 1, 2, 4, 8, 16 |
| 16 | `quant<P>` | `P` as vint (decimal places; fixed i64, width 8) |
| 17 | `offset(base)` | `base` as ZigZag vint (logical i64; wire u32 displacement, width 4) |
| 18 | `vint<W>` | `W` as vint, one of 2, 4, 8 (unsigned value range) |
| 19 | `str` | none (variable) |
| 20 | `bytes` | none (variable) |
| 21 | `list<T>` | nested schema `T` |
| 22 | `map<V>` | nested schema `V` (keys are string-semantic; §4) |
| 23 | `struct` | field count vint, struct flags byte, then fields |
| 24 | `enum` | variant count vint, then per variant `[name len vint][UTF-8]` + nested payload schema |
| 25 | `variant` | none |
| 26 | `ref` | schema-vocabulary id as vint (ADR-0007) |

**Fixed-width kinds** are 0..17 (width 0 for null; `vocab<W>` width W; `quant` width 8; `offset` width 4; uuid 16; fixed_bytes N). **Variable kinds** are 18..26 (`vint`, `str`, `bytes`, `list`, `map`, `struct`, `enum`, `variant`, `ref` expanding to a schema whose width class applies).

**`struct` payload:** `field_count` (vint), `struct_flags` (one byte: bit 0 = this schema allows a root variant segment; bit 1 = this schema declares a children block; bits 2..7 must be 0), then, when bit 1 is set, the children boundary key (`[len vint][UTF-8]`, non-empty), then `field_count` fields. A children block's item schema is this struct itself (self-recursive nodes, ADR-0020): the child documents sit in a dedicated region and no nested schema is written twice. One field = name (`[len vint][UTF-8]`), kind byte (`optional_bit 0x80 | kind id`), then that kind's parameters/nested schema. Limits: depth 64 (`MAX_DEPTH`), duplicate field names refused, at most 64 optional fields per struct, every width/parameter valid. A struct needs at least one declared field unless it declares a children block; a schema-less root is `variant` (a struct with no declared fields is refused). A declared field name equal to the children key is refused.

**`enum` (24) payload:** `variant_count` vint (`1..=65536`), then per variant a non-empty unique name (`[len vint][UTF-8]`) followed by its nested payload schema. A unit variant is the `null` schema (width 0, no payload bytes); a newtype variant is the payload type's schema; a named-field or tuple variant is a `struct` schema. Names live in the schema only; the wire identifies the variant by its index. The enum tag width is derived from the count: 1 byte for count <= 256, 2 bytes big-endian for 257..=65536. The 64-depth limit applies to the variant subtrees.

**`enum` cell:** `[tag][chosen variant's payload cell]`. The payload cell follows the chosen variant's schema cell rule (fixed-width payload = its raw bytes, variable payload = its self-delimiting cell). A unit variant is the tag alone. A tag >= count is an error. A root document whose schema is `enum` is the enum cell bytes only: no flags byte, no presence bitmap, no regions. As a struct field, `enum` is variable-width (required = variable cell, no bitmap bit; optional = one presence-bitmap bit, absent = zero bytes).

**`ref` (26):** vint id into the caller-declared schema vocabulary (`SchemaVocabs`, ids from 1, out of band). The encoder writes the root inline and may replace nested compound nodes with refs; the decoder resolves refs anywhere including a root ref and requires the declared scope; a ref expands to a finite tree; recursion is not expressible.

## 4. Map and array

Map is its own kind; it is not an array of name-tagged frames. Key grammar is identical in the variant layer and in a schema-driven `map<V>` cell:

```text
key   = 00 [len vint][UTF-8 bytes]        inline string (0 is not a valid vocabulary id)
      | n vint (n >= 1)                   vocabulary id in the active map-key scope
```

A map keeps insertion order; two keys that resolve to the same name are a duplicate (error), including one inline and one id form. Without a map-key scope, only inline keys decode; an id key is an error; a scope's unknown id is an error. The codec never interns; tables are caller-owned and out of band; ids start at 1 and are never renumbered.

**Variant array / map** (§7): the head byte's type nibble is `Array` or `Map`; payload is the concatenation of variant values (array) or of `[key][variant value]` entries (map). There is no element/key count; the payload length bounds the walk.

**Schema-driven cells:**

```text
list<T> cell = [payload_len vint][element cells...]
map<V>  cell = [payload_len vint][ [key][value cell per V] ... ]
```

No count. Fixed-width elements of `list<T>` are packed raw with no per-element frame; payload_len must be an exact multiple of the element width. Variable-width elements follow their own cell rule (`str` = `[len vint][UTF-8]`, nested `struct` = `[payload_len vint][document]`, `variant` = its head, etc.). Map values follow the cell rule for `V`; map keys use the key grammar above (vocabulary ids allowed, per entry, mixed with inline strings). Decoding walks until the payload is consumed exactly; trailing partial entry/element is an error.

## 5. `struct` document layout

A struct-rooted document (a storage row, or a nested struct) is one byte string of ordered regions; no second slot or segment, no stored offsets, no tail directory:

Why the layout is this and not per-field tags, reserved slots, a stored bitmap size, or stored region offsets: [layout-rationale.md](layout-rationale.md).

```text
[fixed section]          required fixed-width fields, declaration order, raw bytes
[flags byte]             present iff the schema has declared fields and is flexible
                           bit 0  any optional field is present -> presence bitmap follows
                           bit 1  variable section is non-empty
                           bit 2  root variant segment is present
                           bit 3  children block is present (non-empty)
                           bits 4..7 must be 0
[presence bitmap]        ceil(optional_fields / 8) bytes, LSB first; only when bit 0 is set
[optional fixed]         present optional fixed-width fields, declaration order, raw bytes
[root variant segment]   one variant value iff bit 2 is set
[variable cells]         present variable-width fields, declaration order, each self-delimiting
[children block]         iff bit 3 is set: [payload_len vint][child documents...], each child is
                         a document of this same schema (ADR-0020)
```

Rules:

- **Degenerate layouts.** Fixed section may be empty (the next present region starts at byte 0). A struct with only required fixed-width fields is just the fixed section: no flags byte, no bitmap. A root schema of `variant` (a table with no declared fields) is the bytes of one variant value: no flags, no bitmap, no regions. The flags byte exists only when the schema has declared fields and is flexible (an optional field, a variable-width field, an open root half, or a children block). The root open half is allowed only when the struct schema's bit 0 is set; flags bit 2 must be 0 otherwise. A children block is allowed only when the struct schema's bit 1 is set; flags bit 3 must be 0 otherwise, and bit 3 set with an empty children region is an error.
- **Fixed section and optional fixed.** Fixed-field offsets are schema constants: cumulative widths of required fixed fields from byte 0. Optional fixed fields are packed over the present ones in declaration order; their offsets come from the presence bitmap plus schema widths. Absent optionals add zero bytes. Optional fields of every class (fixed, variable, `variant`) share one bitmap, in declaration order, LSB first.
- **Root variant segment.** Holds the open half of a struct document. It sits before the variable cells by default: its offset is schema+bitmap arithmetic (fixed widths + present optional fixed widths), so the open half is reached with no header reads and skipped by its own head length. Putting it after the variable cells is the recorded alternative (no length is needed either way because variable cells self-delimit, but each open-half access then walks the variable frame headers). The native `acc::Value` API represents the open half as a variant map of the undeclared fields; a decoded root variant of `Null` means an empty open half.
- **Children block vs an ordinary field (anonymous nesting, ADR-0020).** The children region is not a field: it has no field cell, no presence-bitmap bit and no name on the wire — one node owns exactly one ordered child list of its own schema, so the list is anonymous and recursively typed. Edges in a graph have no such form: an edge is a fixed-shape record (`in`, `out`, `body`, …) whose endpoint ids are ordinary declared fields, and schema-driven cells are positional without per-row field names, so an edge is a plain struct. A node's adjacency is an ordinary declared list field, not a children block.
- **Variable cells.** For each variable-width declared field in declaration order that is required or present (bitmap bit), the cell's bytes:

| declared kind | cell bytes |
|---|---|
| `str` | `[len vint][UTF-8]` |
| `bytes` | `[len vint][raw]` |
| `vint<W>` | the vint bytes alone (self-delimiting; no extra frame) |
| `list<T>` | `[payload_len vint][element cells...]` |
| `map<V>` | `[payload_len vint][entries...]` |
| `struct` (nested) | `[payload_len vint][nested document]` |
| `variant` | one variant value (its head carries the payload length; no outer frame) |

- There is no section length anywhere. Existence comes from the flags byte; extents from schema constants + bitmap (optional fixed), the variant head length (root variant), and the document/frame end plus each cell's own framing (variable cells). A variable cell whose type is self-delimiting by its own rule (str/bytes/vint/variant) carries no extra length; containers and nested structs carry a leading `payload_len vint` so a whole cell is skippable in O(1).
- Bounds and depth: `MAX_DEPTH = 64` on both writers and readers (struct/list/map/variant nesting); a nested cell's payload must be consumed exactly; a document's trailing bytes after its last present cell are an error.

## 6. Variant layer

```text
variant = [head byte] [payload; exactly head's length bytes]
head    = (payload_len << 4) | type      type in bits 3..0, payload_len 0..14 in bits 7..4
        | 0xF0 | type, then vint payload_len   when payload_len >= 15 (escape)
```

Type nibble 0 is reserved for the schema value (`0x00` starts a schema, never a variant). The remaining payload length is exact: the payload is bounded to that many bytes and must be consumed exactly by the type's decoder.

| type | name | payload |
|---|---|---|
| 1 | `UInt` | unsigned integer as vint |
| 2 | `Int` | signed integer as ZigZag vint |
| 3 | `F64` | 8 bytes IEEE 754 big-endian |
| 4 | `Bool` | 1 byte, 0 or 1 |
| 5 | `Null` | 0 bytes |
| 6 | `Str` | UTF-8 bytes (length is the head's payload length; no inner length) |
| 7 | `Bytes` | raw bytes |
| 8 | `Array` | concatenated variant values; no count |
| 9 | `Map` | `[key][variant value]` entries; no count; §4 key grammar |
| 10..15 | free | refused as unknown type by whole-value decode; skipped by length by partial accessors |

Rules: payload length must match the type (F64 = 8, Bool = 1, Null = 0, UInt/Int = the exact vint bytes consumed); a type's own validation applies (UTF-8 for Str, minimal vint for integers, duplicate resolved names for Map); containers are decoded until their payload is consumed exactly; `MAX_DEPTH = 64`. Every variant value is skippable from its head alone: read the head, resolve the length (nibble or escape vint), advance past the payload. Every variant is self-describing; a `variant` field inside a struct and the root variant segment use exactly these bytes.

The variant layer carries the okm value model's widthless shapes: `U8/U16/U32/U64` values widen to `UInt` (okm's widening rule), `I64` is `Int`, plus `F64`, `Str`, `Bytes`, `Bool`, `Null`, `Array`, `Map`. Fixed widths belong to schema cells, not to variant values.

## 7. Collections and schema embedding

A schema can embed self-describingly only at collection scope:

```text
typed collection = [schema value: 00 + schema grammar (inline or kind 26 ref)]
                   [container kind byte: 0x01 array | 0x02 map]
                   [data area]
```

`array` data area is the `list<schema>` cell encoding of the elements (`[payload_len vint][element cells...]`); `map` data area is the `map<schema>` cell encoding of the keyed entries (keys per §4, values by the schema). One schema governs every element; `TypedRecords` is the array case over a `struct` schema (one document per row). The caller supplies the vocabulary scopes (map-key scope, and the schema-vocabulary scope if the header is a `ref`) out of band; the wire carries neither table nor scope id.

The Rust API exposes the array case as `TypedRecords { schema: Spec, rows }` (rows are `acc::Value` maps keyed by field name, one value per column; `Spec::structure` or `Spec::from_value` builds the schema); the `map` container is currently wire grammar only. `Records` is the schema-less variant-layer alternative. Storage documents normally carry **no schema**: the table metadata holds it (okm meta face / declaration) and the row is a struct document (§5). A `schema` field kind does not exist; a schema cannot appear inside a variant value (type 0 is refused), has no named definitions, and a schema-vocabulary ref requires its declared scope; the one recursion is a struct's children block, whose child documents use the same struct schema (ADR-0020).

## 8. Vocabulary rules

- Two separate scoped registries, both caller-owned and out of band: the map-key vocabulary (`Vocab` / `Vocabs`, scope `VocabId`) and the schema vocabulary (`SchemaVocab` / `SchemaVocabs`). Key names and schema ids live in different namespaces and never collide.
- Ids start at 1; 0 is never a valid id (in a map key it is the inline-string escape). Ids never change once assigned. A static table fixes ids as position + 1; an append-only table adds ids in first-write order. The codec never allocates or interns: encoding takes the scope's table read-only; the caller allocates.
- Scope pairing is the caller's contract: id-keyed bytes under a different scope resolve to different names and the codec cannot detect it. A missing scope only forbids id forms (inline keys and inline-string maps still decode); an unknown scope is an error at the entry point. Nested maps and lists inside a variant value share the scope.
- `vocab<W>` is a fixed-width schema kind: W bytes unsigned big-endian id into that field's data vocabulary (caller-owned); the table is never on the wire.

## 9. Limits and refusals

`MAX_DEPTH = 64` (schema tree, struct/list/map/variant nesting, ref expansion); at most 64 optional fields per struct; an enum has 1..=65536 non-empty unique variant names; duplicate struct field names, duplicate resolved map keys, duplicate schema-vocabulary entries refused; non-minimal vints refused; payload lengths must be consumed exactly (trailing bytes refused); unknown variant types refused by whole-value decode (skippable by partial accessors); unknown vocab ids, id 0 in a map key, missing scope for id forms, unsupported wrapper parameters (bad vocab width, unknown `vint<W>` width), trailing bytes in a framed payload, and nesting past the cap are all errors.

## 10. Worked bytes

`vint`: `0 -> 00`, `127 -> 7F`, `128 -> 80 80`, `1000 -> 83 E8`, `u64::MAX -> FF FF FF FF FF FF FF FF FF`.

Schema for `struct { a: u32 (required), b?: str }` with open root half:

```text
00        TAG_SCHEMA
17        struct (kind 23)
02        two fields
01        struct flags: bit 0 = open root half allowed
01 61     field a: len 1, "a"
04        kind u32 (4)
01 62     field b: len 1, "b"
93        kind str (19) | optional bit 0x80
```

Document for `a = 1`, `b = "x"`, open half = variant `Null`:

```text
00 00 00 01   fixed section: u32 BE 1
07            flags: bit0 optional present, bit1 variable non-empty, bit2 root variant present
01            presence bitmap: b present
              (no optional fixed fields)
05            root variant: head len 0, type Null (5) -> 0x05
01 78         variable cell b: len 1 + "x"
```

Same document with `b` absent and the open half absent:

```text
00 00 00 01   fixed section
00            flags: bit0/bit1/bit2 all clear
              (no bitmap, no root variant, no variable cells)
```

Typed `list<u32>` cell for `[1, 2]`: `08 00 00 00 01 00 00 00 02` (`payload_len` 8, two packed u32).

Typed `map<u32>` cell with inline key `"k"` → `1`: `07 00 01 6B 00 00 00 01` (`payload_len` 7; key `0x00`, len 1, `k`; value cell u32 1).

Variant map `{"a": 1}`: `59 00 01 61 12 02` — head `0x59` = payload_len 5, type `Map` (9); key inline (`00`, len 1, `a`); value `Int` 1 = head `0x12` (len 1, type 2) + ZigZag vint `0x02`.
