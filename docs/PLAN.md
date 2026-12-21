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

- [x] Scoped vocabularies: `VocabId` (scope), `Vocab` (static `from_names` with ids at position + 1; append-only `new` + `intern`; ids start at 1, 0 invalid, never reused), `Vocabs` out-of-band registry.
- [x] Consumer declares the scope id at the encode/decode site: `encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`, `TypedRecords::encode_with_vocab` / `decode_with_vocab`; id-keyed maps use tag 10 (`TAG_MAP_VOCAB`); `VERSION` 4 → 5.
- [x] Vocabulary is for maps only; structs and `Spec` keep field names in their schema header (no vocab schema form). Refusal paths: unknown scope, unknown key id, duplicate key id, scope-less decode of tag 10.
- [x] Tests lock inline and id byte layouts, scope separation, id stability, nested maps, typed-record dynamic cells, and caller guidance for cached bytes is recorded in ADR-0003.

## Phase 3 — schema interchange (ADR-0004)

- [x] `Spec::to_json_schema` / `Spec::from_json_schema`: nested conversion of every kind (struct → object + properties + required + `additionalProperties: false` + `x-acc-order`, optional → omitted from required, `uint` → `x-acc-kind: "uint"`, list → `items`, map → `additionalProperties`, dynamic → `true`, scalars → JSON types).
- [x] Import accepts the structural subset (including `{}`/annotation-only as dynamic, closed objects as structs, `additionalProperties` objects as maps), ignores annotations, and refuses unsupported keywords, union types, tuple items, `false`, open objects with properties, and malformed extensions instead of dropping them.
- [x] Tests: export shape, nested round trip, extension-driven ordering/required, fallback order without `x-acc-order`, dynamic inputs, refusal list, depth cap in both directions; mapping and lossy spots recorded in ADR-0004.

## Phase 4 — consumers (tracked in their repositories)

- [x] fluxen (`8c8cdda`) and reflux (`0b48fc8`) switch from the in-tree copy to a git dependency on acc (v0.3.0, wire VERSION 5); fluxen's devtools decoder and reflux's PyO3 binding pin `acc` from its repository too.
- [x] DevTools wasm decoder depends on acc from this repository (fluxen's `acc_decoder.wasm` rebuilt at 141 500 B with acc v0.3.0); fluxen's extension stays fluxen's (ADR-0005).
- [x] fluxen evaluated typed records for the stamp parameter rows: stays `Records` (on the 87-row two-string batch `TypedRecords` is 2 388 B vs 2 516 B — ~5%, types would have to be inferred from values, and the change is not byte-compatible with `Records`; fluxen ADR 0037).
- [ ] okm evaluates acc's value layer / typed rows as a payload encoding; decision owned by okm.

## Landed outside the phases

- [x] `crates/acc-wasm` — generic wasm decoder (generic values, typed record batches), JS loader, Node test, committed wasm (ADR-0005); acc-wasm is its own standalone crate built with `--target wasm32-unknown-unknown`.
