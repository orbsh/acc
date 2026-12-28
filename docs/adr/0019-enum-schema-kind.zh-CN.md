# 0019 —— 闭集 `enum` schema kind 与整齐的 kind 编号

> **语言：** [English](0019-enum-schema-kind.md)（主版本） · 中文

**状态：** Accepted（2026-12-28）——已落地：`Spec::Enum`、kind 24（variant 25、ref 26）、`VERSION` 11、标签/单元格编解码、描述符/JSON 文本、`AccTyped` enum derive、`crates/acc/tests/enum_kind.rs`、`acc-wasm` 重建（`v0.11.0`）。
**日期：** 2026-12-28

## 背景

v10 的 schema kind 0..25 没有闭集带标签联合。`variant`（kind 24）是自描述值（`acc::Value`）：每个值自带类型 nibble 和载荷长度，schema 没有变体表；`struct` 的开放根 variant 段（`Spec::Struct { open: true }`）是开放的附加字段 map，不是闭集变体集。闭集 enum 只存在于声明的 `AccWire` 层（`crates/acc_derive/src/wire.rs`：一个 `u8` 变体索引，或对 newtype 包 `Fields` 变体用 `#[acc(packed)]` 位压缩标签），它的 schema 在带外，也没有 v10 文档布局（定宽段、presence bitmap、随机访问）。

因此 schema 驱动的文档（`AccTyped`、`Spec` + `encode_value_with_spec`）无法声明 enum 字段：`AccTyped` 拒绝 enum（只接受 `Data::Struct`），字段类型没有 `TypedCell` impl 就编译不过；绕法是存 `acc::Value`（`variant` 单元格：逐值类型头加长度，没有闭集变体表）或手写 `TypedCell`，schema 里写 `bytes`/`variant`，内部藏一个私有标签字节。

typed 文档需要闭集变体 kind：schema 声明的变体表、由 schema 控制的变体标签、与其他 kind 相同的文档布局规则，且没有 enum 时零开销。用户 2026-12-28 裁决：加 `enum` schema kind，重排现有 kind 编号保持表格整齐，不为了兼容 v10 把它追加到末尾；非 enum 情形保持逐字节零额外开销。

## 决定

1. **新 kind `enum` 放 24，变长 kind 重编号。** 定宽 kind 保持 0..17（`null` 0 … `offset` 17）。变长 kind 变为 18 `vint`、19 `str`、20 `bytes`、21 `list`、22 `map`、23 `struct`、24 `enum`、25 `variant`、26 `ref`。`variant` 24 → 25、`ref` 25 → 26；enum kind 与结构类 kind 相邻而不是塞在末尾。wire `VERSION` 10 → 11；不做兼容垫片，v10 帧按版本字节和重编号后的 kind 号直接拒收。

2. **`Spec::Enum { variants: Vec<EnumVariant> }`、`EnumVariant { name: String, ty: Spec }`。** 变体数 1..=65536；变体名非空且唯一；每个变体的载荷是任意 `Spec`——unit 变体是 `Spec::Null`（宽度 0，无载荷字节），newtype 变体是载荷类型的 schema，命名或元组变体是 `Spec::Struct`（命名字段保留原名；元组字段用 `f0`、`f1`……）。变体名只存在于 schema；线上按索引识别变体。schema 的 64 层深度上限适用于变体子树。

3. **kind 24 的 schema 语法：** `variant_count` vint（1..=65536），随后每个变体 `[name len vint][UTF-8]` 加嵌套载荷 schema。标签宽度由变体数推出：count ≤ 256 为 1 字节，257..=65536 为 2 字节大端。标签是定宽大端无符号整数（沿用定宽 kind 规则）；`Options` 不改变它；标签 ≥ count 报错。

4. **值单元格：** `[tag][所选变体的载荷单元格]`。载荷单元格按所选变体的 schema 单元格规则：定宽载荷在标签后写原始字节，变长载荷写它自己的自定界单元格（如嵌套 `struct` = `[payload_len][document]`、`str` = 长度加 UTF-8、`vint` 原样）。enum 单元格不再额外套一层长度；标签选定载荷 schema，而载荷单元格自定界或定宽。unit 变体（`Spec::Null`）只有标签。

