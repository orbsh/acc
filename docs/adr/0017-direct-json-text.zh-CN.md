# 0017 — JSON 文本与 acc 字节直接互转

> **语言：** [English](0017-direct-json-text.md)（主） · 中文

**状态：** Accepted（2026-12-23）— 落在 `crates/acc/src/json_text.rs`（schema-less variant 层用 `encode_value_json` / `decode_value_json` 及带 vocab 版本，覆盖每一种 `Spec` 形状用 `encode_json_with_spec` / `decode_json_with_spec`）和 `Writer::reserve_variant_head` / `finish_variant_head`；测试在该模块内（schema 一致性见 `schema_text_tests`）。不改线格式，`VERSION` 仍为 10。

## Context

JSON 文本是嵌入运行时的跨语言边界：aura 的 steel、lua 载体以及其他没有 acc SDK 的语言保持 JSON 形状的值模型，让嵌入语言保持简单。这条边界值得直转，而不是绕两棵值树。基于树的 JSON 边界（`encode_value_bytes` / `decode_value_bytes`、`encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`）吃 `serde_json::Value`：JSON 文本先解析成 serde 树，然后 variant 编码器因为 serde 节点不携带编码长度，还要对树做一遍 sizing。对一边是 JSON 文本、另一边是 acc variant 字节的边界（脚本帧 payload、addon delta）来说，这两棵中间树全是税：文本 → serde 树 → sizing 扫描 → 字节，回来是字节 → 树 → 文本。

## Decision

在 schema-less variant 层和每一种 `Spec` 形状上都新增直接的文本 ↔ acc 字节入口：

- `encode_value_json(text: impl Into<Cow<'_, str>>) -> Result<Vec<u8>, Error>` 和 `encode_value_json_with_vocab(text, &Vocabs, VocabId)` 用一趟递归下降解析 JSON 文本，直接把 variant 字节写进 `Writer`；`&str`、`String`、`Cow` 都能传，借用的文本不强制复制。每个容器预留一字节的 variant 头，子节点直接写在后面，容器闭合时由 `finish_variant_head` 填入 payload 长度——payload ≥15 字节时把 payload 整体右移一次插入 escape vint（与 ADR-0015 相同的一字节乐观回填）。不建 `serde_json::Value` 树、不建 `acc::Value` 树、没有第二遍 sizing。
- `decode_value_json(bytes: &[u8]) -> Result<String, Error>` 和 `decode_value_json_with_vocab(bytes, &Vocabs, VocabId)` 遍历 variant 字节直接写出 JSON 文本：边界规则与树路径一致（超出 JSON 安全范围的整数写十进制字符串、非有限浮点拒绝、variant bytes 写 `acc:<base64>` 字符串、旧的 `acc:` 与 ≥16 位十进制整数字符串规则、vocabulary key id），不建中间值树。
- JSON 文本里的重复对象键被直编器拒绝（二进制解码器与 `acc::Value` 编码器本来就拒绝）；不复制 serde 树路径的 last-wins 行为。
- JSON 词法与写出都是手写的，位于 `json_text.rs`（`Parser`、`write_json_string`）：解析器接受任意空白，覆盖字面量、带 UTF-16 代理对的字符串转义和 RFC 8259 数字 token；写出器输出紧凑 JSON（无空格、无换行），浮点用 `ryu`。建树型解析器（`serde_json::Value`）会构造出这条路径正想避开的中间树。流式 tokenizer 或 serde `DeserializeSeed` visitor 能提供 token，但数字边界需要原始数字 token 文本（用来按 2^53 那条线决定 `Int`/`Uint` 以及十进制字符串拼写），而拒绝重复键、深度上限、拒绝尾随数据、容器长度回填都是 acc 自己的策略；schema 引导的布局无论如何都还在 acc 里。tokenizer 省下的只是约两百行词法，代价是引入它的数据模型和一个依赖——acc 的运行时依赖只保留 `thiserror` 和 `ryu`。
- schema 引导入口 `encode_json_with_spec(spec, text: impl Into<Cow<'_, str>>, vocab) -> Result<Vec<u8>, Error>` 和 `decode_json_with_spec(spec, bytes, vocab) -> Result<String, Error>` 覆盖每一种 `Spec` 形状——静态字段与 optional 字段、声明为 `variant` 的字段、根 `variant`，以及带根 variant 段的 `Struct { open: true }` 文档；schema-less 的 variant 层只是 `Spec::Variant` 这个子集。原生 typed API（`encode_value_with_spec` / `decode_value_with_spec`，ADR-0018）定义 typed 边界约定；直路径的字节与 JSON 文本和它一致。编码器把 struct 对象解析成逐字段的已编码缓冲（open 字段是 variant 值），再按线格式布局拼装文档（fixed、flags/bitmap、optional fixed、open root variant segment、variable cells）；list/map/struct 的 payload 长度在容器闭合时回填，不建值树、不做 sizing 遍历。

## Consequences

- 模块测试锁定每条边界规则的规范 JSON 文本与字节往返（`json_text::tests` 覆盖整数、十进制字面量、两种 bytes 拼写和 vocabulary 键；`schema_text_tests` 覆盖静态/optional/variant 字段、根 variant、open 文档和嵌套 struct cell）；重复键 JSON 被拒绝。
- 已经持有 JSON 文本的调用方省掉两棵中间树和 sizing 遍历；每个容器的长度在容器闭合时就知道，不需要祖先再重算。
- 浮点文本解码用 `ryu` 最短回环拼写，编码用 std 的 `str::parse::<f64>`；没有 serde 树，也不调用 serde impl。
