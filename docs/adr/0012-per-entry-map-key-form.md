# 0012 — A map key carries its own form: vocabulary id or inline string

> **Languages:** English (primary) · [中文](0012-per-entry-map-key-form.zh-CN.md)

**Status:** Proposed (2026-12-21) — design agreed in discussion; implementation pending (`VERSION` 9 → 10). Supersedes the map-level mode split of ADR-0003 (decisions 4 and 5's tag split) and retires `TAG_MAP_VOCAB`.

## Context

ADR-0003 made the vocabulary a map-level mode: one tag says every key in the map is an inline string (`TAG_MAP`, 10), another says every key is a vocabulary id (`TAG_MAP_VOCAB`, 11), and the two byte forms are not interchangeable. That fits a value whose maps are either all repeated names or all fresh ones, but the key-form decision sits at the wrong granularity: keys within one map differ in frequency. An open document (okm's dynamic half) repeats a handful of hot names in every row and carries a long tail of names seen once; with one map tag the encoder must either give every name an id — the dictionary fills with one-off keys, and a bounded id space (okm's field-name vocabulary is `u16` and answers `VocabularyExhausted` at the cap) eventually turns writes into errors — or drop ids for the whole map and lose the hot-key economy. The same asymmetry is visible inside acc itself: whether a map key resolves to a table entry is a property of that key, not of the map around it.

## Decision

1. **One map tag; the key carries its form.** The generic value layer has a single map tag (`TAG_MAP = 10`). A map is `count varint` then entries; each entry is a key followed by a generic tagged value. The key is a varint whose meaning is:
   - `0`: an inline string follows — `length varint + UTF-8 bytes`. `0` is not a valid vocabulary id (ids start at 1), so the escape is free.
   - `n ≥ 1`: vocabulary id `n` in the active scope.
   `TAG_MAP_VOCAB = 11` is retired; tag 11 becomes free. `VERSION` 9 → 10. Entries keep insertion order, and one map may mix both key forms freely.
2. **Cost and invariants.** An id key is `[id varint][tagged value]` — one byte for ids ≤ 127, unchanged from the old vocabulary map. An inline string key is `[0][len varint][UTF-8][tagged value]` — one byte more than v9's string-keyed map entry; in exchange the map type has one encoding and the per-key choice is always available. Duplicate keys are checked by resolved name across both forms: an inline `"x"` and an id resolving to `"x"` in the same map are a duplicate. Unknown ids, duplicate ids and a scope mismatch remain errors.
3. **The codec is a read-only resolver; the caller owns allocation.** Encoding takes the scope's table by shared reference; a key whose name the table knows is written as its id, every other key is written inline. The codec never creates ids. The implicit intern-on-encode of the current APIs (`encode_value_vocab`, `encode_*_with_vocab`, `encode_value_with_spec` with `Some(vocab)`) goes away; callers that want an id allocate it in their own table first (okm: its field-name dictionary faces; fluxen: its connection-scoped table). `Vocab::intern` stays as the caller-side append operation.
4. **Scope-less decoding degrades instead of failing when no ids appear.** A map with only inline keys decodes with no vocabulary scope at all (`decode_value`); an id key without a declared scope is still an error. Decoding under a scope accepts both forms in any mix, and nested maps keep the same scope (ADR-0003 decision 5 unchanged).
5. **What stays.** Schema-driven maps (`Spec::Map` cells and `Spec::Struct` field names) remain tag-free and name/vocab-free — vocabulary serves only the generic value layer's maps, where no schema names the keys. `Vocab` semantics (caller-owned, out of band, ids from 1, static or append-only, scope pairing is the contract) are unchanged. The schema vocabulary (`SchemaVocab`, kind 10) is a different table and is untouched.

## Alternatives considered

- **Keep two tags and add the `0` escape to `TAG_MAP_VOCAB` only.** Solves the mixed map but leaves one map type with two encodings and still forces a map-level mode decision for maps that mix nothing; rejected — the form belongs to the key.
- **Put the key-form flag in the value tag byte and reorder the entry (`[tag|flag][key][payload]`).** Zero extra bytes for inline keys, but it makes bit 7 of the value tag contextual (meaningful only inside a map entry) and couples key decoding to the value tag; rejected — one byte per inline key is cheaper than a context-dependent tag rule.
- **Reserve a bit in the key varint (`id << 1 | form`).** Halves the one-byte id range (ids ≥ 64 become two bytes) to save one byte on strings; rejected — hot ids are the path the vocabulary exists for.
- **Two sections inside one map (ids first, strings second).** Saves the per-string byte but breaks insertion order unless an order field is added; rejected.
- **Put the frequency policy inside acc (intern on the second sighting).** Policy belongs to the table owner — okm's dictionary has its own append-only rules, capacity and promotion criteria, fluxen's connection table its own; acc supplies the per-key form and the resolver, not the policy.

## Consequences

- Mixed maps are expressible: hot keys cost one id byte, cold keys and overflow keys stay inline strings, and a bounded dictionary no longer fails writes at its cap — the okm adapter simply stops allocating ids for names it does not intern (which names earn an id is okm's promotion policy, an okm decision).
- `VERSION` 9 → 10; every generic-layer map changes its tag byte (v9 `TAG_MAP` 10 entries gain the `0` escape; v9 `TAG_MAP_VOCAB` 11 id entries keep their bytes under tag 10), so consumer goldens change: fluxen frames, reflux's Python binding tests, okm documents (the `__okm_dynamic__` map and dynamic-only roots), `acc-wasm` and its Node golden, `bindings/acc-py`.
- API surface: encoding functions take `&Vocab` instead of `&mut Vocab` (no interior mutation); `encode_value_bytes_with_vocab`, `TypedRecords::encode_with_vocab` and `encode_value_with_spec` follow; decode signatures are unchanged apart from accepting both key forms.
- Docs to sync on landing: ADR-0003 (status line + decisions 4–5), ADR-0006/0008/0010 mentions of `TAG_MAP_VOCAB`/tag 11, README layers and idea 6, `docs/internals/value-codec.md` (value tag table, map entries, worked layouts), PLAN Phase 9.
- Tests: a mixed map (ids and inline keys together), scope-less map with only inline keys, id key without a scope refused, duplicate across forms, nested maps sharing the scope, `TypedRecords`/`encode_with_spec` dynamic cells, old tag 11 refused as an unknown tag.
