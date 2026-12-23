# Document layout rationale — why the struct layout is this

> **Languages:** English (primary) · [中文](layout-rationale.zh-CN.md)

**Status:** explanatory companion to the normative layout in [wire-format.md](wire-format.md) §5 and the decision in [ADR-0014](../adr/0014-storage-first-value-model.md) §2. It records the alternatives weighed against the chosen layout and why they lost; the layout rules themselves live in the reference.

Layout: `fixed | flags byte | bitmap? | optional fixed | root variant segment | variable cells (required + present optional, declaration order)`.

## Optional field presence: bitmap vs per-field tags vs reserved slots

- **Bitmap (chosen).**
  - Size is `ceil(optional_fields / 8)` bytes: 1 B up to 8 optionals, 8 B at the 64-optional schema cap.
  - Written only when flags bit 0 says some optional is present; an all-absent row pays 1 byte.
- **Per-field tags (protobuf-style), rejected.**
  - Cost is about one field-number byte per present field; the type is in the schema and does not enter the tag.
  - Cheaper than the bitmap only when the present count is below `ceil(N/8)`; at N = 64, 8 present fields break even, and the saving is bounded at a few bytes a row.
  - A fixed field's offset becomes a walk result instead of a schema constant: zero-copy, the offset arithmetic behind `field_span` / `decode_field` / in-place writes, and bounded skip all go.
  - The unknown-field skipping a tag also buys is useless here: an acc struct is schema-strict, unknown fields are errors, nothing is skipped.
- **Reserved slots (every optional keeps its full width, a sentinel marks absence), rejected.**
  - Keeps constant offsets and makes any fixed field writable in place.
  - The row pays the full schema width: 60 optional `u64` columns with one present cost 480 B against 1 + 8 bitmap + 8 value.
  - No universal sentinel: `u8` / `u64` use their full range, so absence needs either domain erosion (NaN-boxing style) or a presence map again.
  - Sparse rows stretch across cache lines and cost scan bandwidth to save a bit test and a bounded (≤64) width sum.
  - Pays only for dense rows with frequent in-place rewrite; not enough against the sparse blow-up.

## Bitmap size: derived, not stored

- The optional count is a schema constant, so `ceil(N/8)` is one too.
- Writing the size into flags would store a derived value that must agree with the schema: one more consistency refusal, and it breaks "no stored sizes".
- Flags bit 0 already carries the on-demand part that matters: no present optional means no bitmap bytes at all.
- Truncating trailing zero bitmap bytes was considered and dropped: it needs a length field and saves at most 7 bytes on an extreme sparse row.

## Presence bits cover optional fields only

- Required variable cells exist in every document and carry no bit.
- The bit on an optional variable cell cannot be dropped: absence differs from a present empty value (`str` `""`, an empty `list` / `map`, a present `variant` `Null` are values; absence is key absence, ADR-0002).
- A zero length cannot tell the two apart.

## Flags byte position: right after the fixed section

- The fixed section's width is a schema constant, so flags, then the bitmap (a schema constant too) and the optional fixed cells start at computed offsets.
- Variable cells are self-delimiting and sit last, bounded by the document/frame end; "sum variable lengths to find flags" never arises.

## Per-region offsets in flags: rejected

- Every region start is already derivable: constants + bitmap for the optional fixed cells, the variant head length for the root variant segment.
- A stored offset costs a varint per region per row.
- The writer must backfill the offsets.
- Any length-changing edit invalidates the later offsets: in-place write and `replace_field` break.
- Decoding adds a consistency check.
- It does not remove the frame walk needed to reach one specific variable cell.
