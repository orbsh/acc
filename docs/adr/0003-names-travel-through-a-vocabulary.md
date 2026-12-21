# 0003 — Names travel through a caller-owned vocabulary

> **Languages:** English (primary) · [中文](0003-names-travel-through-a-vocabulary.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/vocab.rs` (`VocabId`, `Vocab`, `Vocabs`), `TAG_MAP_VOCAB` in `crates/acc/src/lib.rs`, vocabulary hooks in `crates/acc/src/typed.rs`, tests in `crates/acc/tests/vocab.rs`; wire `VERSION` 5.

## Context

Map keys in the generic value layer are repetitive: an attributes bag, a payload, a config object repeats the same key strings for every map. okm already works this way for its dynamic segment: every table has an append-only field-name dictionary (ADR-0012 in okm), entries carry the dictionary id, and ids are never reused. fluxen repeats keys (`type`, `slot`, `data`, `attrs`, `class`, `source`, `default`) across many frames. Both want the same interface: the codec reads and writes ids; the consumer owns the table and moves it over whatever channel it already has.

Structures have a better tool: a typed record batch writes its field names once in its schema header (ADR-0002), so repeated field names in structured data are already not on the wire. The vocabulary is for the dynamic map surface where no schema names the keys.

## Decision

1. **A vocabulary is a scoped table owned by the caller.** Each table has a `VocabId` (its scope); ids are local to the scope, start at 1, and 0 is never a valid key id. The table never travels in the encoded value; the consumer holds tables in a `Vocabs` registry out of band. A wrong or missing scope is a caller error: an unknown scope id fails the call, and an id the scope does not know fails the decode.
2. **Two table shapes share one type.** A static table (`Vocab::from_names`) fixes ids as position + 1 and rejects duplicate names; a dynamic table (`Vocab::new` + `intern`) allocates the next id the first time a writer sees a name, never reuses or renumbers ids, and its allocation order is the single writer's. Both expose `id_of` / `name` / `intern`.
3. **The consuming site declares the vocab id.** The encode/decode entry points take the registry and the scope id: `encode_value_bytes_with_vocab(value, vocabs, id)` / `decode_value_bytes_with_vocab(bytes, vocabs, id)`, and `TypedRecords::encode_with_vocab` / `decode_with_vocab` for dynamic cells inside a typed batch. The wire carries neither the table nor the scope id; the same id-keyed bytes decoded under another scope resolve to that scope's names. Scope pairing is the caller's contract.
4. **Vocabulary is for maps; structures use structs.** Only generic-value maps encode keys as ids, on the wire as `TAG_MAP_VOCAB` (11 in v6, 10 in v5 — the generic tags shifted by one in ADR-0006): a count, then `[key id varint][generic value]*`. Typed schemas and structs keep field names in the schema header once per batch; there is no vocabulary form of `Spec` field names, and `Spec::Map` keys stay strings. A scope-less `decode_value` refuses `TAG_MAP_VOCAB` with a clear error.
5. **Nested maps share the scope.** A vocab-encoded value recurses: arrays, nested maps and values inside maps all intern/resolve against the declared scope. When decoding under a scope, inline-name maps (`TAG_MAP`) remain legal inside the same value; nested values under them still decode under the scope. A repeated key id in one map is rejected.
6. **Wire version 5, later 6.** Adding a value-layer tag moved `VERSION` 4 → 5; ADR-0006 later shifted the generic value tags (this tag is `TAG_MAP_VOCAB` = 11) and moved the format to `VERSION` 6. Every other encoding in the generic layer is byte-for-byte unchanged apart from the shifted tag byte; a v4 decoder refuses a v5 frame and a v5 decoder refuses a v6 frame at the version byte.
7. **Cached bytes carry the scope's state.** Bytes encoded under a dynamic scope depend on the table snapshot at encode time. Anything that persists or caches them must store the vocabulary snapshot or version with them, or use a static scope. A dynamic scope's lifetime belongs to its owner: okm's lives in the store; a connection-scoped fluxen table is valid for that connection only.
8. **This is what makes acc usable as an okm payload candidate.** okm keeps its keys, order-preserving integers and slot layout untouched; its per-table dictionary can serve as the vocabulary provider for acc-encoded values and typed rows (the middle-term item in okm's `docs/ideas/typed-rows-and-presence-bitmap.md`).

## Alternatives considered

- **Interning inside the codec (write the table into the value).** Makes the bytes self-contained but duplicates okm's dictionary and forces every reader to parse a table per value; rejected. A self-contained batch header stays the baseline (ADR-0002); the vocabulary is the out-of-band optimization on top of it.
- **Global process-wide string table.** Simple in a single process, but two ends of a connection (Rust renderer and browser JS) do not share process state, and ids would have to be synchronized forever; rejected in favour of scoped, caller-owned tables.
- **Vocabulary for schema field names as well.** Rejected: structure already uses typed batches whose schema writes field names once, so a second name-encoding path for the same names adds surface for no saving; structures use structs.
- **Vocabulary for arbitrary string values, not just map keys.** That is string interning (CBOR stringref territory), a different optimization with its own cost model; out of scope.

## Consequences

- Vocabulary mode is a deliberate choice at the consuming site: bytes produced with ids are not interchangeable with bytes produced with inline names, and the tag records which is which. Decoding id-keyed bytes with the wrong scope cannot be detected by the codec.
- A consumer that already owns a dictionary (okm) uses it directly; a consumer without one (fluxen) can start from a static table and move to a per-connection append-only table when repetition justifies it.
- Tests lock both byte layouts (inline names and ids), scope separation, id stability, and the refusal paths (missing scope, unknown id, duplicate id, plain decode of tag 10).
