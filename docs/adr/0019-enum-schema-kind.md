# 0019 — A closed `enum` schema kind and a tidy kind numbering

> **Languages:** English (primary) · [中文](0019-enum-schema-kind.zh-CN.md)

**Status:** Accepted (2026-12-28) — landed: `Spec::Enum`, kind 24 (variant 25, ref 26), `VERSION` 11, tag/cell codec, descriptor/JSON text, `AccTyped` enum derive, `crates/acc/tests/enum_kind.rs`, `acc-wasm` rebuilt (`v0.11.0`).
**Date:** 2026-12-28

## Context

The v10 schema kinds 0..25 have no closed tagged union. `variant` (kind 24) is a self-describing value (`acc::Value`): every value carries a type nibble and a payload length, and the schema has no variant table. The open-root variant segment of `struct` (`Spec::Struct { open: true }`) is an open extras map, not a closed variant set. Closed enums exist only in the declared `AccWire` layer (`crates/acc_derive/src/wire.rs`: one `u8` variant index, or `#[acc(packed)]` bit-packed tags for newtype-over-`Fields` variants), whose schema is out of band and which has none of the v10 document layout (fixed section, presence bitmap, random access).

Schema-driven documents (`AccTyped`, `Spec` + `encode_value_with_spec`) therefore cannot declare an enum field. `AccTyped` refuses enums (`Data::Struct` only), and a field type without a `TypedCell` impl does not compile; the workarounds are to store an `acc::Value` (a `variant` cell: per-value type head and length, no closed variant table) or a hand-written `TypedCell` whose schema says `bytes`/`variant` and hides a private tag byte.

A typed document needs a closed variant kind: a schema-declared variant table, a variant tag under the schema's control, and the same document layout rules as every other kind, with zero cost when no enum is present. The user ruled on 2026-12-28: add an `enum` schema kind, renumber the existing kind IDs to keep the table tidy rather than appending the new kind at the end for v10 compatibility, and keep the non-enum case byte-for-byte free of overhead.

## Decision

1. **New kind `enum` at id 24; variable kinds renumbered.** Fixed-width kinds stay 0..17 (`null` 0 … `offset` 17). Variable kinds become 18 `vint`, 19 `str`, 20 `bytes`, 21 `list`, 22 `map`, 23 `struct`, 24 `enum`, 25 `variant`, 26 `ref`. `variant` moves 24 → 25 and `ref` moves 25 → 26; the enum kind sits with the structural kinds instead of at the tail. Wire `VERSION` goes 10 → 11; there is no compatibility shim, v10 frames are rejected by the version byte and the renumbered IDs.

2. **`Spec::Enum { variants: Vec<EnumVariant> }`, `EnumVariant { name: String, ty: Spec }`.** 1..=65536 variants; variant names are non-empty and unique; each variant's payload is any `Spec` — a unit variant is `Spec::Null` (width 0, no payload bytes), a newtype variant is the payload type's schema, a named-field or tuple variant is `Spec::Struct` (named fields keep their names; tuple fields use `f0`, `f1`, …). Variant names live in the schema only; the wire identifies a variant by index. The 64-depth schema limit applies to the variant subtrees.

3. **Schema grammar for kind 24:** `variant_count` vint (1..=65536), then per variant `[name len vint][UTF-8]` followed by the nested payload schema. The tag width is derived from the count: 1 byte for count ≤ 256, 2 bytes big-endian for count 257..=65536. Tags are fixed-width big-endian unsigned integers (the fixed-kind rule); no `Options` knob changes them; a tag ≥ count is an error.

4. **Value cell:** `[tag][chosen variant's payload cell]`. The payload cell follows the chosen variant's schema cell rule: a fixed-width payload writes its raw bytes after the tag, a variable payload writes its self-delimiting cell (e.g. nested `struct` = `[payload_len][document]`, `str` = length + UTF-8, `vint` as-is). No extra length wraps the enum cell; the tag selects the payload schema and the payload cell is self-delimiting or fixed width. A unit variant (`Spec::Null`) is the tag alone.