5. **位置与零开销。** `enum` 是变长 kind。根 schema 为 `enum` 的文档是退化布局：只有 enum 单元格字节，没有 flags 字节、presence bitmap 和分区。作为 struct 字段：required enum 进变长格（结构体变为 flexible，变长段非空时 flags 字节 bit 1 置位；不占 presence bitmap 位）；optional enum 占共享 presence bitmap 的一位，present 写 enum 单元格，absent 零字节。不含 enum 字段的结构体布局与字节与 v10 完全一致（无标签、不占位、flags/bitmap 不变）；唯一全局差异是帧的 `VERSION` 字节 10 → 11。

6. **周边表面。** `Spec::to_value` / `from_value` 把 enum 描述符拼成 `{"enum": [{"name": "...", "type": <descriptor>}, ...]}`；空表、重名、畸形条目拒收。`to_json_schema` 拒绝 `Spec::Enum`（接受的 JSON Schema 子集没有闭集带标签联合；`from_json_schema` 继续拒绝 `oneOf`/`enum`/`const`）。直接 JSON 文本把 enum 拼成只有一个键的对象，键是变体名、值是载荷（`{"Name": <payload>}`，unit 用 `{"Name": null}`）；未知、重复和多余键拒收。

7. **`AccTyped` derive 支持 enum。** derive 接受 `Data::Enum`，为 enum 生成 `TypedCell` 与 `TypedDocument`（根文档就是 enum 单元格字节）；unit、newtype、命名字段、元组变体按决定 2 映射（元组字段成为 `Spec::Struct` 的 `f0`、`f1`……字段；enum 变体字段不能是 `Option<T>`，应把 enum 字段包成可选）。泛型仍不支持；enum 上的 `#[acc(open)]` 是编译错误；`Option<E>` 字段按普通 optional 规则。字段类型映射通过 `TypedCell::typed_spec` 解析 enum 类型（得到 `Spec::Enum`）。`Options` 不影响 enum 标签。

8. **`AccWire` 不变。** 它声明层的 enum 编码（一个 `u8` 变体索引、`#[acc(packed)]` 位压缩标签）保持原样；新 kind 是 schema 驱动的对应物，服务于 `Spec`/`AccTyped` 文档。

## 为什么不

- **把 `enum` 追加到 kind 26、保留 v10 编号。** kind 表会把 enum 留在远离结构类邻居的位置并永久占着这个号；1.0 之前的兼容边界是 wire `VERSION`，不是 kind 号。用户要求重排保持整齐，明确不要为兼容旧版而追加。
- **位压缩标签（像 `#[acc(packed)]` 那样 `ceil(log2(n))` 位）。** v10 文档布局按字节对齐（定宽偏移是累计宽度，变长格是字节对齐的自定界单元格）；位偏移会改掉每一处偏移计算和单元格分帧。最小整字节标签给出同样"按变体数定宽"的效果且没有位级状态。
- **enum 字段沿用 `variant`（kind 25）加闭合 `Spec`。** `variant` 单元格自描述：每个值带类型 nibble 和长度，schema 没有变体表，错变体不会触发 schema 校验。这正是本 ADR 要取代的绕法。
- **把标签宽度做成 `Options` 旋钮。** 布局记录在 schema 里；由变体数推出的标签宽度确定且两端一致，而 options 旋钮会让同一 schema 有两种可能布局。
- **用可选载荷拼 unit 变体。** `Spec::Null` 本来就写零字节；unit 变体只有标签，不需要额外 presence 字节。
- **线上按名字识别变体。** 名字留在 schema 头；线上用索引（紧凑、规范、逐值不会有重名歧义）。

## 后果

- `VERSION` 10 → 11，kind 重编号拒收全部 v10 帧。`crates/acc/tests/wire_v10.rs`、`acc-wasm` 以及下游仓（okm、fluxen、reflux、prism、effector、各 binding）要按跨仓切换清单同批迁移；发布版本 `v0.11.0`（minor 跟随 wire `VERSION`）。
- `docs/internals/wire-format.md`、`docs/schema-descriptor.md`、README 与模块文档补上 kind 24 行、新的标签/单元格规则和 JSON 拼写。
- `AccTyped` 获得 enum 支持；非 enum 类型生成的代码和字节不变（除帧版本字节）。
- `Spec::to_json_schema` 对 `Spec::Enum` 返回错误；JSON Schema 导入的拒绝清单不变。
