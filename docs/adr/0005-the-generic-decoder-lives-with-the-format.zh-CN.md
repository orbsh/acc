# 0005 — 通用解码器留在格式侧；fluxen 的检查器留在 fluxen

> **语言：** [English](0005-the-generic-decoder-lives-with-the-format.md)（主版本） · 中文

**状态：** 已接受（2026-12-21）—— 已落地：`crates/acc-wasm`（`src/lib.rs`、`js/acc.js`、`test/decoder.test.mjs`、`acc_wasm.wasm`、`build.sh`）。

## 背景

fluxen 的 Chrome DevTools 扩展（`extensions/devtools`）抓取 WebSocket/fetch 帧，用 Rust 编译的 wasm 解码，把 fluxen 的 action 列表 / outflow 显示成 JSON。它的 decoder crate 依赖 `acc`、fluxen 的 `content` 和 `accrete`，用来解 `Vec<Content<Accrete>>` 和 `Outflow`。acc 独立成项目（ADR-0001）之后，问题是扩展是否也该搬到 acc 仓。

这个扩展是 Fluxen 协议检查器，不是通用 acc 查看器：summary 列读 `action`/`dest`，文案是 downlink action list / uplink Outflow，跳过 `?codec=json` 文本帧，decoder 是针对 fluxen 的闭合词表编译的。搬进 acc 要么让 acc 依赖 fluxen（fluxen 依赖 acc，会成环），要么去掉类型化解码——那已经是另一个工具了。

真正属于格式层的是线上的自描述部分：通用值层，以及自带 schema 的 `TypedRecords` 批（schema 随批走，不需要任何词表）。任何消费方——okm、别的渲染器、调试器——都能解这两样而不需要 fluxen。

## 决定

1. **fluxen 的 DevTools 扩展留在 fluxen。** panel、hook、bridge、background worker 和它的 fluxen 类型化 wasm（解下行 action 列表 / 上行 outflow）都在 `extensions/devtools`；它对 acc 的唯一接触是公开 crate，Phase 4 通过 git 钉版本。它是一个协议检查器，不是格式的第二个实现。
2. **acc 在 `crates/acc-wasm` 提供通用解码器。** 只暴露自描述层：
   - `decode_value(ptr, len)`——一个非成帧通用值（`encode_value_bytes`）输出 JSON；
   - `decode_typed_records(ptr, len)`——一条成帧的 `TypedRecords` 消息（`VERSION` 字节 + schema + 行）输出 `{"schema": <acc schema 值>, "rows": [...]}`。
   词表键 map（`TAG_MAP_VOCAB`）和闭合的声明类型在这里解不了：需要带外词表或消费方的 schema，归消费侧。
3. **ABI 与加载器。** 手写 ABI（不用 wasm-bindgen）：输入缓冲用 `alloc`/`release`；每个解码函数返回指向 `[u32 小端 json 长度][json 字节]` 的指针；回复是 `{"ok": true, "value": ...}` 或 `{"ok": false, "error": "..."}`。`js/acc.js` 包装它（`createDecoderFromBytes`、`decodeValue`、`decodeTypedRecords`）。已构建的 `acc_wasm.wasm` 入库，所以加载器和 Node 测试不需要 Rust 工具链；`build.sh` 用 `--target wasm32-unknown-unknown` 重建。
4. **测试与文档。** `test/decoder.test.mjs` 锁住两条解码路径和错误路径（空输入、坏 tag、错误帧版本、把成帧字节喂给值解码器）；`crates/acc-wasm` 不在主 workspace（独立 crate，和 fluxen decoder 一样），随发布重建 wasm。
5. **fluxen 扩展的 decoder 换来源不换语义。** Phase 4 里它的 `acc` 依赖从仓内副本切到 acc 的 git 仓；`accrete`/`content` 仍是 fluxen 的。两个 wasm 产物（通用在 acc、fluxen 类型化在 fluxen）共享同一个按 lockfile 钉住的 codec crate。

## 考虑过的替代方案

- **整个扩展搬到 acc。** 否决：`accrete`/`content` 是 fluxen crate，acc 会反过来依赖 fluxen；而且解不了 fluxen 声明值帧的通用查看器不服务扩展的目的。
- **把 fluxen 词表的 wasm 放进 acc。** 否决：acc 会需要 fluxen 的 schema 和词表；通用解码器的边界就是“只解自描述层”。
- **各消费方各复制一份 JS 加载器。** 加载器很小，但 ABI 契约和测试应该跟格式 crate 在一起；一份加载器放在 wasm 旁边才不漂。

## 后果

- 任何工具都能用 `acc_wasm.wasm` 解 acc 的自描述层（值字节、类型化记录批），不依赖 fluxen。
- fluxen 保留自己的检查器和它的词汇专用 wasm；它对 acc 的唯一接触是钉版本的 crate。
- 通用 wasm 不携带作用域/词表状态；用词表 id 的消息会被它拒绝，必须由拥有词表作用域的消费方解码。