5. **Placement and zero cost.** `enum` is a variable-width kind. A root document whose schema is `enum` is the degenerate layout: the enum cell bytes only, no flags byte, no presence bitmap, no regions. As a struct field: a required enum goes in variable cells (the struct becomes flexible, so its flags byte appears with bit 1 set when the variable section is non-empty; it has no presence-bitmap bit), and an optional enum occupies one bit of the shared presence bitmap, present = enum cell and absent = zero bytes. A struct with no enum field keeps the v10 layout and bytes exactly (no tag, no reserved bit, no flags/bitmap change); the only global difference is the frame's `VERSION` byte 10 → 11.

6. **Surfaces.** `Spec::to_value` / `from_value` spell the enum descriptor `{"enum": [{"name": "...", "type": <descriptor>}, ...]}`; empty, duplicate-name and malformed entries are refused. `to_json_schema` refuses `Spec::Enum` (the accepted JSON Schema subset has no closed tagged union; `from_json_schema` keeps refusing `oneOf`/`enum`/`const`). Direct JSON text spells an enum as one object with exactly the variant name as its key and the payload as its value (`{"Name": <payload>}`, unit `{"Name": null}`); unknown, duplicate and extra keys are refused.

7. **`AccTyped` derive supports enums.** The derive accepts `Data::Enum` and generates `TypedCell` and `TypedDocument` for the enum (the root document is the enum cell bytes); unit, newtype, named-field and tuple variants map as in decision 2 (tuple fields become `Spec::Struct` fields `f0`, `f1`, …; enum variant fields cannot be `Option<T>`, wrap the enum field instead). Generics stay unsupported; `#[acc(open)]` on an enum is a compile error; `Option<E>` fields follow the ordinary optional rule. Type mapping for fields resolves an enum type through its `TypedCell::typed_spec` (`Spec::Enum`). `Options` does not affect enum tags.

8. **`AccWire` is unchanged.** Its declared-layer enum encoding (one `u8` variant index, `#[acc(packed)]` bit-packed tags) stays as is; the new kind is the schema-driven counterpart and serves `Spec`/`AccTyped` documents.

## Why not

- **Append `enum` at kind 26 and keep the v10 numbering.** The kind table would keep enum away from its structural neighbours and leave the number permanent; pre-1.0 wire `VERSION` is the compatibility boundary, not the kind index. The user asked for a tidy renumbering and explicitly not an append for old-version compatibility.
- **Bit-packed tags (`ceil(log2(n))` bits like `#[acc(packed)]`).** The v10 document layout is byte-aligned (fixed offsets are cumulative widths, variable cells are byte-aligned self-delimiting cells); bit offsets would change every offset computation and cell framing. Minimal whole-byte tags give the same count-based sizing without bit-level state.
- **Use `variant` (kind 25) with a closed `Spec` for enum fields.** A `variant` cell is self-describing: every value carries a type nibble and length, and the schema has no variant table; a wrong variant does not fail schema validation. That was the workaround this ADR replaces.
- **Tag width as an `Options` knob.** The schema records the layout; the tag width derived from the variant count is deterministic and shared by both ends, while an options knob would create two possible layouts for one schema.
- **Spell unit variants with an optional payload.** `Spec::Null` already writes zero bytes; a unit variant is the tag alone with no extra presence byte.
- **Identify variants by name on the wire.** Names stay in the schema header; the wire is the index (compact, canonical, no duplicate-name ambiguity per value).

## Consequences

- `VERSION` moves 10 → 11, and the kind renumbering rejects every v10 frame. `crates/acc/tests/wire_v10.rs`, `acc-wasm` and the downstream repositories (okm, fluxen, reflux, prism, effector, bindings) must move in the same wave per the cross-repo cutover checklist; the release is `v0.11.0` (minor follows wire `VERSION`).
- `docs/internals/wire-format.md`, `docs/schema-descriptor.md`, README and the module docs get the kind 24 row, the new tag/cell rules, and the JSON spellings.
- `AccTyped` gains enum support; non-enum types keep their generated code and bytes (besides the frame version byte).
- `Spec::to_json_schema` returns an error for `Spec::Enum`; the JSON Schema import refusal list stays unchanged.
