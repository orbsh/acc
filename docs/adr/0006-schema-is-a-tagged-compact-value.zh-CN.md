# 0006 — schema 是一等类型值，带自己的标记和紧凑编码

> **语言：** [English](0006-schema-is-a-tagged-compact-value.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已落地：`crates/acc/src/lib.rs`（`TAG_SCHEMA = 0`、通用值 tag 顺移、`VERSION = 6`）、`crates/acc/src/typed.rs`（紧凑 schema 语法）、`crates/acc-wasm` 重建。

## 背景

ADR-0002 让 schema 成为 acc 值的方式是通过通用值层编码 `Spec`：写成
`{"struct":[{"name":…,"type":"str"}…]}` 这样的 map，带通用 tag 和 `name`/`type` 这类键名。
这证明了自描述可行，但一个闭合的十种类型语法硬套 JSON 形状的层，代价很明显：两列 schema
`{slot: str, price: uint}` 要 58 字节（通用 map tag、键名字符串、数组、字段 map）；解码先分配
一棵 `serde_json::Value` 树，再校验并转换成 `Spec`。通用层也没法说“这是一个 schema”——schema
值看起来和普通 map 一样。

## 决定

1. **tag 0 是 schema。** 值 tag 空间以 `TAG_SCHEMA = 0` 开头；通用 JSON 形状值层 tag 整体顺移
   一位（`TAG_NULL = 1` … `TAG_MAP_VOCAB = 11`）。`VERSION` 5 → 6。
2. **tag 之后是紧凑 schema 语法。** 每个节点一个字节 kind id：`null 0`、`bool 1`、`int 2`、
   `uint 3`、`float 4`、`str 5`、`dyn 6`、`list 7`、`map 8`、`struct 9`、`ref 10`（ADR-0007）。`list`/`map` 后跟一个
   嵌套 schema；`struct` 是字段数 varint，然后每个字段是名字（长度 + UTF-8）、一个 kind 字节
   （最高位 0x80 表示 optional）、复合类型再跟嵌套 schema。深度上限 64，重复字段名拒收，每个
   struct 最多 64 个可选字段（行 presence 位图是 u64）。
3. **schema 是一等值；通用值解码拒绝它。** 通用 `decode_value` / `decode_value_vocab` 遇到 tag 0
   返回错误（“schema is a first-class acc value; decode it with Spec”）。认识 schema 的解码器
   （`Spec`、`TypedRecords`）直接读它。编码和解码都不再构造中间 JSON map。
4. **JSON map 保留为转换形态。** `Spec::to_value` / `Spec::from_value` 保留 `{"struct":[…]}` 描述符
   形状，用于显示、JSON Schema 交换和测试，但它不是线上形态。`Spec::encode` / `Spec::decode` 走
   带 tag 的紧凑形态。
5. **类型化批布局形状不变。** `[TAG_SCHEMA][schema][行数][行]*`；行和 presence 位图不动。

## 考虑过的替代方案

- **保留通用 map 形态的 schema（ADR-0002 原文）。** 能用，但两列 schema 58 B 对 16 B，而且每批
  解码都要先分配/校验一棵通用 Value 树；否决。
- **把 schema tag 分到末尾（11）。** 否决：schema 是格式的自描述核心，应该占第一个 tag，通用值
  排在后面。
- **不要 tag，紧凑语法只放在 TypedRecords 头里。** 省 1 字节，但 schema 不是一等值，通用解码器
  也无法识别或拒绝它；否决。
- **让通用 JSON 值解码器接受 tag 0 并降级成 map。** 重新编码会丢掉 tag，schema 又变成普通值；
  否决。

## 后果

- schema 线上体积：两列 `{slot: str, price: uint}` 头从 58 B 降到 16 B；87 行 `TypedRecords` 批从
  2 388 B 降到 2 346 B（对比 `Records` 2 516 B）。对 `Records` 的固定开销从 46 B 降到 4 B，
  类型化批能更早占优。
- 所有通用值的字节都改变（tag 全部顺移一位）；v5 帧会被 v6 解码器拒绝。使用方按 v6 版本字节
  重新构建并更新 golden。
- schema 是正式的类型：`TAG_SCHEMA` 在 schema 值出现的任何位置都能被识别，通用 JSON 值 API 会
  明确拒绝它。
