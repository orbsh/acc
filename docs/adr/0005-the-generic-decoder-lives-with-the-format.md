# 0005 — The generic decoder lives with the format; the fluxen inspector stays in fluxen

> **Languages:** English (primary) · [中文](0005-the-generic-decoder-lives-with-the-format.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc-wasm` (`src/lib.rs`, `js/acc.js`, `test/decoder.test.mjs`, `acc_wasm.wasm`, `build.sh`).

## Context

fluxen's Chrome DevTools extension (`extensions/devtools`) captures WebSocket/fetch frames, decodes them with a wasm built from Rust, and shows the fluxen action lists / outflows as JSON. Its decoder crate depends on `acc`, fluxen's `content` and fluxen's `accrete` to decode `Vec<Content<Accrete>>` and `Outflow`. With acc extracted into its own project (ADR-0001), the question is whether the extension should move to the acc repository too.

The extension is a Fluxen protocol inspector, not a generic acc viewer: its summary columns read `action`/`dest`, its labels say downlink action list / uplink Outflow, it skips `?codec=json` text frames, and its decoder is compiled against fluxen's closed vocabularies. Moving it into acc would either make acc depend on fluxen (a cycle, since fluxen depends on acc) or strip its typed decoding, leaving a different tool.

What is genuinely format-level is the self-describing part of the wire: the generic value layer and a schema-bearing `TypedRecords` batch (its schema travels in the batch, so no vocabulary is needed). Any consumer — okm, another renderer, a debugger — can decode those without fluxen.

## Decision

1. **fluxen's DevTools extension stays in fluxen.** The panel, hook, bridge, background worker and its fluxen-typed wasm (`decode` of downlink action list / uplink outflow) live in `extensions/devtools`; its only dependency on acc is the public crate, pinned through git in Phase 4. It is one protocol inspector, not a second implementation of the format.
2. **acc ships the generic decoder in `crates/acc-wasm`.** It exposes only the self-describing layers:
   - `decode_value(ptr, len)` — one unframed generic value (`encode_value_bytes`) to JSON;
   - `decode_typed_records(ptr, len)` — one framed `TypedRecords` message (`VERSION` byte + schema + rows) to `{"schema": <acc schema value>, "rows": [...]}`.
   Vocabulary-keyed maps (`TAG_MAP_VOCAB`) and closed declared types are not decodable there: they need out-of-band tables or the consumer's schema, which belong to the consuming side.
3. **ABI and loader.** Hand-rolled ABI (no wasm-bindgen): `alloc`/`release` for input buffers; each decode returns a pointer to `[u32 little-endian json length][json bytes]`; replies are `{"ok": true, "value": ...}` or `{"ok": false, "error": "..."}`. `js/acc.js` wraps it (`createDecoderFromBytes`, `decodeValue`, `decodeTypedRecords`). The built `acc_wasm.wasm` is committed so the loader and Node test work without a Rust toolchain; `build.sh` rebuilds it with `--target wasm32-unknown-unknown`.
4. **Tests and docs.** `test/decoder.test.mjs` locks both decode paths, the error paths (empty input, bad tag, wrong frame version, framed bytes fed to the value decoder); `crates/acc-wasm` is excluded from the main workspace (standalone crate, like the fluxen decoder) and its wasm is rebuilt on release.
5. **Fluxen's extension decoder switches its source, not its semantics.** In Phase 4 its `acc` dependency moves from the in-tree copy to the acc git repository; `accrete`/`content` stay fluxen's. Two wasm artifacts (generic in acc, fluxen-typed in fluxen) then share one codec crate pinned by lockfile.

## Alternatives considered

- **Move the whole extension to acc.** Rejected: `accrete`/`content` are fluxen crates, so acc would depend on fluxen; and a generic viewer that cannot decode fluxen's declared frames would not serve the extension's purpose.
- **Put a fluxen-vocabulary wasm into acc.** Rejected: acc would need fluxen's schema and vocabularies; the generic decoder's boundary is "self-describing only".
- **Duplicate the JS loader in each consumer.** The loader is small, but the ABI contract and its tests belong with the format crate; keeping one loader beside the wasm avoids drift.

## Consequences

- Any tool can decode acc's self-describing layers (value bytes, typed record batches) from `acc_wasm.wasm` with no dependency on fluxen.
- fluxen keeps its inspector and its vocabulary-specific wasm; its only acc touchpoint is the pinned crate.
- The generic wasm carries no scope/vocabulary state; messages that use vocabulary ids are refused by it and must be decoded by a consumer that owns the scope table.
