# 0020 — struct 的 children 块：不需要字段名的自递归节点

> **语言：** [English](0020-children-block.md) · 简体中文

**状态：** Accepted（2026-12-30）——已落地：`Spec::Struct { children: Option<String> }`、wire `VERSION` 12、文档 flags 位 3 与尾部 children 区、descriptor 与 JSON text 边界键（默认 `children`）、`crates/acc/tests/children.rs`（`v0.12.0`）。
**日期：** 2026-12-30

## 背景

节点记录组成的树（XML 类数据、UI 节点树、菜单行）是自递归 struct：每个节点有一些命名字段和一份同 schema 的有序子节点列表。`Spec` 目前是有限的 inline 树：`SchemaVocab` ref（kind 26，ADR-0007）只会展开成有限树，写不出自引用 struct。绕法只能是 `variant` cell（逐值自带描述的字节，无 schema 校验），或固定深度嵌套的 struct 列表。

把子节点当成普通声明字段有两个问题：名字是数据名（节点完全可能有一个叫 `children` 的字段）；而装着同类型的命名字段本身仍然需要递归 schema。嵌套属于结构而不属于字段：节点的子级是有序的，画树或遍历树的消费方应该从 schema 一眼知道这个节点有子级块，而不是去翻字段表。children 块是**匿名嵌套**：文档里只有一份无名有序子列表、类型就是同一个节点 schema，所以没有字段格、线上也没有名字（只有 `Value`/JSON 边界键）。它不是通用图原语：边是定形记录（`in`、`out`、`body` 以及 schema 声明的一切），端点 id 就是普通的声明字段——schema 驱动的格本来就是位置式的、没有逐行字段名，所以一条边只需要一个普通 struct，而且边不会像节点树那样递归到自己。节点上的邻接表是普通的声明列表字段；没有内置的边块。

## 决定

1. **`Spec::Struct` 增加 `children: Option<String>`。** `None` 时 struct 的字节除帧版本外与现在完全一致。`Some(key)` 声明一个专用的有序子级块，其每一项都是这个 struct schema 自己的 document；`key` 是边界名，用于 `acc::Value` map 和 JSON text 对象（默认 `DEFAULT_CHILDREN_KEY = "children"`，由调用方选）。`Spec::node(fields, name)` 构造它。schema 校验拒绝空键，也拒绝与键同名的声明字段；声明了子级块的 struct 允许零字段（纯容器节点），否则仍守“至少一个字段”的旧规则。

2. **schema 语法。** struct flags 字节位 1 = 这个 schema 有子级块；位 2..7 仍保留且必须为 0。位 1 置位时，边界键紧跟 flags 字节、在字段之前，写作 `[len vint][UTF-8]`。不内嵌子 schema：子节点类型就是外层 struct 自己（自递归），所以 schema 仍是有限 inline 树，不引入命名定义段。

3. **document 布局。** 带子级能力的 struct 永远 flexible（flags 字节恒在）。文档 flags 字节位 3 = 子级块存在（非空）；位 4..7 保留。子级区是最后一个区，排在 variable cells 之后：`[payload_len vint][子文档...]`，每个子文档都是同 schema 的 document（不再各自加长度前缀；每个子文档靠自己的字段自定界）。不带 count：区的 `payload_len` 定界整个序列。子级列表缺席或为空时不写区、清位 3；位 3 置位但区为空是错误。子级块之前的各区偏移不变，所以声明字段上的 `field_span`/`decode_field` 不受影响。

4. **Value 树边界。** struct document 仍是 `Value::Map`：可选的子级条目用边界键，值是 `Value::List`，元素是子节点 document 的 `Value::Map`。空列表归一化为缺席（解码时没有子级就不出这个键）。open struct 中等于子级键的 map 键永远表示子级块，永远不会是 open 的额外字段；校验已经保证了边界键与声明字段不相交。

5. **JSON text。** `encode_json_with_spec` / `decode_json_with_spec` 按 schema 的边界键读写子级数组，递归使用同一 struct schema。键在声明 schema 时选（默认 `children`）；块键换成别的名字时，数据字段仍可以叫 `children`。`Spec::to_value` descriptor 用 `"children": "<key>"` 表示带子级块的 struct。

6. **JSON Schema 保持封闭。** `to_json_schema` 拒绝带子级块的 struct（接受的子集没有递归 `$ref`）；`from_json_schema` 永不产出它。递归节点的 JSON 边界以直接的 JSON text 为准。

7. **`AccTyped` derive 不变；声明层在 descriptor 里标 children。** `AccTyped` 派生的 struct 保持 `children: None`，derive 还没有子级属性。`AccWire`（声明层，fluxen 的 `Accrete` 这类递归 Rust 类型本来就能用）线上字节不动：可选的 `#[acc(children)]` 字段属性把 `TypeDesc.children` 置为 `true`，descriptor dump（`desc_to_json`）为那个 struct 类型输出 `"children": true`，消费方读声明层词表就能知道哪个节点类型带 children 块，不用猜字段名。这个标志只在 descriptor 层，不动 `VERSION` 字节。

## 否决的方案

- **`Spec::Self` / 可环的命名定义。** 通用递归引用能支持任意互相递归，但要改所有 schema 遍历（解析上下文、ref 展开、宽度分类），节点树形状并不需要；children 块是格式唯一需要的递归，而且它能顺带给出单独的区与 flag，单纯的自引用字段给不了这种布局。
- **普通声明字段 `children: list<self>`。** 递归机制一样要加，`children` 作为数据字段的冲突还在，而且子级列表与普通字段列表没有结构上的区分。
- **放在 variable cells 里的 `list<struct>` cell。** variable cell 必须走过前面每一个 variable cell 才到得了；零字段节点也无法在不给字段名的前提下声明它。尾部区带自己的 flag，从 flags 字节就能 O(1) 定位，也把 XML 类的顺序显式写进布局。
- **子级区带 count。** ADR-0015 已为 typed 布局否决 count 容器；区的 `payload_len` 定界序列，每个子文档自解码。
- **把子 schema 内嵌进 schema 头。** 那样每层都重复一遍节点 schema、没有上限；自递归让 schema 保持有限。

## 后果

- wire `VERSION` 11 → 12；v11 帧被版本字节拒绝。没有子级块的 struct 编码完全一致（schema flags 位 1 = 0、无键、文档位 3 = 0），已有数据的帧只有版本字节变化。
- `docs/internals/wire-format.md`、`docs/schema-descriptor.md`、README 双语孪生和 crate 模块文档补上 flags、键和区；PLAN Phase 14 跟踪这项工作。
- 对 `Spec::Struct` 穷举解构的消费方必须补字段（旧形状写 `children: None`）。
- `crates/acc-wasm` 按 wire 12 重建、Node golden 的版本字节更新；发布 `v0.12.0`。
