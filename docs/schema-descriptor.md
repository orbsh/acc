# The JSON descriptor form of a schema

> **Languages:** English (primary) · [中文](schema-descriptor.zh-CN.md)

`Spec` has a JSON-shaped descriptor form: `Spec::to_value()` renders a `Spec` as an `acc::Value` tree (the JSON-boundary tree; render it with `value_to_json_text`) and `Spec::from_value(&Value)` reads it back. This is a display and interchange form, not the wire schema and not JSON Schema. The wire schema is a first-class acc value (`TAG_SCHEMA` tag 0 plus the compact schema grammar in [wire-format.md](internals/wire-format.md)); JSON Schema is the separate `Spec::to_json_schema` / `Spec::from_json_schema` conversion in ADR-0004. The descriptor form exists so a caller can carry a schema as ordinary JSON — for example in a JSON action whose field is named `schema` — without a second binary schema channel.

The conversion is between a `Spec` tree and a JSON value. It does not register names, resolve references or build a schema registry: every node of the tree is written inline.

## Grammar

```text
descriptor := scalar | compound
scalar     := JSON string naming a scalar kind
compound   := JSON object with exactly one kind key (plus optional struct flag)

list        := {"list": descriptor}
map         := {"map": descriptor}
fixed_bytes := {"fixed_bytes": N}          input also accepts {"bytes": N}
vocab       := {"vocab": W}
quant       := {"quant": P}
offset      := {"offset": Base}
vint        := {"vint": W}
struct      := {"struct": [field, ...], "open": true?, "children": string?}
enum        := {"enum": [variant, ...]}
variant     := {"name": string, "type": descriptor}
field       := {"name": string, "type": descriptor, "optional": true?}
```

A top-level descriptor is a string or an object. A compound object must contain exactly one structural key from the table below; any other key is refused (the only exceptions in the parser are the `open` flag and the `children` boundary key, which belong to a struct descriptor). There are no user-defined keys, no `$ref`, no `$defs` and no named-type section: a nested type is another inline descriptor.

## Scalar descriptors

A scalar descriptor is the JSON string in the first column. `to_value()` always writes the canonical name; `from_value()` also accepts the aliases in the third column. The Rust variant and the acc wire schema kind are shown for orientation; the JSON descriptor itself never contains wire kind ids.

| JSON descriptor | Rust `Spec` | Input aliases | Wire kind | Notes |
|---|---|---|---|---|
| `"null"` | `Spec::Null` | — | 0 | no payload, fixed width 0 |
| `"bool"` | `Spec::Bool` | — | 1 | fixed width 1 |
| `"u8"` | `Spec::U8` | — | 2 | fixed width 1 |
| `"u16"` | `Spec::U16` | — | 3 | fixed width 2 |
| `"u32"` | `Spec::U32` | — | 4 | fixed width 4 |
| `"u64"` | `Spec::U64` | `"uint"` | 5 | fixed width 8 |
| `"i8"` | `Spec::I8` | — | 6 | fixed width 1 |
| `"i16"` | `Spec::I16` | — | 7 | fixed width 2 |
| `"i32"` | `Spec::I32` | — | 8 | fixed width 4 |
| `"i64"` | `Spec::I64` | `"int"` | 9 | fixed width 8 |
| `"f32"` | `Spec::F32` | — | 10 | fixed width 4 |
| `"f64"` | `Spec::F64` | `"float"` | 11 | fixed width 8 |
| `{"fixed_bytes": N}` | `Spec::FixedBytes(N)` | `{"bytes": N}` | 12 | fixed raw bytes, width `N` (must be at least 1 and fit `usize`) |
| `"uuid4"` | `Spec::Uuid4` | — | 13 | fixed width 16 |
| `"uuid7"` | `Spec::Uuid7` | — | 14 | fixed width 16 |
| `{"vocab": W}` | `Spec::Vocab(W)` | — | 15 | `u8` width, one of 1, 2, 4, 8, 16 |
| `{"quant": P}` | `Spec::Quant(P)` | — | 16 | `u8` decimal-place count; fixed i64 value, width 8 |
| `{"offset": Base}` | `Spec::Offset(Base)` | — | 17 | signed `i64` base; logical value is an i64, wire width 4 |
| `{"vint": W}` | `Spec::Vint(W)` | — | 18 | `u8` width, one of 2, 4, 8 |
| `"str"` | `Spec::Str` | — | 19 | variable-length UTF-8 text |
| `"bytes"` | `Spec::Bytes` | — | 20 | variable-length raw bytes; `{"bytes": N}` above is the fixed-width form, so the string and object forms are different kinds |
| `"variant"` | `Spec::Variant` | `"dyn"` | 25 | schema-less variant value; this is the schema-less root |
| — | `Spec::Enum` (see below) | — | 24 | closed tagged union: 1..=65536 named variants with payload descriptors |
| — | `Spec::Struct` (see below) | — | 23 | named fields in declaration order |
| — | `Spec::List`, `Spec::Map` (see below) | — | 21, 22 | recursive compound descriptors |

Wire kind 26 (`ref`) has no descriptor form: it is a schema-vocabulary reference created by an encoder at wire time, not a node of a concrete `Spec` tree. A descriptor writes the referenced subtree inline.

## Compound descriptors

`{"list": D}` is `Spec::List` of the element descriptor `D`; `{"map": V}` is `Spec::Map` keyed by strings with value descriptor `V`. The inner descriptor can be any descriptor, including another compound. `list<null>` is refused by schema validation: a zero-width element has no per-element bytes for the payload length to count.

