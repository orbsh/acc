# 0021 — 声明层的保序 `Map<T>`

> **语言：** [English](0021-ordered-map-in-declared-layer.md)（主版本） · 中文

- 状态：已接受（2026-12-30）——已落地：`crates/acc/src/map.rs`、`crates/acc/tests/declared_map.rs`、`acc_derive` 子描述符解包。
- 日期：2026-12-30

## 背景

`AccWire` 声明层有有序列表 `Vec<T>`，但没有类型化的保序 map。需要通道 map 的消费方（fluxen 的 `slot`/`dest` map，ADR 0117）目前包着 `acc::Value::Map`，这是动态 variant 树，丢失了类型化的绑定形状。variant 层和 schema 驱动的 `Spec::Map` cell 已经使用逐项 key 语法（`0` + 内联字符串，`n >= 1` 词表 id，ADR-0012），但声明层没有可复用的 Rust 类型或 `AccWire` 字段支持同一形状。

## 决策

1. **`acc::Map<T>` 是字符串键的插入保序 map。** API 遵循 IndexMap 语义：`insert` 遇到已有 key 保留原位置，`remove` 保持其余项顺序，迭代按插入顺序产出条目，不允许重复 key。底层存储是 `Vec<(String, T)>`；不引入新依赖。
2. **wire 布局是声明式 map cell：`count` vint，然后每个条目先写 map key（`encode_map_key`：`0` + 内联字符串，提供 scope 时也可写词表 id），再写值的 `Encode`/`Decode` cell。** `Encode`/`Decode` trait 实现使用内联 key 形式（不带词表 scope）；固有的 `encode_with_vocab`/`decode_with_vocab` 接收 `Option<&Vocab>`，因此词表 id 只是同一 key 的另一种拼写，与 ADR-0012 对齐。解码拒绝重复 key，也拒绝没有 scope 时的词表 key id。
3. **`AccWire` derive 通用支持 `Map<T>` 字段。** `child_desc` 像 `Vec<T>`/`Box<T>` 一样把 `Map<T>` 解包到值类型，因此 `vocab_json` 仍能到达 map 里嵌套的 `AccWire` 类型。不需要改 wire schema：字段描述符记录 `ty: "Map<T>"` 和嵌套类型链接；字段本身通过 `Map<T>` 的 `Encode`/`Decode` 编码。
4. **serde 支持跟随 `serde` feature。** 开启可选 `serde` feature 时，`Map<T>` 按插入顺序序列化为 JSON object，反序列化按插入顺序重建 object，并拒绝重复 key。

## 影响

- fluxen 的 `SlotMap`/`DestMap` 之后可以把 `acc::Value` 包装换成 `acc::Map<SlotBind>`/`acc::Map<DestBind>`，概念不变；这次迁移改变 fluxen 的 wire 布局，因此抬的是 fluxen 的 `content::PROTOCOL_VERSION`，不是 `acc::VERSION`。
- 已有帧不变，因为还没有现有声明字段使用 `Map<T>`；`acc::VERSION` 保持 12。
- 词表 scope 仍然由调用方带外持有且可选；默认 trait 路径写规范的内联 key。
