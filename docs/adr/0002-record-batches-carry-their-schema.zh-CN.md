# 0002 — 记录批自带 schema，schema 用 acc 表示

> **语言：** [English](0002-record-batches-carry-their-schema.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`crates/acc/src/typed.rs`（`Spec`、`TypedRecords`），测试在 `crates/acc/tests/typed_records.rs`。第 2 条的 schema 编码已由 ADR-0006 修订（tag 0 + 紧凑 schema 语法，wire v6）；JSON map 形态现在只是转换/显示形态。

## 背景

`Records`（wire v4）已经把同构记录数组的字段名提到行外：键只写一次，然后每行一个值列表。但每一格仍是通用值，所以带类型 tag；schema 也不过是一张名字表。

这是光谱上的一个位置。JSON、CBOR、MessagePack 每行重复键；protobuf 和 Avro 把 schema 放在负载外，给每个字段付 tag 或依赖双方约定的 schema 文件；列式格式（Parquet、Arrow）把 schema 放在别处并换来压缩，但失去逐行流式。生产方知道类型时，每格的 tag 是冗余的，而批头是把它说一次的自然位置。

## 决定

1. **类型化记录批 = schema + 行。** 线布局是 `[schema][行数][行]*`。顶层 schema 必须是 `struct`：它的字段就是列，每行是一个以字段名为键的 JSON 对象（线上按声明顺序位置化写格）。没有逐格类型 tag，也没有行长。
2. **schema 是一等 acc 值（ADR-0006）。** `Spec` 描述符写成 tag 0（`TAG_SCHEMA`）加紧凑 schema 语法：每个节点一个 kind 字节（struct、list、map、标量），struct 带字段数和字段名与 optional 位，可以任意嵌套（struct 套 struct、struct 的列表、struct 的 map）。它随批一起走，用格式自己的读写器读取，不需要外部 IDL，也不需要第二种线格式来表示类型。JSON 形状的描述符树（`Spec::to_value` / `Spec::from_value`）是显示和 JSON Schema 交换形态，不是线上形态。复合子树可以经调用方拥有的 schema 词表引用（kind 10，ADR-0007）；根保持内联。描述符词表：
   - 简单类型写成字符串：`null`、`bool`、`int`（有符号 zigzag varint）、`uint`（无符号前缀单调 varint，ADR-0011）、`float`（f64 小端）、`str`（长度 varint + UTF-8）、`dynamic`（通用值层，带 tag）；
   - `{"list": <spec>}`、`{"map": <spec>}`（字符串键，值为 `<spec>`）；
   - `{"struct": [{"name": <str>, "type": <spec>, "optional": true}...]}`——`optional` 只在为真时写。
   - 嵌套深度上限 64；同一个 struct 内重复字段名拒收；`bytes` 等值货币能携带二进制字节之后再加（当前 JSON 值不能发出保留的 tag）。
3. **无 tag 的格按声明类型走。** `null` 不写字节；`bool` 一字节；`int`/`uint` varint；`float` 八字节；`str` 长度前缀加字节；列表和 map 写个数再加元素，map 按自身顺序；struct 先写 presence 位图（只覆盖可选字段，LSB 在前，`ceil(可选字段数 / 8)` 字节——与声明值相同的位图规则），再按声明顺序写必填字段和存在的可选字段。Rust 值货币里 struct 值在每一层都是按字段名为键的 JSON 对象（顶层行和嵌套 struct 都一样）。
4. **缺席是键缺席。** 可选字段存在当且仅当对象带这个键；缺少键即缺席（对应位为 0，不写字节），解码时把缺席的键从对象里省去。键存在且值为 JSON `null` 是一个值：字段 spec 为 `null` 或 `dynamic` 时可编码，且与缺席可区分；其他类型报编码错误。必填字段的键必须存在；未知键拒收。
5. **无类型的 `Records` 保留。** 每行形状可能变化、或使用方不知道字段的记录批继续用 `Records`（名字一次 + 带 tag 的格）。类型化批用于形状重复的情况；两者不互相替代。
6. **JSON Schema 是交换格式，不是定义。** 双向转换（含嵌套）把 `struct` 映到带 `required` 的 object，把 `optional` 映到从 `required` 省略，`list` 映到 array，`map` 映到 `additionalProperties`，`dynamic` 映到不受约束的 schema，标量类型映到对应 JSON 类型。`x-acc-order` 承载声明顺序（JSON Schema 的 object 不承载顺序），`x-acc-kind: "uint"` 承载无符号整数类型；转换器、映射表和拒绝的构造见 ADR-0004。
7. **线版本。** 类型化记录在 `VERSION` 4 落地且不改已有编码；ADR-0003 的词表 map tag 把格式升到 `VERSION` 5；ADR-0006 把它升到 `VERSION` 6（schema tag 0 + 紧凑 schema 语法，通用值 tag 顺移一位）；ADR-0011 把它升到 `VERSION` 9（前缀单调无符号 varint）。

## 考虑过的替代方案

- **每格都带字段 id（protobuf 式）。** 换来演进和跳过未知字段；schema 在批里且两端闭合时，它是整个设计要避免的逐格开销。否决。
- **schema 只放在负载外（Avro/protobuf/Parquet 式）。** schema 大且复用时每批字节最少，但负载不再自描述，每个读者都要从带外拿到 schema。以后词表/已注册 schema 优化可以把重复 schema 提走；自包含形态是基线（带外词表见 ADR-0003）。
- **列式类型化批。** 同类型列压缩更好、省掉每值 tag，但解码变成跨列非流式，随机取行需要索引。访问模式不同，本格式不取。
- **每格保留 tag、只加可选类型。** 实现更省事，但把核心冗余（每格一个 tag）留下了。否决。

## 后果

- 生产方用按字段名索引的 `acc::Value` map 传行（`TypedRecords { schema: Spec, rows: Vec<Value> }`）；缺必填键、出现未知键或格子类型不对在编码期报错，解码时缺席的可选字段从对象里省去。
- 同一棵 schema 树是 JSON Schema 转换器的输入（ADR-0004）；词表仍是动态 map 的键机制（ADR-0003），不改变 struct 字段的命名方式。
- 嵌套 schema 是树而非引用图：递归类型无法表达（类型不能包含自己）。深度上限 64 是护栏；若将来需要递归 schema，再引入命名引用（词表工作已经有表机制）。
