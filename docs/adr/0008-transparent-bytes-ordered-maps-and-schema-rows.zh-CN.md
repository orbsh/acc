# 0008 — 透明 Bytes、保序 Map 与调用方提供的 schema 行

> **语言：** [English](0008-transparent-bytes-ordered-maps-and-schema-rows.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`Spec::Bytes`、保序 map、原生 `Value` 编解码（`encode_value_with_spec`/`decode_value_with_spec`）、JSON 边界（JSON 文本转换器，ADR-0017；`encode_with_spec`/`decode_with_spec` 这对 JSON 树 API 已由 ADR-0018 移除）、wire `VERSION = 8`。

## 背景

外部文档存储（okm 的 v2 实验）想用 acc 做值编码，但不想让 acc 长出一套扩展类型注册表。它的声明字段是一组闭合的 okm 专用类型（定宽整数、Quant/Offset 包装、UUID、VarInt、Vector、Vocab id），语义属于 okm 自己的 schema；动态字段是名字在 okm 字段名词典里的开放 map。有三个 acc 缺口挡住了这条路：

1. acc 没有二进制格类型。通用值层把 tag 8 留给了 bytes 但拒绝解码，`Spec` 也无法表达「这对字节是不透明的，定宽或带长度前缀」。
2. 值树的 map 默认按键排序。文档存储的 map 顺序是插入顺序（既是公开 API 契约也是线上契约），不是 key 序。
3. 每个带 schema 的 acc API 都把根 schema 带在批里。一个 KV entry 一行不能每行付一份 schema 头；schema 可以放在存储的元数据面，就像 fluxen 的编译期声明路径本来就不在线上带 schema 一样。

## 决定

1. **`Spec::Bytes(Option<usize>)` 是透明字节格。** `None` = 变长：长度 varint 加原始字节；`Some(n)` = 恰好 n 字节、无前缀，位置由 schema 固定，宽度会被校验。schema kind 是 `11`，后跟宽度码（`0` = 变长，`n + 1` = 定宽 n）。acc 不解释内容：okm 把 `U8`/`U16`/`U32`/`U64`/`Quant`/`Offset`/`Vocab`/`Uuid`/`FixedBytes` 映射成定宽字节格，把 `Str`/`Bytes`/`VarInt`/`Vector` 映射成变长字节格，类型语义留在 `CollectionSchema`。
2. **JSON 边界的二进制表示。** 带类型的 `Bytes` 格在 JSON 行形态里是标准带填充 base64 字符串，线上是原始字节。通用值层保留的 tag 8 现在就是 `Bytes`（长度 varint + 原始字节），JSON 里表示为带标签字符串 `acc:bytes:<base64>`。base64 只出现在边界，绝不作为存储编码（以 `acc:bytes:` 开头的普通字符串被这个约定保留）。
3. **Map 保持插入顺序。** `acc::Value::Map` 是有序对列表（ADR-0018），编码和解码都保持调用方构造或线上携带的顺序。Map 相等按顺序比较；把解码出的 map 重新编码字节一致。
4. **schema 可以在带外提供。** `encode_value_with_spec(spec, value, vocab)` 与 `decode_value_with_spec(spec, bytes, vocab)` 用调用方给的 schema 编解码一个原生 `acc::Value`，输出里没有 schema 字节。`Option<&mut Vocab>` / `Option<&Vocab>` 是 `Dynamic` 格的 map 键词表作用域，由调用方声明。原有 `TypedRecords` 自描述批 API 和 ADR-0007 的根内联规则不变。
5. **不加扩展 kind 或 codec 注册表。** 透明字节覆盖所有 okm 专用类型而不需要 acc 知道它们；核心交换保持自描述，okm 内部行的语义映射留在 okm 元数据里。

## 后果

- `VERSION` 7 → 8；已有内联 schema 除版本字节外逐字节不变，但通用值层现在可以发 tag 8，map 编码顺序跟随插入顺序。
- `Spec::Bytes` 在 JSON Schema 里导出为 `{"type":"string","x-acc-kind":"bytes"}`，定宽再加可选 `x-acc-len`；描述符形态是 `"bytes"` / `{"bytes": n}`。
- 下游 fluxen/reflux 需要更新版本字节/golden，并决定是否接受保序 map；acc 主线随本次变更到 v8。
- map 顺序成为调用方可见的线上事实；测试锁定解码再编码的字节一致。

`acc::Value`（`Null`、`Bool`、`Int`、`Uint`、`Float`、`Str`、`Bytes`、`List` 和保序 `Map` 对列表）是唯一的值树（ADR-0018）。`encode_value_with_spec` / `decode_value_with_spec` 直接消费和产出它：没有 JSON 树、没有 base64、有符号和无符号整数（包括零）保持区分、bytes 格是原始字节。JSON 文本（`encode_json_with_spec` / `decode_json_with_spec`）和可选的 `serde` feature 是边界；base64（`acc:bytes:<base64>` 和带填充的类型化 bytes 字符串）只出现在那里。base64 的测试是边界转换测试，不是存储测试。
