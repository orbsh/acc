# ADRs

> **Languages:** English (primary) · [中文](README.zh-CN.md)

- [0001 — The format is its own project](0001-the-format-is-its-own-project.md)
- [0002 — A record batch carries its schema, and the schema is acc](0002-record-batches-carry-their-schema.md)
- [0003 — Names travel through a caller-owned vocabulary](0003-names-travel-through-a-vocabulary.md)
- [0004 — JSON Schema is an interchange for the acc schema tree](0004-json-schema-is-an-interchange.md)
- [0005 — The generic decoder lives with the format; the fluxen inspector stays in fluxen](0005-the-generic-decoder-lives-with-the-format.md)
- [0006 — The schema is a first-class tagged value with its own encoding](0006-schema-is-a-tagged-compact-value.md)
- [0007 — Schema references travel through a caller-owned schema vocabulary](0007-schema-references-use-a-schema-vocabulary.md)
- [0008 — Transparent bytes, ordered maps, and caller-supplied schema rows](0008-transparent-bytes-ordered-maps-and-schema-rows.md)
- [0009 — Random field access lives in the core crate](0009-random-field-access-stays-in-core.md)
- [0010 — Dynamic values can be fields or roots](0010-dynamic-values-as-fields-and-roots.md)
- [0011 — One unsigned varint: prefix-monotonic, byte order equals value order](0011-one-prefix-monotonic-varint.md)
- [0012 — A map key carries its own form: vocabulary id or inline string](0012-per-entry-map-key-form.md)
- [0013 — The generic value head carries the payload length](0013-generic-value-head-carries-length.md)
- [0014 — Storage-first value model: okm's types in one document layout](0014-storage-first-value-model.md)

## Moved from okm (value/encoding decisions)

- [0004-value-side-and-wrappers.md](okm/0004-value-side-and-wrappers.md)
- [0012-object-model-and-field-dictionary.md](okm/0012-object-model-and-field-dictionary.md)
- [0018-storage-values-native-not-serialized-text.md](okm/0018-storage-values-native-not-serialized-text.md)
- [0032-vocab-categorical-values.md](okm/0032-vocab-categorical-values.md)
- [0057-the-dynamic-segment-gets-a-block-table.md](okm/0057-the-dynamic-segment-gets-a-block-table.md)
- [0060-the-entry-header-is-one-byte.md](okm/0060-the-entry-header-is-one-byte.md)
- [0092-the-declared-payload-is-a-typed-column.md](okm/0092-the-declared-payload-is-a-typed-column.md)
- [0093-value-encoding-v2-merged-acc-document.md](okm/0093-value-encoding-v2-merged-acc-document.md)
