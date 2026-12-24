# 0018 — `acc::Value` 是唯一的值树；`serde_json` 不是依赖

> **语言：** [English](0018-acc-value-is-the-value-tree.md)（主版本） · 中文

**状态：** Accepted（2026-12-24）——已落地：`acc::Value` 承载通用值层、schema 描述符、JSON Schema 交换和 `TypedRecords` 的行；`serde_json` 移出依赖图（仅留作 dev-dependency 供测试夹具使用）；`ryu` 格式化浮点；可选的 `serde` feature 为 `acc::Value` 实现 `Serialize`/`Deserialize`；删除了 `encode_with_spec`/`decode_with_spec` 与 JSON 文档 cell 编解码器；新增 `value_to_json_text`。线上格式不变；`VERSION` 仍为 10。

## 背景

`serde_json::Value` 承担了两个角色：给调用方的通用 JSON 树，以及 JSON 边界工作用的树。两个角色都得不偿失：

1. 它表达不了 acc 的值模型：没有 bytes 类（bytes 只能走 base64 字符串）、数字不分有符号与无符号、对象是唯一键 map 而不是保序对列表。于是每次边界转换都变成建立在有损树上的字符串约定。
2. 原生编解码路径本来就有 `acc::Value`，crate 因此带着两棵树、两套编码器以及它们之间的转换函数，还有一套只为从 JSON 树写 typed 值而存在的 JSON 文档 cell sizing pass（`JsonDocPlan` 等）。正常路径（`encode_value_with_spec`/`decode_value_with_spec`）本来就用 `acc::Value`。
3. 一个二进制格式 crate 的核心不该依赖 JSON 解析器或 JSON 树。

直转 JSON 文本的转换器（ADR-0017）仍借 `serde_json` 做标量解析和浮点文本拼写，树去掉之后依赖依然在。

## 决定

1. **只有一棵树：`acc::Value`。** 通用值层收发的都是它（`encode_value_bytes`/`decode_value_bytes` 及 `_with_vocab` 形式），`impl Encode/Decode for Value` 写原生 variant 层——生成代码的 open 字段用的就是它。`TypedRecords { schema, rows }` 的行是按字段名索引的 `Value` map，每行经原生 cell/document 编解码器写成一个带长度前缀的 struct cell。`Spec::to_value`/`from_value`、`to_json_schema`/`from_json_schema`、`vocab_json`、`desc_to_json` 产出和消费的也是同一棵树（描述符和交换形态使用 JSON 形状的 `Value` 树）。
2. **JSON 是边界。** 直转文本转换器仍是文本路径：ADR-0017 的 `encode_value_json`/`decode_value_json`（variant 层）和 `encode_json_with_spec`/`decode_json_with_spec`（所有 `Spec` 形状）。`value_to_json_text` 把边界值树渲染成 JSON 文本。可选的 `serde` feature 按 JSON 边界约定为 `acc::Value` 实现 `Serialize`/`Deserialize`：JSON 精确范围内的整数写数字，更宽的整数写十进制文本字面量，variant bytes 写 `acc:<base64>`（输入也接受 `acc:bytes:`），JSON 里的小非负整数读作 `Int`，重复 map key 和非有限浮点拒收。小的 `Uint` 经过 JSON 文本回来不再是 `Uint`，因为 JSON 数字不区分符号性；这是边界已记录的有损之处，不是线上属性。
3. **浮点用 `ryu`** 做最短回环格式化（serde_json 自己用的同一个格式化器），解析用 std 的 `str::parse::<f64>`。
4. **删除 JSON 树这一层。** `encode_with_spec`/`decode_with_spec`、JSON 文档 cell 编解码器和基于 serde_json 的边界转换全部删除。`encode_value_with_spec`/`decode_value_with_spec` 加文本转换器覆盖同样的输入，少一棵树，也不再有 JSON 树的 sizing pass。

## 后果

- `acc` 只依赖 `thiserror` 和 `ryu`；`serde`（可选 feature）是唯一的 serde 依赖，`serde_json` 只留作测试夹具的 dev-dependency。
- 持有 JSON 文本的宿主用直转转换器；serde 宿主打开 `serde` feature（fluxen 的帧编解码器就是这么做的）并保留自己的 JSON 库。
- `TypedRecords` 的行从 JSON 对象改成 `Value` map；线上字节不变（`acc-wasm` 的夹具和测试都已确认）。
- 边界的 JSON 文本约定不变（ADR-0017）：安全范围内的整数写数字，更宽的整数写十进制文本字面量，typed bytes 用 `bytes:`/`fixed_bytes:`，variant bytes 用 `acc:`，uuid 带连字符，quant 小数。
