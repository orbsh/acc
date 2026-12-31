# acc wire v11 → v12 迁移指南

**读者：** 编解码 `acc` 帧或使用 `Spec`/`TypeDesc` 描述符的 Rust/非 Rust 消费方（fluxen、reflux 的 `bindings/acc-py`、prism、gravity、okm、effector、induction）。

**版本：** `acc` v0.11.0（`VERSION` = 11）→ v0.12.0（`VERSION` = 12）；v0.12.1 增加声明层 children 标志；v0.12.2 增加 `acc::Map<T>`，不再抬线版本。依据 ADR 0020（children 块）与 ADR 0021（有序 map）。

## 变化

1. **带版本头的 acc 帧版本字节变为 12。** 解码器在版本检查处拒绝所有 v11 帧（`expected 12, got 11`）。无版本头的 variant 值不受该字节影响，但所有读写带版本头帧的双方必须一起升级。
2. **`Spec::Struct` 新增 `children: Option<String>`。** 这是 Rust API 的破坏性变化：
   ```rust
   Spec::Struct { fields, open, children }
   ```
   已有的结构体字面量/穷举模式要补 `children: None`，或改用 `..` / `Spec::structure(fields)`。递归节点 schema 用 `Spec::node(fields, key)`（边界键默认 `DEFAULT_CHILDREN_KEY = "children"`）。校验拒绝空键以及和边界键同名的声明字段；只有声明 children 块时才允许零字段。
3. **children struct 的新 schema/文档布局。** schema 的 struct flags 位 1 表示有 children 块，字段之前写边界键 `[len vint][UTF-8]`；文档 flags 位 3 表示末尾有 children region `[payload_len vint][child docs...]`（每个 child 是同一个 struct schema，无单 child 前缀/计数）。没有 children 块的 struct 编码完全不变，只有帧版本字节变化。
4. **边界表示。** `Value` 在边界键（默认 `"children"`）下放 `List`，空子级归一为缺席；JSON text 递归使用同一键；descriptor 写作 `{"struct": [...], "children": "<key>"}`；JSON Schema 导出拒绝 children struct（递归 `$ref` 不在接受子集内）。
5. **`TypeDesc` 新增 `children: bool`。** 手写 descriptor 字面量要补 `children: false`（或 `..Default::default()`）。`AccWire` 在字段上写 `#[acc(children)]` 会设置 `TypeDesc.children = true`、`desc_to_json` 输出 `"children": true`，不改变线字节；`AccTyped` derive 不变，暂不支持 children 属性。
6. **v0.12.2 新增（不抬线版本）：`acc::Map<T>`。** 字符串键、保持插入顺序（替换保留原位置，删除保持其余顺序，拒绝重复键）；`AccWire` derive 在子描述符中展开 `Map<T>`；`encode_with_vocab`/`decode_with_vocab` 走逐项 map key 语法（`0` + 内联字符串或词表 id）。已有帧不变。

## 未变化

- variant/value 层（`acc::Value`、storage-first 模型、JSON text）不变。
- v11 的闭集 `enum` schema kind 与 kind 编号不变。
- 无 children 块的 `AccWire` struct 布局和 `AccTyped` 布局不变。
- `acc::VERSION` 因 `Map<T>` 保持 12。

## 迁移清单

1. 将 `acc`/`acc_derive` 升到 `>= 0.12.0`（需要 `Map<T>` 用 `0.12.2`）；刷新 lockfile 与内嵌 wasm 解码器（本仓 `crates/acc-wasm/acc_wasm.wasm` 和 Node golden 已改为 wire 12 版本字节）。
2. 修复所有 `Spec::Struct` 构造/模式匹配的 `children` 字段；优先用 `Spec::structure` / `Spec::node`。手写 `TypeDesc` 补 `children: false`。
3. 更新带版本头的 golden 向量：首字节 `0x0b` → `0x0c`；保留 v11 夹具的话，把它们标成旧版本拒绝用例。
4. 序列化 `Spec` descriptor 时保留可选 `"children": "<key>"` 字段，不要在 struct 上拒绝它；使用 JSON Schema 导出的路径不要放递归节点类型，改用 `Value`/JSON-text 或声明层。
5. 递归节点类型在 `AccWire` 声明层用 `#[acc(children)]` 标记子级字段，或在 typed 文档用 `Spec::node`；图的边仍是带端点 id 的普通字段，不是 children 块。
6. 用两类用例跑 codec round-trip：无 children 块的 struct（除版本字节外逐字节一致）和递归节点 struct（`Value`、JSON text、`field_span`/随机访问都通）。

## 参考

- ADR 0020 — `docs/adr/0020-children-block.md`
- ADR 0021 — `docs/adr/0021-ordered-map-in-declared-layer.md`
- 线格式 — `docs/internals/wire-format.md`；descriptor — `docs/schema-descriptor.md`
