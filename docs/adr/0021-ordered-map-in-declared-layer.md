# 0021 — Ordered `Map<T>` in the declared layer

> **Languages:** English (primary) · [中文](0021-ordered-map-in-declared-layer.zh-CN.md)

- Status: Accepted (2026-12-30) — landed: `crates/acc/src/map.rs`, `crates/acc/tests/declared_map.rs`, `acc_derive` child-descriptor unwrapping.
- Date: 2026-12-30

## Context

The `AccWire` declared layer has `Vec<T>` for ordered lists but no ordered map of typed values. Consumers that need a channel map (fluxen's `slot`/`dest` maps, ADR 0117) currently wrap `acc::Value::Map`, which is a dynamic variant tree and loses the typed binding shape. The variant layer and schema-driven `Spec::Map` cells already use the per-entry key grammar (`0` + inline string, `n >= 1` vocabulary id, ADR-0012), but the declared layer has no reusable Rust type or `AccWire` field support for the same shape.

## Decisions

1. **`acc::Map<T>` is an insertion-ordered map with string keys.** Its API follows IndexMap semantics: `insert` keeps the original position when the key exists, `remove` preserves the order of the rest, iteration yields entries in insertion order, and duplicate keys cannot exist. The backing store is a `Vec<(String, T)>`; no new dependency is added.
2. **Wire layout is a declared map cell: `count` vint, then per entry a map key (`encode_map_key`: `0` + inline string, or a vocabulary id when a scope is supplied) followed by the value's `Encode`/`Decode` cell.** `Encode`/`Decode` trait implementations use the inline key form (no vocabulary scope); inherent `encode_with_vocab`/`decode_with_vocab` take `Option<&Vocab>` so vocabulary ids are only an alternative spelling of the same key, matching ADR-0012. Decoding refuses duplicate keys and refuses vocabulary-key ids when no scope is given.
3. **`AccWire` derive supports `Map<T>` fields generically.** `child_desc` unwraps `Map<T>` to its value type like `Vec<T>`/`Box<T>`, so `vocab_json` still reaches nested `AccWire` types stored in a map. No wire schema change is needed: the field descriptor records `ty: "Map<T>"` and the nested type link; the field itself encodes through `Map<T>`'s `Encode`/`Decode`.
4. **Serde support follows the `serde` feature.** Under the optional `serde` feature, `Map<T>` serializes as a JSON object in insertion order and deserializes from an object preserving insertion order, refusing duplicate keys.

## Consequences

- Fluxen's `SlotMap`/`DestMap` can later replace their `acc::Value` wrapper with `acc::Map<SlotBind>`/`acc::Map<DestBind>` without changing the concept; that migration changes fluxen's wire layout and therefore bumps `content::PROTOCOL_VERSION` in fluxen, not `acc::VERSION`.
- Existing frames are unchanged because no existing declared field uses `Map<T>`; `acc::VERSION` stays 12.
- Vocabulary scopes remain out-of-band and optional; the default trait path writes canonical inline keys.
