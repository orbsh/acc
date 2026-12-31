# Migrating acc wire v11 to v12

**Audience:** Rust and non-Rust consumers that encode or decode `acc` frames or drive
`Spec`/`TypeDesc` descriptors (fluxen, reflux's `bindings/acc-py`, prism, gravity, okm,
effector, induction).

**Versions:** `acc` v0.11.0 (`VERSION` = 11) → v0.12.0 (`VERSION` = 12); v0.12.1 adds the
declared-layer children flag; v0.12.2 adds `acc::Map<T>` without another wire-version bump.
See ADRs 0020 (children block) and 0021 (ordered map).

## What changed

1. **The framed wire version byte is 12.** The decoder rejects every v11 frame at the version
   check (`expected 12, got 11`). Unframed variant values carry no version byte, but any
   consumer that reads or writes framed messages must move to the same version as its peer.
2. **`Spec::Struct` gained `children: Option<String>`.** This is the breaking Rust API change:
   ```rust
   Spec::Struct { fields, open, children }
   ```
   Existing struct literals and exhaustive patterns must add `children: None` or use
   `..`/`Spec::structure(fields)`. A recursive node schema uses `Spec::node(fields, key)`
   (boundary key defaults to `DEFAULT_CHILDREN_KEY = "children"`). Validation refuses an empty
   key and a declared field whose name equals the key; a field-less struct is legal only with
   a children block.
3. **New schema/document layout for children structs.** Schema struct flag bit 1 marks a
   children block and stores the boundary key `[len vint][UTF-8]` before the fields. In a
   document, flags bit 3 marks the trailing children region `[payload_len vint][child docs...]`
   (each child is the same struct schema, no per-child prefix or count). Structs without a
   children block encode exactly as before (only the frame version byte changes).
4. **Boundaries.** `Value` uses a `List` under the boundary key (default `"children"`); empty
   children normalize to absent. JSON text uses the same key, recursively. The descriptor spells
   `{"struct": [...], "children": "<key>"}`; JSON Schema export refuses children structs
   (recursive `$ref` is outside the accepted subset).
5. **`TypeDesc` gained `children: bool`.** Existing descriptor struct literals need
   `children: false` (or `..Default::default()` where applicable). `AccWire` opt-in:
   `#[acc(children)]` on a field sets `TypeDesc.children = true` and `desc_to_json` emits
   `"children": true`; the wire bytes do not change. `AccTyped` derive is unchanged and has no
   children attribute yet.
6. **New in v0.12.2 (no wire bump): `acc::Map<T>`.** Insertion-ordered map with string keys
   (`insert` keeps position on replace, `remove` keeps order, duplicate keys refused). `AccWire`
   derive unwraps `Map<T>` in child descriptors; `encode_with_vocab`/`decode_with_vocab` use the
   per-entry map-key grammar (`0` + inline string or vocabulary id). Existing frames unchanged.

## Not changed

- The variant/value layer (`acc::Value`, storage-first model, JSON text) is unchanged.
- v11's closed `enum` schema kind and kind numbering stay the same.
- `AccWire` struct layout without a children block and `AccTyped` layout without a children
  block are unchanged.
- `acc::VERSION` stays 12 for the `Map<T>` addition.

## Migration checklist

1. Bump `acc`/`acc_derive` to `>= 0.12.0` (use `0.12.2` if you want `Map<T>`); rebuild your
   lockfiles and vendored wasm decoders (`crates/acc-wasm/acc_wasm.wasm` and Node goldens in
   this repo already moved to the wire-12 version byte).
2. Fix every `Spec::Struct` construction/pattern for `children`; prefer `Spec::structure` or
   `Spec::node`. Add `TypeDesc.children = false` to manual descriptors.
3. Update framed golden vectors: the leading version byte moves from `0x0b` to `0x0c`. If you
   keep v11 fixtures, convert them or mark them as old-version rejection tests.
4. If you serialize `Spec` as a descriptor: preserve the optional `"children": "<key>"` member
   and do not reject it on structs; if you use JSON Schema export, keep recursive node types out
   of that path (use `Value`/JSON-text or the declared layer).
5. For consumers with recursive node types, keep the child list outside declared fields in the
   `AccWire` layer (`#[acc(children)]`) or use `Spec::node` in typed documents. Graph edges stay
   ordinary fields with endpoint ids; they are not children blocks.
6. Run your codec round-trip tests with both: a struct with no children block (byte-identical
   except version) and a recursive node struct round-tripping through `Value`, JSON text and
   `field_span`/random access.

## References

- ADR 0020 — `docs/adr/0020-children-block.md`
- ADR 0021 — `docs/adr/0021-ordered-map-in-declared-layer.md`
- Wire layout — `docs/internals/wire-format.md`, descriptor — `docs/schema-descriptor.md`
