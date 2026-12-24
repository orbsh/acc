# 0001 — The format is its own project

> **Languages:** English (primary) · [中文](0001-the-format-is-its-own-project.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: workspace extracted from fluxen with history; remotes on github-fjord and iffy.me; tag v0.2.0.

## Context

The `acc` crate started as a crate inside `fluxen`'s workspace (ADR 0080 in that repository). It is already generic: it depends only on `thiserror` (plus `ryu` for float text and the optional `serde` feature; ADR-0018), and none of its code names a fluxen type. Its derive (`AccWire`) also quotes only `::acc::*` paths; it just lived inside `accrete_macro` beside fluxen's own derives.

The format has consumers beyond fluxen: reflux carries a Python binding and a Rust SDK over the same codec, the DevTools extension ships a wasm decoder of the value layer, and okm is evaluating the value layer and typed rows as a payload encoding. Format work also has its own cadence: the v3 and v4 wire changes each forced a reflux rebuild, a wasm rebuild and golden rewrites — a library's release cost was being paid out of a UI project's release line. And the next steps (a schema-bearing record batch, a vocabulary interface, JSON Schema conversion) are format decisions, not renderer decisions.

## Decision

1. **acc is its own workspace**, `crates/acc` (the codec) and `crates/acc_derive` (the `AccWire` derive). It versions and tags independently of fluxen; v0.2.0 is the first release of the standalone project.
2. **Consumers take git dependencies.** fluxen, reflux and the DevTools decoder pin a commit of the acc repository; no repository depends on a sibling checkout by path.
3. **The boundary is vocabulary vs mechanism.** acc owns framing, declared-value encoding, the generic value layer, `Records`, typed records, schema descriptors and their interchange, and the vocabulary interface. fluxen keeps its closed vocabularies (node types, action kinds) and its template/stamp expansion semantics. okm keeps its keys, its order-preserving integers and its slot layout; acc is only a candidate payload encoding there.
4. **The original decision stays where it was made.** fluxen ADR 0080 remains the record of why the renderer replaced CBOR with a schema-driven encoding; the project-level decisions move here.

## Alternatives considered

- **Keep acc inside fluxen.** Cheapest today (one workspace, no version pin between them) but couples a general format to one renderer's release line, forces every format change through a UI crate's tags, and makes non-fluxen consumers (reflux bindings, devtools wasm, okm) depend on the renderer just to decode bytes. Rejected as the terminal state is multiple consumers and a schema of its own.
- **A single crate for codec and derive.** A proc-macro crate cannot export the codec's runtime types; splitting acc and acc_derive is what every serde-like format does, and `AccWire` was already separable (it references only `::acc::*`).

## Consequences

- Changing the wire means pushing acc and updating dependent pins; fluxen, reflux and devtools each carry a revision in their lockfile instead of a sibling path.
- `acc` has no knowledge of fluxen's types; fluxen's action list is now a hand-written codec over acc's traits, which was already true.
- The format's docs, PLAN and ADRs live in this repository; fluxen's ADR 0080 stays as the original record.
