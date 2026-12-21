# acc

The schema-driven binary wire format. Two layers share one encoding:

- Declared values: closed types encode their fields by the schema — a presence bitmap for optional fields, positional values in declaration order, no field names, no type bytes, no frame lengths.
- The generic value layer: an arbitrary JSON-shaped value (null, bool, int, uint, float, string, bytes, array, map) carries a one-byte type tag, then its payload. A list of same-shaped rows (`Records`) writes the field names once and one value list per row.

A framed message is one version byte (`VERSION`) followed by the encoded value. Integers are unsigned LEB128 varints, signed integers are zigzag varints (overlong varints are refused). Each crate carries the schema descriptor (`TypeDesc`/`FieldDesc`) for its closed vocabulary.

## Layout

- `crates/acc` — the codec: framing, declared-value traits (`Encode`/`Decode`/`Fields`/`Schema`), the generic value layer, `Records`.
- `crates/acc_derive` — the `AccWire` derive generating `Encode`/`Decode`/`Fields`/`Schema` for Rust types.

## Consumers

- fluxen — the renderer's wire protocol and action vocabulary (ADR 0080 in the fluxen repo holds the original format decision).
- reflux — Python bindings and the Rust SDK over the same codec.
- DevTools — an wasm decoder over the generic value layer.

## History

Split out of `fluxen`'s `crates/acc` (history preserved) on 2026-12-21.
