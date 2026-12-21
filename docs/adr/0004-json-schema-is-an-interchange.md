# 0004 — JSON Schema is an interchange for the acc schema tree

> **Languages:** English (primary) · [中文](0004-json-schema-is-an-interchange.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/json_schema.rs` (`Spec::to_json_schema`, `Spec::from_json_schema`), tests in `crates/acc/tests/json_schema.rs`; no wire change when it landed (`VERSION` was 5; ADR-0006 later moved the wire to 6).

## Context

The acc schema tree (`Spec`, ADR-0002) is the primary definition of a record batch's shape: it is written in acc itself, nests arbitrarily and travels with the data. Other tools speak JSON Schema. Users asked for a conversion in both directions, including nested schemas, without JSON Schema becoming the definition or leaking its limitations back into the binary format.

JSON Schema differs from `Spec` in ways a converter must state rather than paper over: objects carry no field order, `integer` does not distinguish signed from unsigned, objects are open by default, and the vocabulary is far wider (patterns, enums, `$ref`, unions, numeric bounds) than the structural typing acc implements.

## Decision

1. **JSON Schema is an interchange, not a schema source of truth.** The API is `Spec::to_json_schema() -> Result<Value, Error>` and `Spec::from_json_schema(&Value) -> Result<Spec, Error>`. Export returns a JSON Schema value for the whole tree (the caller owns any `$schema` envelope); import returns a `Spec`. Nesting is preserved in both directions — a nested struct, list or map becomes a nested object/array/additionalProperties schema and back.
2. **Export mapping.** `null`/`bool`/`str` → `{"type": "null"|"boolean"|"string"}`; `int` → `{"type": "integer"}`; `uint` → `{"type": "integer", "x-acc-kind": "uint"}`; `float` → `{"type": "number"}`; `dynamic` → `true`; `list T` → `{"type": "array", "items": <T>}`; `map T` → `{"type": "object", "additionalProperties": <T>}`; `struct` → `{"type": "object", "properties": {...}, "required": [...], "additionalProperties": false, "x-acc-order": [...]}` with `required` listing the non-optional fields in declaration order.
3. **Two extension keywords carry what JSON Schema cannot.** `x-acc-order` is the declaration order of a struct's fields (JSON Schema objects do not order properties; without it a round trip would reorder them). `x-acc-kind` on an integer is `"uint"` for an unsigned field (`"int"` or absent is signed). Both are emitted by export and understood by import; no other extension exists.
4. **Import accepts the documented structural subset.** Boolean `true`, `{}` (or an object with only annotations) → `dynamic`; `{"type": "null"|"boolean"|"integer"|"number"|"string"}` → the corresponding scalar; `{"type": "array", "items": <schema>}` → `list`; `{"type": "object", "additionalProperties": <schema|true>}` with no `properties` → `map` (`true` or missing `additionalProperties` → `map dynamic`); `{"type": "object", "properties": {...}}` with closed additional properties (`false` or absent) → `struct`, with `required` marking the non-optional fields and `x-acc-order` giving field order (without it, the properties object's iteration order is the fallback — alphabetically sorted under serde_json's default map). Annotation keywords (`$schema`, `$id`, `$comment`, `title`, `description`, `examples`, `default`, `readOnly`, `writeOnly`, `deprecated`, `format`) are ignored.
5. **Unsupported constructs are errors, not silent drops.** Any other keyword (including `pattern`, `enum`, `const`, `minimum`, `$ref`, `$defs`, `oneOf`/`anyOf`/`allOf`, `prefixItems`/tuple `items`), a union `type` array, the boolean `false` schema, an open object that also declares `properties` (`additionalProperties` neither `false` nor absent), an array without `items`, a required name absent from `properties`, a malformed `x-acc-order` or unknown `x-acc-kind` all return an error. `Spec` is structural typing; accepting a constraint it cannot enforce would lose information silently.
6. **Depth cap applies.** Conversion enforces the same `MAX_DEPTH = 64` nesting limit as the wire (ADR-0002) in both directions; recursive schemas via `$ref` remain unrepresentable.
7. **No wire change at landing.** The converter is a pure function on `Spec`; it changed no encoding bytes (`VERSION` was 5 then; ADR-0006 later moved the wire to 6).

## Alternatives considered

- **Make JSON Schema the schema definition (or accept it as primary input).** Rejected: JSON object order is not semantic, signedness and closedness need extensions anyway, and the wide assertion vocabulary cannot be enforced by acc's structural schema. acc's tree stays primary; JSON Schema is the bridge to other toolchains.
- **Accept every JSON Schema keyword and ignore what cannot be represented.** Rejected: a schema that looks stronger than the data contract is a lie; refusing makes the loss visible.
- **Use `format: int64`/`uint64` instead of `x-acc-kind`.** `format` values are free-form annotations too, but they conflate width with signedness and carry no round-trip convention of their own; the explicit `x-acc-kind` keyword is unambiguous.
- **Rely on `properties` order instead of `x-acc-order`.** JSON Schema processors (and serde_json's default `BTreeMap` map) sort keys; relying on object order would make round trips depend on the parser. The extension states the order.

## Consequences

- Any JSON Schema tool can consume an exported schema for documentation or validation of the JSON projection, while the binary wire keeps its positional, tag-free encoding.
- Converting an acc schema to JSON Schema and back is lossless when the exporter's extensions are kept; without `x-acc-order` the field order falls back to the properties order, which the importer documents.
- A schema written by hand in JSON Schema enters acc only if it is structural and closed; richer JSON Schema documents must be simplified first, and the error names the refused keyword or shape.
