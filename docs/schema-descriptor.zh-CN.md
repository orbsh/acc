# schema 的 JSON 描述符形态

> **语言：** [English](schema-descriptor.md)（主版本） · 中文

`Spec` 有一种 JSON 形状的描述符形态：`Spec::to_value()` 把 `Spec` 渲染成 `acc::Value` 树（JSON 边界树，用 `value_to_json_text` 写出文本），`Spec::from_value(&Value)` 读回来。它是显示和交换形态，不是线上 schema，也不是 JSON Schema。线上 schema 是一等 acc 值（`TAG_SCHEMA` tag 0 加紧凑 schema 语法，见 [wire-format.zh-CN.md](internals/wire-format.zh-CN.md)）；JSON Schema 是 ADR-0004 里另一套 `Spec::to_json_schema` / `Spec::from_json_schema` 转换。描述符形态的用途是让调用方把 schema 当作普通 JSON 携带——例如 JSON 动作里一个名为 `schema` 的字段——不需要第二条二进制 schema 通道。

转换发生在 `Spec` 树和 JSON 值之间。它不注册名字、不解析引用、不建立 schema 注册表：树的每个节点都内联写出。

## 语法

```text
descriptor := scalar | compound
scalar     := JSON 字符串，命名一个标量 kind
compound   := JSON 对象，恰好含一个 kind 键（struct 另有可选标志）

list        := {"list": descriptor}
map         := {"map": descriptor}
fixed_bytes := {"fixed_bytes": N}          输入也接受 {"bytes": N}
vocab       := {"vocab": W}
quant       := {"quant": P}
offset      := {"offset": Base}
vint        := {"vint": W}
struct      := {"struct": [field, ...], "open": true?, "children": string?}
enum        := {"enum": [variant, ...]}
variant     := {"name": string, "type": descriptor}
field       := {"name": string, "type": descriptor, "optional": true?}
```

顶层描述符是字符串或对象。对象必须只含下表中的一个结构键；其他键一律拒收（解析器唯一的例外是 `open` 标志和 `children` 边界键，它们属于 struct 描述符）。没有自定义键、没有 `$ref`、没有 `$defs`、没有命名类型区：嵌套类型就是另一个内联描述符。

## 标量描述符

标量描述符是第一列的 JSON 字符串。`to_value()` 总写规范名；`from_value()` 也接受第三列的别名。Rust 变体和 acc 线上 schema kind 仅用于对照；JSON 描述符本身从不携带线上 kind id。

| JSON 描述符 | Rust `Spec` | 输入别名 | 线上 kind | 说明 |
|---|---|---|---|---|
| `"null"` | `Spec::Null` | — | 0 | 无载荷，定宽 0 |
| `"bool"` | `Spec::Bool` | — | 1 | 定宽 1 |
| `"u8"` | `Spec::U8` | — | 2 | 定宽 1 |
| `"u16"` | `Spec::U16` | — | 3 | 定宽 2 |
| `"u32"` | `Spec::U32` | — | 4 | 定宽 4 |
| `"u64"` | `Spec::U64` | `"uint"` | 5 | 定宽 8 |
| `"i8"` | `Spec::I8` | — | 6 | 定宽 1 |
| `"i16"` | `Spec::I16` | — | 7 | 定宽 2 |
| `"i32"` | `Spec::I32` | — | 8 | 定宽 4 |
| `"i64"` | `Spec::I64` | `"int"` | 9 | 定宽 8 |
| `"f32"` | `Spec::F32` | — | 10 | 定宽 4 |
| `"f64"` | `Spec::F64` | `"float"` | 11 | 定宽 8 |
| `{"fixed_bytes": N}` | `Spec::FixedBytes(N)` | `{"bytes": N}` | 12 | 定长原始字节，宽度 `N`（至少 1 且装进 `usize`） |
| `"uuid4"` | `Spec::Uuid4` | — | 13 | 定宽 16 |
| `"uuid7"` | `Spec::Uuid7` | — | 14 | 定宽 16 |
| `{"vocab": W}` | `Spec::Vocab(W)` | — | 15 | `u8` 宽度，取值 1、2、4、8、16 |
| `{"quant": P}` | `Spec::Quant(P)` | — | 16 | `u8` 小数位数；定宽 i64 值，宽 8 |
| `{"offset": Base}` | `Spec::Offset(Base)` | — | 17 | 有符号 `i64` 基准；逻辑值是 i64，线上宽 4 |
| `{"vint": W}` | `Spec::Vint(W)` | — | 18 | `u8` 宽度，取值 2、4、8 |
| `"str"` | `Spec::Str` | — | 19 | 变长 UTF-8 文本 |
| `"bytes"` | `Spec::Bytes` | — | 20 | 变长原始字节；上面的 `{"bytes": N}` 是定宽形态，字符串与对象是不同 kind |
| `"variant"` | `Spec::Variant` | `"dyn"` | 25 | 无 schema 的 variant 值；这就是无 schema 根 |
| — | `Spec::Enum`（见下） | — | 24 | 闭集带标签联合：1..=65536 个命名变体，各带载荷描述符 |
| — | `Spec::Struct`（见下） | — | 23 | 按声明顺序命名的字段 |
| — | `Spec::List`、`Spec::Map`（见下） | — | 21、22 | 递归复合描述符 |

