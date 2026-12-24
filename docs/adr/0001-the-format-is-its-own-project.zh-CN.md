# 0001 — 格式是一个独立项目

> **语言：** [English](0001-the-format-is-its-own-project.md)（主版本） · 中文

**状态：** 已接受（2026-12-21）—— 已落地：从 fluxen 切出保留历史的 workspace；远程仓库在 github-fjord 和 iffy.me；打 tag v0.2.0。

## 背景

`acc` crate 起初在 `fluxen` 的 workspace 里（该仓库的 ADR 0080）。它本身已经是通用的：只依赖 `thiserror`（加上浮点文本用的 `ryu` 和可选的 `serde` feature，ADR-0018），没有任何代码引用 fluxen 类型。它的派生（`AccWire`）也只引用 `::acc::*` 路径，只是和 fluxen 自己的派生一起放在 `accrete_macro` 里。

这个格式的使用方已经超出 fluxen：reflux 携带同一编解码器的 Python 绑定和 Rust SDK，DevTools 扩展带一个值层的 wasm 解码器，okm 正在评估把值层和类型化行作为负载编码。格式工作也有自己的节奏：v3 和 v4 两次线格式变更都连带 reflux 重编、wasm 重建和 golden 重写——一个库的发布成本原本挂在 UI 项目的发布线上。接下来的步骤（带 schema 的记录批、词表接口、JSON Schema 转换）是格式决定，不是渲染器决定。

## 决定

1. **acc 是独立的 workspace**：`crates/acc`（编解码器）和 `crates/acc_derive`（`AccWire` 派生）。版本和 tag 独立于 fluxen；v0.2.0 是独立项目的第一个发布。
2. **使用方走 git 依赖。** fluxen、reflux 和 DevTools 解码器钉 acc 仓库的提交；没有仓库按路径依赖兄弟目录。
3. **边界是词表与机制。** acc 拥有帧、声明值编码、通用值层、`Records`、类型化记录、schema 描述符及其互换、词表接口。fluxen 保留自己的闭合词表（节点类型、动作 kind）以及模板/stamp 展开语义。okm 保留自己的键、有序整数和 slot 布局；acc 在那边只是负载编码的候选。
4. **最初的仍留在最初的地方。** fluxen ADR 0080 继续记录渲染器为什么用 schema 驱动编码取代 CBOR；项目层面的决定搬到这里。

## 考虑过的替代方案

- **把 acc 留在 fluxen 里。** 当前最省事（一个 workspace，不需要两者之间的版本钉），但把通用格式和某一个渲染器的发布线绑在一起，每次格式变更都要走 UI crate 的 tag，也让非 fluxen 使用方（reflux 绑定、devtools wasm、okm）只为了解字节就要依赖渲染器。终态是多个使用方且格式有自己的 schema，因此否决。
- **编解码器和派生合一个 crate。** proc-macro crate 不能导出编解码器的运行时类型；像 serde 那类格式一样拆成 acc 和 acc_derive 是标准做法，而且 `AccWire` 本来就可分离（只引用 `::acc::*`）。

## 后果

- 变更线格式意味着推 acc 并更新下游钉的版本；fluxen、reflux、devtools 各自在 lockfile 里带一个修订，而不是兄弟路径。
- `acc` 不知道 fluxen 的类型；fluxen 的动作列表现在是在 acc trait 上的手写编解码，这一点在之前就已经如此。
- 格式的文档、PLAN 和 ADR 放在这个仓库；fluxen 的 ADR 0080 保留为最初记录。
