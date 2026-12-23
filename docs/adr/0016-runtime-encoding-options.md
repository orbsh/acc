# 0016 — Runtime encoding options replace the compile-time profiles

> **Languages:** English (primary) · [中文](0016-runtime-encoding-options.zh-CN.md)

**Status:** Accepted (2026-12-23) — landed in `crates/acc/src/typed.rs` (`Options`, `IntEncoding`, `TypedCell` / `TypedDocument` with `opts: &Options`, `encode_typed_bytes_with` / `decode_typed_bytes_with` and the document-cell helpers), `crates/acc/src/lib.rs` (re-exports) and `crates/acc_derive/src/typed.rs` (no encoding attribute; `#[acc(...)]` refused with an `Options` hint); tests in `crates/acc/tests/typed_derive.rs` plus the derive refusal unit test. Supersedes the `TypedProfile` / `#[acc(profile = ...)]` mechanism of [ADR-0015](0015-container-lengths-and-direct-rust-encoding.md); the layout, backfill and typed-trait decisions of ADR-0015 stand. Wire format unchanged (`VERSION` 10): options select kinds the format already has.

## Context

ADR-0015 gave `AccTyped` a document-level profile: a `TypedProfile` trait with one associated constant `INT_ENCODING`, two zero-sized marker types `FixedProfile` and `VintProfile`, `DefaultProfile = VintProfile`, derive-generated `TypedDocumentFor<P>` / `TypedCellFor<P>` impls, and an optional `#[acc(profile = "...")]` attribute that generated fixed-name convenience methods (`encode_<name>`, `decode_<name>`, `typed_spec_<name>`). The attribute parser in `crates/acc_derive` accepted only the literal strings `"fixed"` and `"compact"`.

Three limits show up as soon as a second knob is wanted (container framing, map-key vocabulary, string cell form, ...):

- Every combination is a distinct type: presets multiply with the knob count, and each preset needs a marker type, an attribute literal and a parser branch in `acc_derive`.
- Selection is compile-time only. A storage table declared at runtime (okm's meta-face schema, a config file, a per-table declaration) cannot carry an options value; the caller must branch to separate monomorphized call sites.
- Rust has no readable type-level "default + override one knob"; combination names must be memorized, which is the combinatorial-documentation problem.
- The attribute lives in a string parser, so a generator choosing a layout (okm's derive or any macro) would have to emit literal attribute strings.

The attribute was never needed to pick a layout: the derive's impls were generic over `P`, so `encode_typed_bytes_as::<T, FixedProfile>` worked with no attribute; the attribute only produced convenience methods. (No downstream repository uses `AccTyped`: okm builds a `Spec` and calls the spec-driven codec, fluxen uses the declared `AccWire` layer.)

## Decision

1. **Options is a runtime value with a default and presets.** `pub struct Options { int_encoding: IntEncoding }` in `crates/acc/src/typed.rs`; `Default` is compact (`IntEncoding::Vint`). Presets are associated consts: `Options::COMPACT` (the default) and `Options::FIXED`. Modifying one knob: `.with_int_encoding(IntEncoding::Fixed)` returns a copy; the knob is readable through `.int_encoding()`. Future knobs add a field, an enum and a `with_*` setter — never a marker type, a preset name, or an attribute literal.

2. **The typed traits lose their type parameter.** `TypedCell` and `TypedDocument` are implemented directly (no `TypedCellFor<P>` / `TypedDocumentFor<P>`):
   - `fn fixed_width(opts: &Options) -> Option<usize>` (was `const FIXED_WIDTH`),
   - `fn typed_spec(opts: &Options) -> Spec`,
   - `fn encode_typed_cell(&self, w: &mut Writer, opts: &Options, depth: usize) -> Result<(), Error>` and the decode twin,
   - `TypedDocument::encode_typed_document` / `decode_typed_document` take `opts: &Options` and thread it down with `depth`. Nested derived structs and container cells pass the same reference, so one document follows one options value.

3. **API.** `encode_typed_bytes(&v)` and `decode_typed_bytes(bytes)` keep their signatures and use `Options::default()` (compact). New `encode_typed_bytes_with(&v, &opts)` / `decode_typed_bytes_with(bytes, &opts)`; the nested-cell helpers become `encode_typed_document_cell[_with]` / `decode_typed_document_cell[_with]`. The `*_as::<T, P>` functions are removed. `TypedProfile`, `FixedProfile`, `VintProfile`, `DefaultProfile`, `TypedCellFor`, `TypedDocumentFor` are removed.

4. **The derive takes no encoding attribute.** `#[derive(AccTyped)]` generates the typed impls; the only `#[acc(...)]` marker is `#[acc(open)]`, which declares the schema's open root variant segment (`Spec::Struct { open: true }`, with `TypedOpenDocument` and the `(T, Value)` shape) rather than an encoding profile. Any other `#[acc(...)]` attribute is a compile error telling the caller to pass `Options`. A generator emits calls with an options value; it never emits an encoding attribute string.

5. **Wire format unchanged.** Options choose among kinds the v10 format already has: `IntEncoding::Fixed` maps `u16` / `u32` / `u64` to `U16` / `U32` / `U64` fixed cells; `IntEncoding::Vint` maps them to `Vint(2)` / `Vint(4)` / `Vint(8)` variable cells (`u8` and signed integers stay fixed). The schema records the resulting kinds and remains the contract; the decoder must be given the same options as the encoder (a mismatch fails schema/cell validation, as a profile mismatch did). `VERSION` stays 10.

## Consequences

- Encoding branches on the option for each unsigned-integer cell (loop-invariant, predictable); every other kind's layout is option-independent. `fixed_width` becomes the same runtime predicate the spec-driven codec already uses (`fixed_width(spec)`), instead of a parallel compile-time version.
- Options are data: storable, passable through generic code, selectable at runtime per table; nested types follow by construction.
- Breaking API change on acc 0.x with no wire change: generic traits, the `*_as` functions and the profile attribute are gone.

## Rejected alternatives

- **const-generic `Options<const VINT: bool>`**: keeps monomorphization, but every combination is still a type, there is no runtime selection, and changing one knob of a preset needs a type-level setter; the combinatorial count just moves from attributes to type parameters.
- **Runtime enum dispatching to monomorphized calls** (`match opts { ... => encode_typed_bytes_as::<T, FixedProfile>(..) }`): keeps compile-time bodies for a closed preset set, but multiplies match arms with knobs and still has no open composition.
- **Keeping compile-time presets beside a runtime `Options`**: two parallel mechanisms for the same knob; one has to win.
- **Spelling every knob in the derive attribute** (`#[acc(ints = "...", ...)]`): a stringly-typed bag of knobs, validation pushed into the proc macro, and the attribute is not composable across crates; the reasoning against field-level attributes in ADR-0015 still stands.
