# 0003 — Names travel through a caller-owned vocabulary

> **Languages:** English (primary) · [中文](0003-names-travel-through-a-vocabulary.zh-CN.md)

**Status:** Accepted (2026-12-21) — design; implementation in PLAN Phase 2.

## Context

Field names in a schema header and keys in dynamic maps are repetitive: in a batch they appear once per schema, in attribute bags and payloads once per map per row. A table of frequent names can replace the strings with numeric ids; the table itself is written once and reused.

okm already works this way for its dynamic segment: every table has an append-only field-name dictionary (ADR-0012 in okm), entries carry the dictionary id, and ids are never reused. fluxen has repeated keys (`type`, `slot`, `data`, `attrs`, `class`, `source`, `default`) across many frames. Both want the same interface: the codec reads and writes ids; the caller owns the table and moves it over whatever channel it already has.

## Decision

1. **The vocabulary is owned by the caller, never written into the encoded value.** The codec takes a vocabulary at encode and decode time; the table travels out of band (okm: dictionary entries under its field-name slots; fluxen: a static manifest or a registration frame on the connection). A value encoded with ids is meaningless without the same table.
2. **Two table shapes share one interface.** A static vocabulary is declared or compiled with fixed ids; a dynamic vocabulary is append-only — the first writer to see a name allocates the next id, ids are never reused or renumbered, and the allocation order is the single writer's. The interface is a name↔id resolver: encode may allocate, decode only resolves.
3. **On the wire a name becomes a varint id.** Maps whose keys are vocabulary ids use a distinct generic-value tag from the inline-names map; schema descriptors that carry field names get a vocabulary form whose names are ids instead of strings. A decoder can tell from the tag whether ids or strings are present, and the exact tag assignments and the resulting `VERSION` decision land with the implementation (Phase 2).
4. **An unresolved id is the table's policy.** Decode asks the resolver for a name; a resolver that does not know the id may return `None`, which is a decode error by default, or synthesize a placeholder for the id. The codec never invents names; okm's display convention (show an unknown numeric id as its number) is its table implementation's choice, not a codec feature.
5. **Cached bytes carry the vocabulary's identity.** Bytes encoded under a dynamic vocabulary depend on the table's state at encode time. Anything that persists or caches such bytes (a render cache, an object file) must store the vocabulary snapshot or version with them, or use a static vocabulary. A dynamic vocabulary's lifetime is its owner's: okm's lives in the store; a connection-scoped fluxen table is only valid for that connection.
6. **This is what makes acc usable as an okm payload candidate.** okm keeps its own keys, order-preserving integers and slot layout untouched; its per-table dictionary can serve as the vocabulary provider for acc-encoded values and typed rows, which is the middle-term item recorded in okm's `docs/ideas/typed-rows-and-presence-bitmap.md`.

## Alternatives considered

- **Interning inside the codec (write the table into the value).** Makes the bytes self-contained but duplicates okm's dictionary and forces every reader to parse a table per value; rejected. A self-contained batch header stays the baseline (ADR-0002); the vocabulary is the out-of-band optimization on top of it.
- **Global process-wide string table.** Simple in a single process, but two ends of a connection (Rust renderer and browser JS) do not share process state, and ids would have to be synchronized forever; rejected in favour of caller-owned tables.
- **Vocabulary for arbitrary string values, not just names.** That is string interning (CBOR stringref territory), a different optimization with its own cost model; out of scope here. This decision covers names: map keys and schema field names.

## Consequences

- Vocabulary mode is a deliberate choice per value or schema: bytes produced with ids are not interchangeable with bytes produced with inline names, and the tag records which is which.
- A consumer that already owns a dictionary (okm) uses it directly; a consumer without one (fluxen) can start from a static table and move to a per-connection append-only table when repetition justifies it.
- Tests must lock both byte layouts (inline names and ids) and the rule that an id never changes meaning once assigned.
