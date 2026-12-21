# 0010 — 动态值既可以做字段也可以做根

> **语言：** [English](0010-dynamic-values-as-fields-and-roots.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——澄清已有 `Spec::Dynamic` 层；wire 不变（`VERSION` 8）。修订版本 `v0.6.1` 带上原生值、随机访问和动态根这几项澄清。

## 背景

okm v2 的文档布局需要开放/动态部分以两种形态存在：混合表里和声明字段并列的一个可选字段，以及没有任何声明 payload 字段的表里的整份文档。已退役的 okm 双槽布局把这一半存在槽 `0x01` 的独立块表里。acc 的通用值层本来就有 `Spec::Dynamic`，但没有把它写成决策：`Dynamic` 能否做根、能否做字段、它的键如何获得词表、它的值如何和 okm 的 `Variant` 对齐。

## 决定

1. **`Spec::Dynamic` 是普通 schema 节点。** 它可以做根 `Spec`，可以做 struct 字段（必填或可选），也可以做 list/map 的元素类型。编码用通用值层（每个值一个类型 tag；`Bytes` 是原始字节；map 保插入顺序；词表键 map 用 `TAG_MAP_VOCAB`）。不引入新 kind 或帧字节。
2. **作为字段。** 可选的 `Dynamic` 字段走 struct 的 presence bitmap：缺失时省略它的字节；存在时按声明顺序写一个动态值。okm 混合表用可选字段 `__okm_dynamic__`；静态-only 行省略它，读时也不碰字段名词典。
3. **作为根。** 没有声明 payload 字段的表用 `Spec::Dynamic` 做根。行值就是动态 map 本身——没有 struct 包装，也没有 presence bitmap。首字节就是 map tag（带词表作用域时为 `TAG_MAP_VOCAB = 11`）。okm 的动态-only 表就用这个形态，字段名词典在根上。
4. **每个动态 map 都带词表作用域。** 调用方在编解码时传 `Vocab` 作用域；`Dynamic` 里的每个 map（根或嵌套，包括 list 内的 map）都把键写成 varint id（从 1 起），再用该作用域解析。值里仍然没有 schema 或键名表。未知 id、缺作用域都报错。
5. **和 okm `Variant` 的对齐。** 适配层把无符号 `Variant` 值映到 `Value::Uint`、读回 `Variant::U64`；有符号映到 `Value::Int` / `Variant::I64`；`Variant::Bytes` 映到原始 `Value::Bytes`（不用 base64）；保序 `Dict` 映到保序 `Value::Map`。这和 okm 旧动态段 reader 的展宽规则相同；okm 声明字段仍是透明 `Spec::Bytes` 格并保留精确宽度。okm 的字段名词典面 `0x02`/`0x03` 按 id 排序加载成 acc `Vocab` 作用域（acc id 从 1 起；有序表负责映射）。
6. **随机访问的边界。** `access.rs`（ADR-0009）寻址 `Spec::Struct` 的顶层字段。根为 `Spec::Dynamic` 的行用整体值编解码；以后需要动态 map 路径寻址时可以在访问层扩展，不改线上格式。

## 后果

动态存储成为一个概念的两种位置；“动态数据放独立槽”不属于 acc，已在 okm v2 退役。同一套词表机制同时服务动态字段和动态根，动态-only 表不需要声明任何静态部分。通用值层的整数展宽是有意的并与 okm 对齐；需要更窄动态宽度的调用方用透明 bytes 携带并由自己的层解释。

测试：`crates/acc/tests/transparent_bytes.rs`（动态字段/根 map 带词表、保序 map、bytes、原生整数符号）、`crates/acc/tests/random_access.rs`（struct 字段随机访问）；okm v2 的 `dynamic_only_table_uses_root_level_field_name_vocab` 端到端覆盖根形态。
