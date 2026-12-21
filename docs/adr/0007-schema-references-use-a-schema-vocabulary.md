# 0007 — Schema references travel through a caller-owned schema vocabulary

> **Languages:** English (primary) · [中文](0007-schema-references-use-a-schema-vocabulary.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/schema_vocab.rs` (`SchemaVocab`, `SchemaVocabs`), schema kind 10 (`KIND_REF`) in `crates/acc/src/typed.rs`, tests in `crates/acc/tests/schema_vocab.rs`; wire `VERSION` 7.

## Context

ADR-0006 gave the schema its own compact grammar. A self-containing batch repeats every nested
schema inline; a batch whose schema contains the same compound sub-schema in several places (or
the same schema across many batches on one channel) pays for that tree each time. ADR-0002
already recorded the future shape: a vocabulary/registered-schema table can hoist a repeated
schema, and a schema tree can gain named references through the table mechanism. Map keys already
have a caller-owned, scoped vocabulary (ADR-0003).

## Decision

1. **A reference is schema kind 10, not a new value tag.** `TAG_SCHEMA` (0) still introduces a
   schema value; inside the schema grammar, kind id `10` (`KIND_REF`) is followed by a varint id
   into the declared schema-vocabulary scope. The optional bit (0x80) still works on a struct
   field, so an optional reference is `0x8a + varint id` for required `0x0a + varint id`: two
   bytes. Scalar kinds stay inline (a ref would be two bytes vs one); the encoder only references
   compound nodes (`list`, `map`, `struct`).
2. **Root stays inline; nested nodes may reference.** `Spec::encode_with_schema_vocab` and
   `TypedRecords::encode_with_schema_vocab` write the root schema inline and replace nested
   compound nodes that match a table entry with a reference. The decoder (`*_with_schema_vocab`)
   resolves references anywhere; it also accepts a root reference from a foreign producer.
   Inline-everything remains the fully self-describing form; any reference makes the bytes depend
   on the declared scope table.
3. **Schema vocabulary is caller-owned and scoped.** `SchemaVocab` maps ids to `Spec` trees under
   a `VocabId` scope; `SchemaVocabs` is its out-of-band registry, separate from the map-key
   `Vocabs` registry so key names and schema ids cannot collide. Ids start at 1, 0 is invalid,
   ids never change; `from_specs` is the static table (position + 1, duplicates rejected),
   `intern` is append-only (dedup by schema equality, never renumbers). Table entries are inline
   `Spec` trees validated at registration (depth 64, duplicate field names, at most 64 optional
   fields); a wire ref expands to a finite tree, so recursive schemas are still not expressible.
4. **A reference needs the table to decode.** Decoding `*_with_schema_vocab` without the declared
   scope, with an unknown id, with id 0, or expanding past the depth-64 cap returns an error. The
   plain `Spec::decode` / `TypedRecords::decode` paths reject kind 10 with a clear message; the
   generic wasm decoder refuses schema values and references the same way. Cached bytes carry the
   table snapshot/version rule from ADR-0003.

## Alternatives considered

- **A separate value tag (`TAG_SCHEMA_VOCAB`).** Only needed if a schema reference must stand as a
  generic value outside schema positions; schema references live inside the schema grammar, so
  kind 10 costs no extra tag and no extra byte for inline schemas. Rejected.
- **A leading inline/ref discriminator after tag 0.** Costs one byte on every inline schema;
  kind 10 lives in the kind byte that already exists. Rejected.
- **Sharing the map-key `Vocabs` registry/namespace.** Key names and schema ids would collide
  under one scope; separate table type and registry keep each id space unambiguous. Rejected.
- **Auto-interning every nested node (including scalars).** Scalars would turn from one inline
  byte into a two-byte reference and mutate the table during encoding; the encoder only
  references caller-registered compound entries, and the caller owns table growth. Rejected.

## Consequences

- A repeated nested compound schema costs 2 bytes per occurrence instead of its inline tree; the
  root header stays self-describing unless the producer chooses references.
- `VERSION` 6 → 7; v6 decoders refuse v7 frames and v7 bytes with kind 10 are not decodable
  without the schema vocabulary. Existing inline schemas remain byte-identical apart from the
  version byte.
- Schema and map-key vocabularies are two tables with two registries; a batch that needs both
  would combine the two hints in its own encode/decode path (not part of this change).
