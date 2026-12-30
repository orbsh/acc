# 0020 — A struct's children block: self-recursive nodes without a field name

**Status:** Accepted (2026-12-30) — landed: `Spec::Struct { children: Option<String> }`, wire `VERSION` 12, document flags bit 3 and trailing children region, descriptor and JSON text boundary key (default `children`), `crates/acc/tests/children.rs` (`v0.12.0`).
**Date:** 2026-12-30

## Context

A tree of node records (XML-like data, UI node trees, menu rows) is a self-recursive struct: every node has some named fields and an ordered list of child nodes of the same schema. `Spec` is a finite inline tree today: `SchemaVocab` refs (kind 26, ADR-0007) expand to finite trees, so a self-referential struct cannot be written. The workarounds are a `variant` cell (per-value self-describing bytes, no schema check) or a list of structs nested to a fixed depth.

Expressing children as an ordinary declared field has two problems. Its name is a data name (a node could legitimately have a field named `children`), and a named field that holds the same node type still needs a recursive schema. The nesting also belongs to the structure, not to the fields: a node's children are ordered, and a consumer that draws or walks a tree should know from the schema that the node has a child block without inspecting a field list. The children block is **anonymous nesting**: the document holds one unnamed child list of the same node schema, so there is no field cell and no name on the wire (only the boundary key for `Value`/JSON). This is not a general graph primitive: edges are fixed-shape records (`in`, `out`, `body` and whatever else the schema declares) whose endpoint ids are ordinary declared fields — schema-driven cells are already positional without per-row field names, so an edge needs nothing beyond a plain struct, and graph edges do not recurse into themselves the way a node tree does. Adjacency on a node is an ordinary declared list field; there is no built-in edge block.

## Decision

1. **`Spec::Struct` gains `children: Option<String>`.** `None` keeps today's struct byte-for-byte (besides the frame version). `Some(key)` declares a dedicated ordered child block whose items are documents of this same struct schema; `key` is the boundary name used by `acc::Value` maps and JSON text objects (default `DEFAULT_CHILDREN_KEY = "children"`, chosen by the caller). `Spec::node(fields, name)` builds one. Schema validation refuses an empty key and a declared field whose name equals the key; a struct may have zero fields when it declares a children block (a pure container node), otherwise the old “at least one field” rule stands.

2. **Schema grammar.** Struct flags byte bit 1 = this schema has a children block; bits 2..7 stay reserved and must be 0. When bit 1 is set, the boundary key follows the flags byte as `[len vint][UTF-8]` before the fields. There is no nested schema: the child node type is the enclosing struct itself (self-recursion), so the schema stays a finite inline tree and no named definition section is added.

3. **Document layout.** A children-capable struct is always flexible (its flags byte is always present). Document flags byte bit 3 = the children block is present (non-empty); bits 4..7 stay reserved. The children region is the last region, after the variable cells: `[payload_len vint][child documents...]`, where each child is a document of the same schema (not length-prefixed separately; each child document is self-delimiting by its own fields). No count: the region's `payload_len` delimits the sequence. An absent or empty children list writes no region and clears bit 3; a set bit 3 with an empty region is an error. Regions before the children block keep their exact offsets, so `field_span`/`decode_field` on declared fields are unchanged.

4. **Value tree boundary.** A struct document is still `Value::Map`: the optional children entry uses the boundary key and its value is `Value::List` of `Value::Map` child documents. An empty list normalizes to absent (decode omits the key when there are no children). For an open struct, a map key equal to the children key always means the children block, never an open extra field; the boundary key and declared fields are already disjoint by validation.

5. **JSON text.** `encode_json_with_spec` / `decode_json_with_spec` read and write the children array under the schema's boundary key, recursively with the same struct schema. The key is configurable by choosing it on the schema (default `children`); a data field may still be named `children` when the block key is something else. The `Spec::to_value` descriptor spells a children struct with `"children": "<key>"`.

6. **JSON Schema stays closed.** `to_json_schema` refuses a struct with a children block (its accepted subset has no recursive `$ref`); `from_json_schema` never produces one. Direct JSON text is the supported JSON boundary for recursive nodes.

7. **`AccTyped` derive unchanged; the declared layer marks children in its descriptor.** Derived `AccTyped` structs keep `children: None` and the derive has no children attribute yet. `AccWire` (the declared layer, where recursive Rust types like fluxen's `Accrete` already work) is untouched on the wire: an optional `#[acc(children)]` field attribute sets `TypeDesc.children = true` and the descriptor dump (`desc_to_json`) emits `"children": true` for that struct type, so a consumer reading the declared-layer vocabulary can tell a children-bearing node type without guessing a field name. The flag is descriptor-only and moves no `VERSION` byte.

## Why not

- **`Spec::Self` / named definitions with cycles.** A general recursive reference kind would support arbitrary mutual recursion, but it touches every schema walk (resolution context, ref expansion, width classes) and is not needed for the node-tree shape; the children block is the one recursion the format needs, and it also owns the wire layout (dedicated region, flag) that a self-ref field alone would not give.
- **A regular declared field `children: list<self>`.** It needs the same recursion mechanism anyway, keeps the name collision (`children` as a data field), and gives the child list no structural distinction from an ordinary field list.
- **A `list<struct>` cell inside the variable cells.** A variable cell can only be reached by walking every preceding variable cell, and a field-less node could not declare it without a field name. A trailing region with its own flag is O(1) reachable from the flags byte and carries the XML-like order explicitly.
- **Count in the children region.** ADR-0015 rejected count containers for the typed layout; the region's `payload_len` bounds the sequence while each child document decodes itself.
- **Packing the children schema inline in the schema header.** That repeats the node schema once per level without bound; self-recursion keeps the schema finite.

## Consequences

- Wire `VERSION` 11 → 12; v11 frames are rejected by the version byte. Structs without a children block encode identically (schema flags bit 1 = 0, no key, no document bit 3), so only the frame version byte moves for existing data.
- `docs/internals/wire-format.md`, `docs/schema-descriptor.md`, README twins and the crate module docs gain the flags, the key and the region; PLAN Phase 14 tracks the work.
- Consumers that destructure `Spec::Struct` exhaustively must add the field (`children: None` for existing shapes).
- `crates/acc-wasm` is rebuilt for wire 12 and the Node golden's version byte updated; release `v0.12.0`.
