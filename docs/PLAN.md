# PLAN

> **Languages:** English (primary) · [中文](PLAN.zh-CN.md)

Each phase ties back to an ADR; a design detail lives in its ADR, a checkbox lives here.

## Phase 0 — extracted workspace (landed)

- [x] Split `crates/acc` out of fluxen with its history; add `crates/acc_derive` for the `AccWire` derive (ADR-0001).
- [x] Remotes `github-fjord:orbsh/acc` (fetch) and `iffy.me:ai/acc` (push); independent versioning starting at v0.2.0.

## Phase 1 — schema-bearing typed records (ADR-0002)

- [x] `Spec` descriptor tree: `null`/`bool`/`int`/`uint`/`float`/`str`/`dynamic`, `list`, `map`, `struct` with named optional fields; encoded and decoded as a generic acc value; depth cap 64; duplicate field names rejected.
- [x] `TypedRecords { schema, rows }`: wire `[schema][row count][rows]`; top-level schema must be a struct; tag-free cells; per-struct presence bitmap over optional fields; rows and nested structs are JSON objects, absent optional keys omitted on decode.
- [x] Encode errors for missing required fields, unknown fields, wrong cell kind, and malformed schema; decode errors for truncated input and invalid schema.
- [x] Tests: round trips of every kind, nested structs, lists/maps of structs, optional bitmap both states, error cases, and a size check against `Records` on the repeated-row case (no per-cell tag).
- [x] Docs synced: README layers (typed records is already listed), ADR-0002 status.

## Phase 2 — vocabulary interface (ADR-0003)

- [ ] Vocabulary interface: name↔id resolver at encode/decode; static and append-only dynamic table helpers; encode may allocate, decode only resolves.
- [ ] Wire forms: id-keyed dynamic map tag and a vocabulary form of the schema descriptor's field names; `VERSION` decision recorded.
- [ ] Unresolved-id policy in the table (default decode error); tests for both byte layouts and id stability.
- [ ] Guidance for callers that cache encoded bytes (snapshot/version with the table; static vocabulary for long-lived caches).

## Phase 3 — schema interchange

- [ ] JSON Schema export of `Spec` (struct → object + required + `x-acc-order`, list → array, map → additionalProperties, dynamic → unconstrained, scalars → JSON types).
- [ ] JSON Schema import into `Spec` with the same conventions; nested schemas; documented mapping table and lossy spots.

## Phase 4 — consumers (tracked in their repositories)

- [ ] fluxen and reflux switch from the in-tree copy to a git dependency on acc.
- [ ] DevTools wasm decoder depends on acc (and acc_derive if needed) from this repository.
- [ ] fluxen considers typed records for repeated-shape batches (e.g. stamp parameter rows).
- [ ] okm evaluates acc's value layer / typed rows as a payload encoding; decision owned by okm.
