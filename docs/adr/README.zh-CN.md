# ADR

> **语言：** [English](README.md)（主版本） · 中文

- [0001 — 格式是一个独立项目](0001-the-format-is-its-own-project.zh-CN.md)
- [0002 — 记录批自带 schema，schema 用 acc 表示](0002-record-batches-carry-their-schema.zh-CN.md)
- [0003 — 名字通过调用方拥有的词表传输](0003-names-travel-through-a-vocabulary.zh-CN.md)
- [0004 — JSON Schema 是 acc schema 树的交换表示](0004-json-schema-is-an-interchange.zh-CN.md)
- [0005 — 通用解码器留在格式侧；fluxen 的检查器留在 fluxen](0005-the-generic-decoder-lives-with-the-format.zh-CN.md)
- [0006 — schema 是一等类型值，带自己的标记和紧凑编码](0006-schema-is-a-tagged-compact-value.zh-CN.md)
- [0007 — schema 引用通过调用方拥有的 schema 词表传输](0007-schema-references-use-a-schema-vocabulary.zh-CN.md)
- [0008 — 透明 Bytes、保序 Map 与调用方提供的 schema 行](0008-transparent-bytes-ordered-maps-and-schema-rows.zh-CN.md)
- [0009 — 随机字段读写留在核心 crate](0009-random-field-access-stays-in-core.zh-CN.md)
- [0010 — 动态值既可以做字段也可以做根](0010-dynamic-values-as-fields-and-roots.zh-CN.md)
- [0011 — 一种无符号 varint：前缀单调，字节序等于值序](0011-one-prefix-monotonic-varint.zh-CN.md)
- [0012 — map 键自带形态：词表 id 或内联字符串](0012-per-entry-map-key-form.zh-CN.md)
- [0013 — 通用值头字节携带载荷长度](0013-generic-value-head-carries-length.zh-CN.md)
- [0014 — 存储优先的值模型：okm 的类型，一份文档布局](0014-storage-first-value-model.zh-CN.md)
- [0015 — 容器载荷长度与 Rust 类型直接 typed 编码](0015-container-lengths-and-direct-rust-encoding.zh-CN.md)
- [0016 — 运行时编码选项取代编译期 profile](0016-runtime-encoding-options.zh-CN.md)
- [0017 — JSON 文本 ↔ acc 字节直转](0017-direct-json-text.zh-CN.md)
- [0018 — `acc::Value` 是唯一的值树；`serde_json` 不是依赖](0018-acc-value-is-the-value-tree.zh-CN.md)
- [0019 — 闭集 `enum` schema kind 与整齐的 kind 编号](0019-enum-schema-kind.zh-CN.md)
- [0020 — struct 的 children 块：不需要字段名的自递归节点](0020-children-block.zh-CN.md)
- [0021 — 声明层的保序 `Map<T>`](0021-ordered-map-in-declared-layer.zh-CN.md)

## 自 okm 迁入的编码决策

- [0004-value-side-and-wrappers.zh-CN.md](okm/0004-value-side-and-wrappers.zh-CN.md)
- [0012-object-model-and-field-dictionary.zh-CN.md](okm/0012-object-model-and-field-dictionary.zh-CN.md)
- [0018-storage-values-native-not-serialized-text.zh-CN.md](okm/0018-storage-values-native-not-serialized-text.zh-CN.md)
- [0032-vocab-categorical-values.zh-CN.md](okm/0032-vocab-categorical-values.zh-CN.md)
- [0057-the-dynamic-segment-gets-a-block-table.zh-CN.md](okm/0057-the-dynamic-segment-gets-a-block-table.zh-CN.md)
- [0060-the-entry-header-is-one-byte.zh-CN.md](okm/0060-the-entry-header-is-one-byte.zh-CN.md)
- [0092-the-declared-payload-is-a-typed-column.zh-CN.md](okm/0092-the-declared-payload-is-a-typed-column.zh-CN.md)
- [0093-value-encoding-v2-merged-acc-document.zh-CN.md](okm/0093-value-encoding-v2-merged-acc-document.zh-CN.md)