线上 kind 26（`ref`）没有描述符形态：它是编码器在线上生成的 schema 词表引用，不是具体 `Spec` 树的节点。描述符把被引用的子树内联写出。

## 复合描述符

`{"list": D}` 是元素描述符为 `D` 的 `Spec::List`；`{"map": V}` 是字符串键、值描述符为 `V` 的 `Spec::Map`。内层描述符可以是任意描述符，包括另一个复合描述符。`list<null>` 被 schema 校验拒收：零宽元素没有可被载荷长度计数的逐元素字节。

`{"enum": [{"name": "Unit", "type": "null"}, {"name": "Named", "type": {"struct": [...]}}, ...]}` 是 `Spec::Enum`：1..=65536 个非空唯一名字的变体，各带任意载荷描述符（unit 变体用 `"null"`）。`to_json_schema()` 拒绝 enum，因为接受的 JSON Schema 子集没有闭集带标签联合。

包装对象接收表中的整数参数（`vocab`、`quant`、`vint` 必须装进 `u8`；`offset` 必须是有符号整数；`fixed_bytes` 宽度必须装进 `usize`）。它们的宽度/范围规则与 schema 编码到线上时相同。

## Struct 描述符

```json
{
  "struct": [
    {"name": "slot", "type": "str"},
    {"name": "price", "type": "i64", "optional": true}
  ],
  "open": true
}
```

- `"struct"` 必须是字段对象数组；只有带 `"children"` 时才接受空数组。
- 每个字段对象只接受 `"name"`、`"type"`、`"optional"`。`"name"`（字符串）和 `"type"`（描述符）必填；`"optional"` 是布尔，默认 `false`。未知键、缺 name/type、非对象项都拒收。
- 字段顺序就是数组顺序。这个顺序是 schema 与线上布局使用的声明顺序，不排序。
- 同一个 struct 内字段名必须唯一。一个 struct 至多 64 个 optional 字段（presence bitmap 是 `u64`）。
- `"open": true` 允许 struct 文档的开放根 variant 段（根上额外的键）；默认 `false`，非布尔拒收。`to_value()` 只在置位时写 `"open": true`。
- `"children": "<key>"` 声明自递归的 children 块（ADR-0020）：一个非空的边界键字符串，命名 `acc::Value` map 与 JSON text 对象里的子级数组（默认 `"children"`）。与键同名的字段拒收。子节点 schema 就是这个 struct 自己。`to_value()` 只在声明了该块时写这个键。
- struct 至少要有一个声明字段，除非声明了 children 块。无 schema 根用 `"variant"`，不是空 struct。
- `to_value()` 只对 optional 字段写 `"optional": true`；必填字段省略这个键。

描述符描述的是 `Spec` 树。消费方可以追加根要求：例如 `TypedRecords` 要求顶层 schema 是 struct，在 JSON 动作里携带 schema 的消费方也可以要求同一件事。

## 限制与错误

- 两个方向的嵌套深度上限都是 `MAX_DEPTH = 64`；超出即错误。
- `Spec::to_value()` 拒收无效 struct（无 children 时没有字段、重复名字、字段与 children 键冲突、超过 64 个 optional 字段）和超深树。
- `Spec::from_value()` 拒收非字符串非对象的顶层值、未知标量或复合 kind、没有恰好命名一个 kind 的对象、参数 JSON 类型/范围错误、畸形 struct 字段对象、重复字段名、无 children 的空 struct、非 struct 描述符上的 `children`、非布尔的 `open`/`optional`。
- schema 校验（线上编码前使用的同一套规则）还拒收 `fixed_bytes` 宽度 0、越界的 `vocab`/`vint` 宽度以及 `list<null>`。

## 示例

常见字段类型，包含 optional、list、map、嵌套 struct、UUID 和 variant：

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

包装与二进制类型：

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

`to_value()` 的规范输出使用 `"i64"`、`"u64"`、`"f64"`、`"variant"` 和 `{"fixed_bytes": N}`；输入别名（`"int"`、`"uint"`、`"float"`、`"dyn"`、`{"bytes": N}`）解析成同一个 `Spec`，写回时变成规范形式。

## 在 Rust 中读写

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

描述符不会在线上按 JSON 编码：`Spec` 和 `TypedRecords` 编码的是带 `TAG_SCHEMA = 0` 的紧凑 schema 语法。`to_value()`/`from_value()` 是 JSON 文件、JSON 动作和查看用途的边界，不是另一种线上形态。JSON Schema（`Spec::to_json_schema` / `Spec::from_json_schema`）是第三种、形状不同的形态（`type`、`properties`、`required`、`x-acc-order`、`x-acc-kind`）；不要拿它替代这个描述符。