`{"enum": [{"name": "Unit", "type": "null"}, {"name": "Named", "type": {"struct": [...]}}, ...]}` is `Spec::Enum`: 1..=65536 variants, non-empty unique names, each with any payload descriptor (a unit variant uses `"null"`). `to_json_schema()` refuses an enum because the accepted JSON Schema subset has no closed tagged union.

The wrapper objects take integer parameters of the types shown in the table (`vocab`, `quant` and `vint` must fit `u8`; `offset` must be a signed integer; `fixed_bytes` width must fit `usize`). Their width/range rules are the same when the schema is encoded for the wire.

## Struct descriptors

```json
{
  "struct": [
    {"name": "slot", "type": "str"},
    {"name": "price", "type": "i64", "optional": true}
  ],
  "open": true
}
```

- `"struct"` must be an array of field objects; an empty array is accepted only when `"children"` is present.
- Each field object accepts only `"name"`, `"type"` and `"optional"`. `"name"` (a string) and `"type"` (a descriptor) are required; `"optional"` is a boolean and defaults to `false`. Unknown keys, a missing name/type, or a non-object item is refused.
- Field order is the array order. That order is the declaration order used by the schema and the wire layout; it is not sorted.
- Field names must be unique within one struct. A struct has at most 64 optional fields (the presence bitmap is a `u64`).
- `"open": true` allows the struct document's open root variant segment (extra keys at the root); it defaults to `false`, and a non-boolean value is refused. `to_value()` writes `"open": true` only when the flag is set.
- `"children": "<key>"` declares a self-recursive children block (ADR-0020): a non-empty boundary key string naming the children array in `acc::Value` maps and JSON text objects (default `"children"`). A field with the same name is refused. The child node schema is this struct itself. `to_value()` writes the key only when the block is declared.
- A struct needs at least one declared field unless it declares a children block. A schema-less root is `"variant"`, not an empty struct.
- `"optional": true` is written by `to_value()` only for optional fields; required fields omit the key.

The descriptor describes the `Spec` tree. A consumer can impose a further root requirement: for example `TypedRecords` requires its top-level schema to be a struct, and a consumer carrying a schema in a JSON action may require the same.

## Limits and errors

- Nesting is limited to `MAX_DEPTH = 64` in both directions; exceeding it is an error.
- `Spec::to_value()` refuses an invalid struct (no fields without children, duplicate names, a field colliding with the children key, more than 64 optional fields) and an over-depth tree.
- `Spec::from_value()` refuses a top-level value that is neither a string nor an object, an unknown scalar or compound kind, an object that does not name exactly one kind, wrong parameter JSON types/ranges, malformed struct field objects, duplicate field names, an empty struct without children, `children` on a non-struct descriptor, and non-boolean `open`/`optional`.
- Schema validation (the same rules used before wire encoding) also refuses `fixed_bytes` width 0, out-of-range `vocab`/`vint` widths and `list<null>`.

## Examples

Common field kinds, including an optional field, a list, a map, a nested struct, a UUID and a variant:

```json
{
  "struct": [
    {"name": "slot", "type": "str"},
    {"name": "price", "type": "str"},
    {"name": "count", "type": "i64"},
    {"name": "active", "type": "bool"},
    {"name": "note", "type": "str", "optional": true},
    {"name": "tags", "type": {"list": "str"}},
    {"name": "scores", "type": {"map": "f64"}},
    {"name": "meta", "type": "variant"},
    {"name": "owner", "type": {"struct": [
      {"name": "id", "type": "uuid4"},
      {"name": "name", "type": "str"}
    ]}}
  ]
}
```

Wrapper and binary kinds:

```json
{
  "struct": [
    {"name": "small", "type": {"vint": 2}},
    {"name": "ratio", "type": {"quant": 4}},
    {"name": "at", "type": {"offset": 1700000000}},
    {"name": "category", "type": {"vocab": 2}},
    {"name": "digest", "type": {"fixed_bytes": 16}},
    {"name": "blob", "type": "bytes"}
  ]
}
```

The canonical output of `to_value()` uses `"i64"`, `"u64"`, `"f64"`, `"variant"` and `{"fixed_bytes": N}`; the input aliases (`"int"`, `"uint"`, `"float"`, `"dyn"`, `{"bytes": N}`) parse to the same `Spec` and come back canonical.

## Reading and writing it from Rust

```rust
use acc::Value;

let descriptor = Value::Map(vec![(
    "struct".into(),
    Value::List(vec![
        Value::Map(vec![
            ("name".into(), Value::Str("slot".into())),
            ("type".into(), Value::Str("str".into())),
        ]),
        Value::Map(vec![
            ("name".into(), Value::Str("price".into())),
            ("type".into(), Value::Str("str".into())),
        ]),
    ]),
)]);
let spec = acc::Spec::from_value(&descriptor)?;
let canonical = spec.to_value()?;
```

The descriptor is not encoded as JSON on the wire: `Spec` and `TypedRecords` encode the compact schema grammar with `TAG_SCHEMA = 0`. `to_value()`/`from_value()` are the boundary for JSON files, JSON actions and inspection, not an alternate wire form. JSON Schema (`Spec::to_json_schema` / `Spec::from_json_schema`) is a third form with a different shape (`type`, `properties`, `required`, `x-acc-order`, `x-acc-kind`); do not substitute it for this descriptor.
