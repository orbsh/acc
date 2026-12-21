# 0004 — JSON Schema 是 acc schema 树的交换表示

> **语言：** [English](0004-json-schema-is-an-interchange.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`crates/acc/src/json_schema.rs`（`Spec::to_json_schema`、`Spec::from_json_schema`），测试在 `crates/acc/tests/json_schema.rs`；落地时 wire 不变（`VERSION` 为 5；后来 ADR-0006 把 wire 升到 6）。

## 背景

acc 的 schema 树（`Spec`，ADR-0002）是记录批形状的主定义：它用 acc 自己写，可以任意嵌套，随数据一起走。别的工具说 JSON Schema。用户要求双向转换、含嵌套 schema，同时不能让 JSON Schema 变成定义，也不能把它的限制带回二进制格式。

JSON Schema 和 `Spec` 的差异必须由转换器明文处理而不是掩盖：object 不承载字段顺序，`integer` 不区分有无符号，object 默认开放，而且词汇表远大于 acc 实现的结构类型（pattern、enum、`$ref`、union、数值范围）。

## 决定

1. **JSON Schema 是交换表示，不是 schema 的真相来源。** API 是 `Spec::to_json_schema() -> Result<Value, Error>` 和 `Spec::from_json_schema(&Value) -> Result<Spec, Error>`。导出返回整棵树的 JSON Schema 值（`$schema` 信封由调用方加）；导入返回 `Spec`。双向都保留嵌套——嵌套 struct、list、map 变成嵌套的 object/array/additionalProperties schema 再变回来。
2. **导出映射。** `null`/`bool`/`str` → `{"type": "null"|"boolean"|"string"}`；`int` → `{"type": "integer"}`；`uint` → `{"type": "integer", "x-acc-kind": "uint"}`；`float` → `{"type": "number"}`；`dynamic` → `true`；`list T` → `{"type": "array", "items": <T>}`；`map T` → `{"type": "object", "additionalProperties": <T>}`；`struct` → `{"type": "object", "properties": {...}, "required": [...], "additionalProperties": false, "x-acc-order": [...]}`，`required` 按声明顺序列出非可选字段。
3. **两个扩展关键字承载 JSON Schema 表达不了的信息。** `x-acc-order` 是 struct 字段的声明顺序（JSON Schema 的 object 不排序 properties，没有它往返会重排字段）。整数的 `x-acc-kind` 为 `"uint"` 表示无符号字段（`"int"` 或缺失为有符号）。两个关键字由导出写出、导入识别；不存在其他扩展。
4. **导入只接受文档化的结构子集。** 布尔 `true`、`{}`（或只有注释关键字的对象）→ `dynamic`；`{"type": "null"|"boolean"|"integer"|"number"|"string"}` → 对应标量；`{"type": "array", "items": <schema>}` → `list`；无 `properties` 的 `{"type": "object", "additionalProperties": <schema|true>}` → `map`（`true` 或无 `additionalProperties` → `map dynamic`）；闭合 `additionalProperties`（`false` 或缺省）且带 `properties` 的 `{"type": "object", ...}` → `struct`，`required` 标出非可选字段，`x-acc-order` 给出字段顺序（没有它时退回 properties 对象的迭代顺序——在默认 serde_json map 下按字母排序）。注释关键字（`$schema`、`$id`、`$comment`、`title`、`description`、`examples`、`default`、`readOnly`、`writeOnly`、`deprecated`、`format`）忽略。
5. **不支持的构造报错，不悄悄丢弃。** 其他任何关键字（包括 `pattern`、`enum`、`const`、`minimum`、`$ref`、`$defs`、`oneOf`/`anyOf`/`allOf`、`prefixItems`/元组 `items`）、数组形式的 union `type`、布尔 `false` schema、同时声明 `properties` 的开放 object（`additionalProperties` 既非 false 也缺省）、无 `items` 的 array、`required` 名字不在 `properties`、非法的 `x-acc-order` 或未知 `x-acc-kind` 全部报错。`Spec` 是结构类型；接受它执行不了的约束等于无声丢信息。
6. **深度上限同样适用。** 两个方向都执行与线上一致的 `MAX_DEPTH = 64` 嵌套上限（ADR-0002）；`$ref` 递归 schema 仍不可表达。
7. **落地时 wire 不变。** 转换器是 `Spec` 上的纯函数，不改任何编码字节（当时 `VERSION` 为 5；后来 ADR-0006 把 wire 升到 6）。

## 考虑过的替代方案

- **让 JSON Schema 当 schema 定义（或作为主要输入）。** 否决：JSON object 的顺序没有语义，符号性和闭合性仍要扩展，而且大量断言关键字无法被 acc 的结构 schema 执行。acc 的树仍是主形态；JSON Schema 是通往其他工具链的桥。
- **接受所有 JSON Schema 关键字、忽略表达不了的部分。** 否决：看起来比数据契约更强的 schema 是谎言；拒绝才能让损失可见。
- **用 `format: int64`/`uint64` 代替 `x-acc-kind`。** `format` 也是自由注解，但它把宽度和符号性混在一起，也没有自己的往返约定；显式的 `x-acc-kind` 没有歧义。
- **依赖 `properties` 顺序代替 `x-acc-order`。** JSON Schema 处理器（以及 serde_json 默认 `BTreeMap` map）会排序键；依赖对象顺序会让往返取决于解析器。扩展把顺序写明。

## 后果

- 任何 JSON Schema 工具都能读出的导出 schema，用于文档化或校验 JSON 投影；二进制线上保持位置化、无 tag 的编码。
- 保留导出器扩展时，acc schema → JSON Schema → acc 无损；没有 `x-acc-order` 时字段顺序退回 properties 顺序，导入器对此有文档。
- 手写 JSON Schema 只有结构化的闭合 schema 能进入 acc；更丰富的 JSON Schema 文档必须先简化，错误会指出被拒绝的关键字或形状。
