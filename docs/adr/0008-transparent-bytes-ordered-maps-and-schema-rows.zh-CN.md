# 0008 — 透明 Bytes、保序 Map 与调用方提供的 schema 行

> **语言：** [English](0008-transparent-bytes-ordered-maps-and-schema-rows.md)（主版本） · 中文

**状态：** 为 v2 实验接受（2026-12-21）——已在分支 `v2` 落地：`Spec::Bytes`、保序的 `serde_json` Map、`encode_with_spec`/`decode_with_spec`、wire `VERSION = 8`。

## 背景

外部文档存储（okm 的 v2 实验）想用 acc 做值编码，但不想让 acc 长出一套扩展类型注册表。它的声明字段是一组闭合的 okm 专用类型（定宽整数、Quant/Offset 包装、UUID、VarInt、Vector、Vocab id），语义属于 okm 自己的 schema；动态字段是名字在 okm 字段名词典里的开放 map。有三个 acc 缺口挡住了这条路：

1. acc 没有二进制格类型。通用值层把 tag 8 留给了 bytes 但拒绝解码，`Spec` 也无法表达「这对字节是不透明的，定宽或带长度前缀」。
2. `serde_json::Map` 默认是 `BTreeMap`。文档存储的 map 顺序是插入顺序（既是公开 API 契约也是线上契约），不是 key 序。
3. 每个带 schema 的 acc API 都把根 schema 带在批里。一个 KV entry 一行不能每行付一份 schema 头；schema 可以放在存储的元数据面，就像 fluxen 的编译期声明路径本来就不在线上带 schema 一样。

## 决定

1. **`Spec::Bytes(Option<usize>)` 是透明字节格。** `None` = 变长：长度 varint 加原始字节；`Some(n)` = 恰好 n 字节、无前缀，位置由 schema 固定，宽度会被校验。schema kind 是 `11`，后跟宽度码（`0` = 变长，`n + 1` = 定宽 n）。acc 不解释内容：okm 把 `U8`/`U16`/`U32`/`U64`/`Quant`/`Offset`/`Vocab`/`Uuid`/`FixedBytes` 映射成定宽字节格，把 `Str`/`Bytes`/`VarInt`/`Vector` 映射成变长字节格，类型语义留在 `CollectionSchema`。
2. **JSON 边界的二进制表示。** 带类型的 `Bytes` 格在 JSON 行形态里是标准带填充 base64 字符串，线上是原始字节。通用值层保留的 tag 8 现在就是 `Bytes`（长度 varint + 原始字节），JSON 里表示为带标签字符串 `acc:bytes:<base64>`。base64 只出现在边界，绝不作为存储编码（以 `acc:bytes:` 开头的普通字符串被这个约定保留）。
3. **Map 保持插入顺序。** `serde_json` 打开 `preserve_order` feature（IndexMap），所以 `Value::Object` 的编码和解码都保持调用方构造或线上携带的顺序。Map 相等仍按内容；把解码出的 map 重新编码字节一致。
4. **schema 可以在带外提供。** `encode_with_spec(spec, value, vocab)` 与 `decode_with_spec(spec, bytes, vocab)` 用调用方给的 schema 编解码一个值，输出里没有 schema 字节。`Option<&mut Vocab>` / `Option<&Vocab>` 是 `Dynamic` 格的 map 键词表作用域，由调用方声明。原有 `TypedRecords` 自描述批 API 和 ADR-0007 的根内联规则不变。
5. **不加扩展 kind 或 codec 注册表。** 透明字节覆盖所有 okm 专用类型而不需要 acc 知道它们；核心交换保持自描述，okm 内部行的语义映射留在 okm 元数据里。

## 后果

- `VERSION` 7 → 8；已有内联 schema 除版本字节外逐字节不变，但通用值层现在可以发 tag 8，map 编码顺序跟随插入顺序。
- `Spec::Bytes` 在 JSON Schema 里导出为 `{"type":"string","x-acc-kind":"bytes"}`，定宽再加可选 `x-acc-len`；描述符形态是 `"bytes"` / `{"bytes": n}`。
- v2 分支上的下游 fluxen/reflux 需要更新版本字节/golden，并决定是否接受保序 map；v2 是实验分支，main 仍停在 v7。
- map 顺序成为调用方可见的线上事实；测试锁定解码再编码的字节一致。
