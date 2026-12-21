# PLAN

> **语言：** [English](PLAN.md)（主版本） · 中文

每个阶段对应一份 ADR；设计细节写在 ADR 里，勾选项写在这里。

## Phase 0 —— 切出 workspace（已落地）

- [x] 从 fluxen 切出 `crates/acc` 并保留历史；加 `crates/acc_derive` 放 `AccWire` 派生（ADR-0001）。
- [x] 远程仓库 `github-fjord:orbsh/acc`（fetch）和 `iffy.me:ai/acc`（push）；独立版本，从 v0.2.0 开始。

## Phase 1 —— 带 schema 的类型化记录（ADR-0002）

- [x] `Spec` 描述符树：`null`/`bool`/`int`/`uint`/`float`/`str`/`dynamic`、`list`、`map`、带命名可选字段的 `struct`；作为通用 acc 值编码解码；深度上限 64；重复字段名拒收。
- [x] `TypedRecords { schema, rows }`：线布局 `[schema][行数][行]*`；顶层 schema 必须是 struct；无 tag 的格；每个 struct 覆盖可选字段的 presence 位图；行和嵌套 struct 都是 JSON 对象，解码时缺席的可选键省略。
- [x] 编码期报错：缺必填字段、未知字段、格类型不对、schema 非法；解码期报错：输入截断、schema 非法。
- [x] 测试：每种类型的往返、嵌套 struct、struct 的 list/map、可选位图两态、错误用例，以及与 `Records` 在重复行场景下的大小比较（省掉逐格 tag）。
- [x] 文档同步：README 层次（typed records 已列出）、ADR-0002 状态。

## Phase 2 —— 词表接口（ADR-0003）

- [x] 带作用域的词表：`VocabId`（作用域）、`Vocab`（静态 `from_names` 的 id 为位置 + 1；只追加的 `new` + `intern`；id 从 1 开始，0 非法，永不复用）、`Vocabs` 带外注册表。
- [x] 消费处声明作用域 id：`encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`，`TypedRecords::encode_with_vocab` / `decode_with_vocab`；id 键 map 用 tag 10（`TAG_MAP_VOCAB`）；`VERSION` 4 → 5。
- [x] 词表只用于 map；struct 和 `Spec` 的字段名留在 schema 头里（没有词表化 schema 形态）。拒绝路径：未知作用域、未知键 id、重复键 id、无词表解 tag 10。
- [x] 测试锁住内联和 id 两种字节布局、作用域隔离、id 稳定性、嵌套 map、类型化记录的动态格子；缓存字节的调用方指引记录在 ADR-0003。

## Phase 3 —— schema 互换

- [ ] `Spec` 的 JSON Schema 导出（struct → object + required + `x-acc-order`，list → array，map → additionalProperties，dynamic → 不受约束，标量 → JSON 类型）。
- [ ] JSON Schema 导入到 `Spec`，相同约定；嵌套 schema；记录映射表和有损之处。

## Phase 4 —— 使用方（在各仓库跟踪）

- [ ] fluxen 和 reflux 从仓内副本切换到 acc 的 git 依赖。
- [ ] DevTools wasm 解码器改用本仓库的 acc（需要时加 acc_derive）。
- [ ] fluxen 考虑对重复形状的批使用 typed records（例如 stamp 参数行）。
- [ ] okm 评估 acc 的值层/类型化行作为负载编码；决定由 okm 做。
