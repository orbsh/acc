# 0007 — schema 引用通过调用方拥有的 schema 词表传输

> **语言：** [English](0007-schema-references-use-a-schema-vocabulary.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`crates/acc/src/schema_vocab.rs`（`SchemaVocab`、`SchemaVocabs`）、`crates/acc/src/typed.rs` 的 schema kind 10（`KIND_REF`）、测试在 `crates/acc/tests/schema_vocab.rs`；wire `VERSION` 7。

## 背景

ADR-0006 给了 schema 自己的紧凑语法。自包含的批会把每个嵌套 schema 都内联重复；如果某个批的 schema 在多个位置出现相同的复合子 schema（或同一信道上很多批用同一 schema），每次都要付这棵树的字节。ADR-0002 已经记录过后续形态：词表/已注册 schema 表可以把重复 schema 提走，schema 树也可以借表机制引入命名引用。map 键已经有调用方拥有的带作用域词表（ADR-0003）。

## 决定

1. **引用是 schema kind 10，不是新的值 tag。** `TAG_SCHEMA`（0）仍然表示一个 schema 值；在 schema 语法内部，kind id `10`（`KIND_REF`）后面跟一个 varint id，指向声明的 schema 词表作用域。optional 位（0x80）对 struct 字段照常有效：必填引用是 `0x0a + id varint`，可选引用是 `0x8a + id varint`，都是 2 字节。标量 kind 保持内联（引用 2 字节、内联 1 字节）；编码器只引用复合节点（`list`、`map`、`struct`）。
2. **根保持内联，嵌套节点可引用。** `Spec::encode_with_schema_vocab` 和 `TypedRecords::encode_with_schema_vocab` 把根 schema 内联写出，并把匹配表项的嵌套复合节点替换成引用。解码器（`*_with_schema_vocab`）在任何位置解析引用，也接受外部生产者的根引用。全内联仍是完全自描述形态；只要出现引用，字节就依赖声明的表。
3. **schema 词表是调用方拥有的、带作用域的。** `SchemaVocab` 在 `VocabId` 作用域下把 id 映射到 `Spec` 树；`SchemaVocabs` 是它的带外注册表，与 map 键的 `Vocabs` 注册表分开，键名 id 和 schema id 不会相撞。id 从 1 开始，0 非法，id 永不变更；`from_specs` 是静态表（位置 + 1，重复项拒收），`intern` 是只追加表（按 schema 相等去重，绝不重排 id）。表项是内联 `Spec` 树，注册时校验（深度 64、重复字段名、最多 64 个可选字段）；线上引用展开后是有限树，递归 schema 仍不可表达。
4. **引用解码需要表。** 解码 `*_with_schema_vocab` 时缺作用域、未知 id、id 为 0，或展开后超过深度 64，都返回错误。普通的 `Spec::decode` / `TypedRecords::decode` 明确拒绝 kind 10；通用 wasm 解码器同样拒绝 schema 值和引用。缓存字节沿用 ADR-0003 的表快照/版本规则。

## 考虑过的替代方案

- **单独的值 tag（`TAG_SCHEMA_VOCAB`）。** 只有 schema 引用要脱离 schema 位置、作为普通值出现时才需要；引用在 schema 语法内部，kind 10 不占额外 tag，也不给内联 schema 加字节。否决。
- **在 tag 0 后加一个内联/引用判别字节。** 每个内联 schema 都多 1 字节；kind 10 放在已有的 kind 字节里。否决。
- **和 map 键 `Vocabs` 共用注册表/命名空间。** 同一个作用域下键名 id 和 schema id 会撞；独立的表类型和注册表让两个 id 空间各自无歧义。否决。
- **自动 intern 每个嵌套节点（包括标量）。** 标量会从 1 字节内联变成 2 字节引用，还会在编码时修改表；编码器只引用调用方注册的复合表项，表增长由调用方管。否决。

## 后果

- 重复的嵌套复合 schema 每次出现只花 2 字节，而不是整棵内联树；除非生产者选择引用，根头仍自描述。
- `VERSION` 6 → 7；v6 解码器拒绝 v7 帧，含 kind 10 的 v7 字节在缺少 schema 词表时无法解码。已有的内联 schema 除版本字节外逐字节不变。
- schema 词表和 map 键词表是两张表、两个注册表；同时需要两种提示的批要在自己的编解码路径里组合（不在本次范围）。
