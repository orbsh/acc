# 0009 — Random field access lives in the core crate

> **Languages:** English (primary) · [中文](0009-random-field-access-stays-in-core.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/access.rs`, `FieldSpan`, `field_span`, `decode_field`, `replace_field`, `remove_field`, `write_field_in_place`.

## Context

acc's schema-driven codec is whole-value: one document is encoded and decoded as a tree. okm's
merged document layout still needs field-level operations (its declared hot/cold cells are
fixed/variable transparent bytes), because reading or patching a single hot field should not
force decoding or re-encoding every sibling cell. The open question was whether that surface
belongs in a separate crate or in the existing `acc` crate.

## Decision

1. **It stays in `acc` core as `access.rs`.** The surface is a few hundred lines over the
   existing `Reader`/`Writer` and native value codec, with no new dependencies; a separate crate
   would only add a version/dependency boundary. Serialization stays whole-value; random access
   is an opt-in operation on a `Spec::Struct` row.
2. **Top-level struct fields only.** `Spec::Struct` fields are addressed by name. Nested paths,
   lists and maps are skipped by wire shape, not traversed as targets; a `Dynamic` cell can be
   skipped and read/replaced as a whole value, not indexed inside. Nested addressing can be
   added later without changing the row wire format.
3. **Spans and three write shapes.** `field_span` returns `FieldSpan { offset, len }` or `None`
   for an absent optional field; `decode_field` decodes only that field (optional vocab scope
   for a `Dynamic` cell); `replace_field` re-encodes only that field into a copy and splices it
   (setting/clearing the presence bitmap when adding an optional field); `write_field_in_place`
   copies the new bytes over the old span only when the encoded width is unchanged (fixed-width
   cells), returning `false` untouched otherwise; `remove_field` clears an optional field's bit
   and removes its span. A required field cannot be removed.
4. **No schema in the value.** Callers pass the same out-of-band `Spec` used by
   `encode_value_with_spec`; the row still starts directly at the bitmap/fields with no header
   or version byte. `field_span` and `decode_field` validate enough structure to skip preceding
   fields; `replace_field` validates the replacement against the field's `Spec`.

## Consequences

okm can read a hot field, patch a fixed-width cell without allocating a new row, or splice a
variable-width field without decoding the rest of the document. The API is deliberately small:
whole-value encode/decode remains the serialization path; if nested or dynamic-map path
addressing is needed, it extends this module rather than adding a second format.

Tests: `crates/acc/tests/random_access.rs` (5 pass: spans and required-only rows, single-field
decode, replace including adding an optional field, remove restoring the previous bytes,
in-place width checks). `cargo clippy --offline --all-targets -- -D warnings` is clean.
