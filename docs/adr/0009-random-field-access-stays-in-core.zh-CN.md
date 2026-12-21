# 0009 — 随机字段读写留在核心 crate

> **语言：** [English](0009-random-field-access-stays-in-core.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`crates/acc/src/access.rs`、`FieldSpan`、`field_span`、`decode_field`、`replace_field`、`remove_field`、`write_field_in_place`。

## 背景

acc 的 schema 驱动编解码是整体值操作：一份文档按值树一次编解码。okm 的合并文档布局仍需要字段级操作（它的声明 hot/cold 格是定宽/变长透明 bytes），因为读或补一个 hot 字段不应该强制解码或重新编码所有兄弟格。待定的问题是这层接口放独立 crate 还是放现有 `acc` crate。

## 决定

1. **留在 `acc` 核心，作为 `access.rs`。** 在现有 `Reader`/`Writer` 和原生值编解码之上只有几百行、没有新依赖；拆独立 crate 只会多一层版本/依赖边界。序列化仍是整体值；随机访问是对 `Spec::Struct` 行的可选操作。
2. **只处理顶层 struct 字段。** 按名字定位 `Spec::Struct` 的字段。嵌套路径、list、map 只按线上形状跳过，不作为目标遍历；`Dynamic` 格可以整体跳过/读写，但不在其内部索引。将来加嵌套寻址不需要改行的线上格式。
3. **span 和三种写形态。** `field_span` 返回 `FieldSpan { offset, len }`，可选字段缺失返回 `None`；`decode_field` 只解该字段（`Dynamic` 格可用可选词表作用域）；`replace_field` 只重新编码该字段并拼进副本（新增可选字段时设置 presence bitmap）；`write_field_in_place` 仅在编码后宽度不变时原地覆盖（定宽格），否则返回 `false` 且不改；`remove_field` 清掉可选字段的位并移除 span。必填字段不能删除。
4. **值里不放 schema。** 调用方传和 `encode_value_with_spec` 同一个带外 `Spec`；行仍然直接以 bitmap/字段开始，没有头或版本字节。`field_span`/`decode_field` 会校验跳过前序字段所需的结构；`replace_field` 按字段的 `Spec` 校验替换值。

## 后果

okm 可以只读一个 hot 字段、不改整行地原地补一个定宽格、或拼接一个变长字段而不解码整份文档。API 刻意保持小：整体值编解码仍是序列化路径；如果以后需要嵌套或动态 map 路径寻址，在现有模块上扩展，而不是造第二种格式。

测试：`crates/acc/tests/random_access.rs`（5 过：span 与无 bitmap 行、单字段解码、替换含新增可选字段、删除恢复原字节、原地宽度检查）。`cargo clippy --offline --all-targets -- -D warnings` 干净。
