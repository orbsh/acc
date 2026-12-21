# 0013 — The generic value head carries the payload length

> **Languages:** English (primary) · [中文](0013-generic-value-head-carries-length.zh-CN.md)

**Status:** Proposed (2026-12-21) — design; implementation pending, lands in the same `VERSION` 9 → 10 as ADR-0012. It adjusts ADR-0012's map framing (a container payload is length-delimited, no count) and turns the generic tag byte into a head byte; the per-entry key grammar of ADR-0012 is unchanged.

## Context

acc's generic value layer is the schemaless zone (`Dynamic` cells and roots, `Records`, the JSON boundary). Today a generic value is a one-byte type tag followed by a type-specific payload: containers carry an element count, `str`/`bytes` carry their own length varint, nothing carries the total payload length. That is a serializer's layout, and it is fine when the whole value is decoded. okm also reads the dynamic zone by path: ADR-0029 resolves paths over documents (today `Path::resolve` runs on an already-decoded `Dict`, so a dynamic path needs the whole document decoded), acc's access layer addresses only top-level struct fields, and skipping a `Dynamic` cell means walking every nested tag (`access.rs` `skip_any`). Without a stored length, skipping a nested container costs walking every descendant header; a large dynamic value cannot be read by path or have a subtree skipped without decoding it.

Old okm's dynamic segment had already met this: ADR-0060 packed a length into each entry's head byte (`[composite:1][len:3][type:4]`, escape varint at len 7), and ADR-0057 put all headers in a block table ahead of the value area.

## Decision

1. **Head byte: length and type in one byte.** A generic value starts with `head = length << 4 | type`:
   - bits 3..0: the type, keeping the existing generic tag numbers (1 null, 2 false, 3 true, 4 int, 5 uint, 6 float, 7 str, 8 bytes, 9 array, 10 map; 11..15 free, 0 reserved for the schema value which stays outside this framing);
   - bits 7..4: payload length `0..14` in bytes; `15` means an escaping varint follows the head byte and gives the payload length.
   The payload is exactly that many bytes: decoding bounds a sub-reader to the payload and requires it consumed exactly, so a length that disagrees with the content is an error.
2. **Length replaces the inner length and the count.** `str`/`bytes` payload is the raw bytes (no inner length varint — the head carries it). `array`/`map` payload is the concatenated elements / `(key, value)` entries (no count varint — the payload length delimits them; decode counts as it walks). Map entries keep ADR-0012's key grammar: key varint `0` → inline string (`len` + UTF-8), `n ≥ 1` → scope id. Scalars keep their payload (nothing for null/true/false, zigzag varint for int, varint for uint, f64 LE for float), bounded by the same length.
3. **Every generic value is skippable from its head.** Read the head, resolve the payload length (inline nibble or escape varint), advance past the payload: no knowledge of the type, no walk of children. A path walk over a dynamic map reads key + head per sibling and jumps non-target values, whole nested subtrees included. An unknown type nibble (11..15) is skippable by such a partial accessor; whole-value decode still refuses it (`Error::Tag`). Nested path addressing over dynamic values becomes an access-layer addition, not a wire redesign.
4. **Writer shape.** The head comes before the payload, so an array/map encodes its children to a scratch buffer and then writes head (plus escape varint when needed) + payload; scalars and strings write streaming. Decoding stays one pass over the slice.
5. **Untouched.** Schema-driven cells stay tag-free and declaration-driven (presence bitmaps, fixed/variable `Spec::Bytes`, ADR-0009 top-level spans). Schema values (tag 0 + compact grammar) and the schema kinds are unchanged. The `MAX_DEPTH = 64` cap applies to the payload-bounded decode as before.

## Alternatives considered

- **okm's block table plus a value area (ADR-0057).** Headers contiguous in a table, bodies in a second region, breadth-first composite blocks. Best header locality; costs a second region, a two-byte `toc_len` head, block-ownership rules and a whole-tree builder. With a head length, a path walk already skips subtrees at O(1) per sibling without touching their headers; what the table still buys is page locality of sibling headers when large bodies sit between them. Deferred as a measured-later step — the head length is the part that buys the access, the table only the locality.
- **Length only on containers (`array`/`map`), keeping the tag byte.** Leaves scalars untouched, but an unknown-type sibling still cannot be skipped (no uniform header), `str`/`bytes` keep a separate length varint, and it gives two header shapes for the same layer; the head byte costs nothing extra on values whose payload is ≤ 14 bytes, so container-only buys less. Rejected.
- **Keep the count next to the length.** Two delimiters for one container; the length is the one that enables skipping, and the count is derivable from the payload (and from the in-memory Vec). Rejected.
- **Two bytes: a type nibble and a separate length nibble.** Costs a byte on every value; the type set already fits in four bits, so one byte carries both. Rejected.

## Consequences

- Generic value size: payloads ≤ 14 bytes keep a one-byte header (null/true/false 1 B, small ints/floats unchanged); short strings save their separate length byte (the head holds it); strings longer than 14 bytes stay the same size (the escaped length is the varint they already had); containers drop the count varint and pay the escaped length only when the payload exceeds 14 bytes. Exact totals to be measured with the goldens when landed.
- Random access: `skip_any` can jump by head length immediately; a path walk over a `Dynamic` tree touches only the headers along the path and the skipped siblings' heads, never the skipped subtrees. Dynamic path addressing (`access.rs` growing nested paths) becomes a bounded addition (ADR-0010 §6 left it to the access layer).
- Forward compatibility: an unknown type nibble is structurally skippable by partial accessors (length is uniform), while full decode refuses it; format evolution stays a `VERSION` bump, unchanged.
- Writer: container encoding needs a scratch buffer (or a size pass) over children; whole-value decode stays single-pass. Encode APIs keep their shape apart from ADR-0012's `&Vocab`.
- `VERSION` 9 → 10, shared with ADR-0012; every generic value changes: fluxen frames, reflux's binding tests, okm merged documents and dynamic-only roots, `acc-wasm` and its Node golden, `bindings/acc-py`. Tests to add on landing: exact head bytes (inline boundaries 14/15, escape), payload-bound validation (trailing bytes and overrun refused), head-length skip of a nested subtree, strings with no inner length, containers with no count, unknown nibble skipped by the accessor and refused by decode.
