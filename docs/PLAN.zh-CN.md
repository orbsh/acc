# PLAN

> **语言：** [English](PLAN.md)（主版本） · 中文

每个阶段对应一份 ADR；设计细节写在 ADR 里，勾选项写在这里。

## Phase 0 —— 切出 workspace（已落地）

- [x] 从 fluxen 切出 `crates/acc` 并保留历史；加 `crates/acc_derive` 放 `AccWire` 派生（ADR-0001）。
- [x] 远程仓库 `github-fjord:orbsh/acc`（fetch）和 `iffy.me:ai/acc`（push）；独立版本，从 v0.2.0 开始。

## Phase 1 —— 带 schema 的类型化记录（ADR-0002）

- [x] `Spec` 描述符树：`null`/`bool`/`int`/`uint`/`float`/`str`/`dynamic`、`list`、`map`、带命名可选字段的 `struct`；作为带 tag 的紧凑 schema 值编码（ADR-0006），JSON 描述符形态保留为转换/显示；深度上限 64；重复字段名拒收。
- [x] `TypedRecords { schema, rows }`：线布局 `[schema][行数][行]*`；顶层 schema 必须是 struct；无 tag 的格；每个 struct 覆盖可选字段的 presence 位图；行和嵌套 struct 都是 `acc::Value` map，解码时缺席的可选键省略。
- [x] 编码期报错：缺必填字段、未知字段、格类型不对、schema 非法；解码期报错：输入截断、schema 非法。
- [x] 测试：每种类型的往返、嵌套 struct、struct 的 list/map、可选位图两态、错误用例，以及与 `Records` 在重复行场景下的大小比较（省掉逐格 tag）。
- [x] 文档同步：README 层次（typed records 已列出）、ADR-0002 状态。

## Phase 2 —— 词表接口（ADR-0003）

- [x] 带作用域的词表：`VocabId`（作用域）、`Vocab`（静态 `from_names` 的 id 为位置 + 1；只追加的 `new` + `intern`；id 从 1 开始，0 非法，永不复用）、`Vocabs` 带外注册表。
- [x] 消费处声明作用域 id：`encode_value_bytes_with_vocab` / `decode_value_bytes_with_vocab`，`TypedRecords::encode_with_vocab` / `decode_with_vocab`；id 键 map 用 `TAG_MAP_VOCAB`（v5 为 10，v6 由 ADR-0006 顺移到 11）；`VERSION` 4 → 5。
- [x] 词表只用于 map；struct 和 `Spec` 的字段名留在 schema 头里（没有词表化 schema 形态）。拒绝路径：未知作用域、未知键 id、重复键 id、无词表解 `TAG_MAP_VOCAB`。
- [x] 测试锁住内联和 id 两种字节布局、作用域隔离、id 稳定性、嵌套 map、类型化记录的动态格子；缓存字节的调用方指引记录在 ADR-0003。

## Phase 3 —— schema 互换（ADR-0004）

- [x] `Spec::to_json_schema` / `Spec::from_json_schema`：每种类型的嵌套转换（struct → 带 properties/required/`additionalProperties: false`/`x-acc-order` 的 object，optional → 从 required 省略，`uint` → `x-acc-kind: "uint"`，list → `items`，map → `additionalProperties`，dynamic → `true`，标量 → JSON 类型）。
- [x] 导入接受结构子集（含 `{}`/只有注释关键字 → dynamic，闭合 object → struct，带 `additionalProperties` 的 object → map），忽略注释关键字，遇到不支持的关键字、union 类型、元组 items、`false`、带 properties 的开放对象、畸形扩展直接拒绝而不是丢弃。
- [x] 测试：导出形状、嵌套往返、扩展驱动的顺序/required、无 `x-acc-order` 的回退顺序、dynamic 输入、拒绝清单、双向深度上限；映射和有损之处记录在 ADR-0004。

## Phase 4 —— 使用方（在各仓库跟踪）

- [x] fluxen（`8c8cdda`）和 reflux（`0b48fc8`）从仓内副本切换到 acc 的 git 依赖（v0.3.0，wire VERSION 5）；fluxen 的 devtools decoder 和 reflux 的 PyO3 绑定同样钉该仓库的 `acc`。
- [x] DevTools wasm 解码器改用本仓库的 acc（fluxen 的 `acc_decoder.wasm` 以 acc v0.3.0 重建，141 500 B）；fluxen 的扩展仍归 fluxen（ADR-0005）。
- [x] fluxen 已评估对 stamp 参数行用 typed records：保持 `Records`。v4 通用 schema 形态下这批是 2 388 B 对 2 516 B（约 5%）；v6 紧凑 schema 后是 2 346 B 对 2 516 B（170 B，约 6.8%）。仍用 `Records`：模板参数只有名字没有类型，混合类型的列会退化成 `dyn`、同时付 tag 和 schema 开销，且字节与 `Records` 不兼容（fluxen ADR 0037）。
- [x] okm 评估 acc 的值层/类型化行作为负载编码；决定由 okm 做。

## Phase 5 —— schema 作为一等带 tag 值（ADR-0006）

- [x] `TAG_SCHEMA = 0` 排值 tag 空间最前；通用值 tag 顺移一位（null 1 … `TAG_MAP_VOCAB` 11）；`VERSION` 5 → 6；通用 `decode_value` / `decode_value_vocab` 拒绝 tag 0。
- [x] 紧凑 schema 语法：每节点一个 kind 字节（null 0 … struct 9），struct 是字段数 + 名字 + kind/optional 字节（最高位 0x80），直接 `Spec` 编解码、不构造中间 `Value` 树；检查深度 64、重名、≤64 可选字段。两列 schema 58 B → 16 B；87 行批 2 388 → 2 346 B。
- [x] `Spec::to_value` / `Spec::from_value` 保留为 JSON 描述符转换（显示/JSON Schema 交换），不是线上形态。
- [x] 测试锁精确 schema 字节（tag 0、kind、optional 位），拒绝缺 tag / 未知 kind / 非法 optional 位，通用 `Value` 拒绝 tag 0；`crates/acc-wasm` 重建、Node golden 更新到 v6。

## Phase 6 —— schema 引用通过 schema 词表（ADR-0007）

- [x] schema 语法内增加 kind 10（`KIND_REF`）：optional 位 0x80 对引用照常有效；复合节点（`list`/`map`/`struct`）可引用，标量保持内联；不新增值 tag（`TAG_SCHEMA` 0 不变）。
- [x] `crates/acc/src/schema_vocab.rs` 的 `SchemaVocab` / `SchemaVocabs`：调用方拥有的带作用域表（`VocabId` 作用域，注册表与 map 键 `Vocabs` 分开），id 从 1 起（0 非法），静态 `from_specs` 或只追加 `intern`，id 稳定，表项校验（深度 64、重复字段、≤64 可选字段）。
- [x] 编码器内联根 schema、把匹配的嵌套复合节点替换成 2 字节引用：`Spec::encode_with_schema_vocab`、`TypedRecords::encode_with_schema_vocab`；解码器在任意位置解析引用（含外部根引用）：`Spec::decode_with_schema_vocab`、`TypedRecords::decode_with_schema_vocab`；未知 id、id 0、缺作用域、引用展开超深度 64、普通路径解 kind 10 全部拒绝。
- [x] `VERSION` 6 → 7；测试在 `crates/acc/tests/schema_vocab.rs`（压缩与往返、可选引用、标量不引用、静态/动态表、错误路径、深度上限）；acc-wasm 重建、Node golden 更新。

## Phase 7 — 透明 Bytes、保序 Map、带外 schema 行（ADR-0008）

- [x] `Spec::Bytes(Option<usize>)` kind 11 加宽度码；定宽编码时校验，变长带长度前缀；JSON 格为 base64；通用 tag 8 解码成 `acc:bytes:<base64>`；描述符/JSON Schema 形态。
- [x] map 编解码保持插入顺序（`acc::Value::Map` 的保序对列表；`serde_json` 的 `preserve_order` 只在边界树是 serde 树时需要，ADR-0018）。
- [x] `encode_value_with_spec` / `decode_value_with_spec`（schema 带外提供，可选 map 键词表作用域），从 crate 根导出；早先的 JSON 树版本 `encode_with_spec` / `decode_with_spec` 已由 ADR-0018 移除。
- [x] 下游切换（fluxen/reflux golden 与版本字节）。

## Phase 8 —— 唯一一种前缀单调无符号 varint（ADR-0011）

- [x] 把 `Writer::put_varint` / `Reader::get_varint` 的 LEB128 换成 okm 的前缀单调布局（宽度由前导 1 位数给出，负载大端，宽度 9 = `0xFF` + 8 字节 `u64`）；所有 schema id、个数、长度、值、类型化格和访问跳过都用它。
- [x] ZigZag 在新无符号编码之上保持不变；拒绝截断输入和非最小宽度。
- [x] `VERSION` 8 → 9；`crates/acc/src/lib.rs` 增加宽度边界（`0`、`127`、`128`、`1000`、`16383`、`16384`、`u64::MAX`）的 golden/往返测试和非最小拒绝测试；acc-wasm 重建并更新 Node golden；修订 `v0.7.0`。

## Phase 9 —— 逐条目的 map 键形态（ADR-0012；被 ADR-0014 吸收）

- [x] 作为 ADR-0014 的一部分在 `VERSION` 10 落地（Phase 11）：variant map 条目用同一个键 vint（`0` + 内联字符串，`n >= 1` 词表 id），编码是只读解析器，schema 驱动的 `map<V>` 格共用同一键语法，旧的 map 级 tag 分裂退役。

## Phase 10 —— variant 头字节携带载荷长度（ADR-0013；被 ADR-0014 吸收）

- [x] 作为 ADR-0014 的一部分在 `VERSION` 10 落地（Phase 11）：每个 variant 值都用头字节 `payload_len << 4 | type`（0..14 内联，15 = 转义 vint），载荷长度受限并正好读完，`str`/`bytes`/`array`/`map` 去掉内层长度/count，`skip_variant` 按头跳过整棵子树。

## Phase 11 —— 存储优先值模型，`VERSION` 10（ADR-0014）

- [x] schema kind 0..25 及参数：null、bool、u8..u64、i8..i64、f32/f64、fixed_bytes(N)、uuid4/uuid7、vocab<W>、quant<P>、offset(base)、vint<W>、str、bytes、list<T>、map<V>、struct（带 `open` 标志）、variant、ref（kind 25）；定宽格大端；`Spec`/`Value`/JSON Schema/描述符同步。
- [x] struct 文档布局：`定宽 | flags | 位图? | 可选定宽 | 根 variant 段 | 变长格`；退化布局（纯定宽无 flags；纯开放归一化为根 `variant`）；flags 位 optional/variable/variant-present；无逐区长度。
- [x] variant 层：头字节 `payload_len << 4 | type`（类型 1 uint、2 int ZigZag vint、3 f64 BE、4 bool、5 null、6 str、7 bytes、8 array、9 map；0 留给 schema，10..15 空闲）；载荷边界校验；按头长度跳过。
- [x] variant map 与类型化 `map<V>` 格的逐条目键（只读词表解析；跨形态重复检测；未知 id 与缺作用域拒收）；类型化 `list<T>`/`map<V>` 格带 `payload_len` 框与定宽元素打包。
- [x] 类型化 collection：`[schema 值][容器 kind 字节][数据区]`；`TypedRecords` 是 struct schema 上的 array 情形；schema 词表引用改号为 kind 25。
- [x] 测试：`crates/acc/tests/wire_v10.rs` 锁定 wire-format 参考字节与 v10 全部 kind；既有测试套件同步（typed records、transparent bytes、random access、schema vocab、vocab、JSON Schema）；`cargo test --offline` 与 `cargo clippy --offline --all-targets` 全绿。
- [x] 文档同步：`docs/internals/wire-format.md` 成为唯一字节参考；`docs/internals/value-codec.md` 随 v9 格式删除；README/ADR-0012/0013/0014 与模块文档更新。
- [x] 下游切换：fluxen/reflux 依赖钉与 golden、`acc-wasm` 重建（`acc_wasm.wasm` + Node golden）、okm v2 依赖钉与适配器、`bindings/acc-py`，以及 ADR-0014 §5 列出的 okm 编码文档/ADR 搬到 acc。

## Phase 12 —— 运行时编码选项（ADR-0016）

- [x] `Options` 值（旋钮 `int_encoding`；`Default` = compact；`Options::COMPACT` / `Options::FIXED`；`with_int_encoding`）取代 `crates/acc/src/typed.rs` 里的 `TypedProfile` / marker 预设。
- [x] `TypedCell` / `TypedDocument` 去掉类型参数（`fixed_width(opts)`、`typed_spec(opts)`、encode/decode 带 `&Options`，随 `depth` 下传）；`encode_typed_bytes[_with]` / `decode_typed_bytes[_with]`；删除 `*_as::<T, P>`。
- [x] `AccTyped` derive 去掉 profile 属性解析和生成的 profile 方法；`AccTyped` struct 上的 `#[acc(...)]` 是编译错误并提示传 `Options`。
- [x] 测试：profile 测试改写为 `Options` 版本（compact/fixed 的 spec 与字节、`Options::FIXED`、builder 覆盖）；README/README.zh-CN 的声明面与 Ideas #7 更新；wire `VERSION` 仍为 10。

## Phase 13 —— enum schema kind 与整齐的 kind 编号（`VERSION` 11，ADR-0019）

- [x] schema kind 重编号：定宽 kind 0..17 不变；变长 kind 变为 18 `vint`、19 `str`、20 `bytes`、21 `list`、22 `map`、23 `struct`、24 `enum`、25 `variant`、26 `ref`；`VERSION` 10 → 11；kind 常量、schema 语法、wire 文档与夹具同步；旧 v10 帧拒收。
- [x] `Spec::Enum { variants: Vec<EnumVariant> }`、`EnumVariant { name, ty }`：schema 语法 kind 24 载荷 = `variant_count` vint（1..=65536）+ 每变体非空唯一名 + 嵌套载荷 schema（unit 用 `Spec::Null`）；深度上限 64 适用；描述符 `to_value`/`from_value` 拼 `{"enum": [{"name": ..., "type": ...}]}`；`to_json_schema` 拒绝 `Enum`；直接 JSON 文本用单键对象 `{"Name": <payload>}`（unit 用 `{"Name": null}`）。
- [x] 值编解码：enum 单元格 = 标签（count ≤ 256 为 1 字节，257..=65536 为 2 字节大端；标签 ≥ count 拒收）+ 所选变体的载荷单元格；unit 只有标签；根 enum 文档就是该单元格（无 flags/bitmap）；required 字段进变长格（flags bit 1，不占 bitmap 位）；optional 字段占共享 presence bitmap，absent 零字节；不含 enum 字段的结构体保持 v10 原字节。
- [x] `AccTyped` derive 支持 enum：`TypedCell` + `TypedDocument`；unit / newtype / 命名 / 元组变体（`Spec::Null`、载荷 schema、元组字段用 `f0`、`f1`……的 `Spec::Struct`）；字段类型映射解析出 `Spec::Enum`；泛型仍拒；enum 上的 `#[acc(open)]` 拒；`Option<E>` 字段可用；`Options` 不改标签。
- [x] 测试：kind 24 的 schema 字节；256/257 变体的标签宽度边界；标签 ≥ count 拒收；根 enum 文档布局对比字段 enum 的 flags/bitmap（required/optional present/absent）；unit/newtype/命名/元组往返；非 enum 结构体字节除 `VERSION` 外与 v10 相同；schema 词表引用与随机字段访问遇 enum 字段；描述符和 JSON 文本往返；JSON Schema 拒绝；`AccTyped` enum derive 测试；`cargo test --offline` 与 `cargo clippy --offline --all-targets` 全绿。
- [x] 文档同步：`docs/internals/wire-format.md` 的 kind 表（0..26）与 enum 单元格/标签规则、`docs/schema-descriptor.md`、README/README.zh-CN 的 schema kind 与声明面、模块文档；ADR-0019 状态 Accepted。
- [x] `crates/acc-wasm` 按 wire 11 重建并重新生成 Node golden；发布 `v0.11.0`。
- [x] 下游切换：okm v0.6.6（含四个 binding 锁）、fluxen v0.9.3（含 DevTools 解码 wasm）、reflux v0.6.12、prism v0.6.1，effector/induction/gravity/skiff/ludifex 锁跟新；aura/krystallizer 锁跟新（gitignore）。

## Phase 14 — struct children 块（`VERSION` 12，ADR-0020）

- [x] `Spec::Struct { children: Option<String> }`、`Spec::node`、`DEFAULT_CHILDREN_KEY`；校验拒绝空键和与键同名的字段；只有带 children 块时才允许空字段列表。
- [x] schema 语法：struct flags 位 1 + 边界键 `[len vint][UTF-8]` 位于字段之前；位 2..7 保留；解码器校验。
- [x] 文档布局：带子级能力的 struct 恒为 flexible；flags 位 3 = children 在场；尾部区 `[payload_len vint][子文档...]`（每个子文档自定界、无逐子长度前缀）；位 3 置位但区为空拒收；深度受 `MAX_DEPTH` 限制。
- [x] 边界：`Value` map 里以键为名的条目（`Value::List`）、JSON text 同键读写（默认 `children`，支持自定义键）、descriptor `"children": "<key>"`、JSON Schema 导出拒绝 children struct、`TypedRecords` 行保留该块、随机访问偏移不变。
- [x] 测试：`crates/acc/tests/children.rs`；`cargo test --offline` 与 `cargo clippy --offline --all-targets` 全绿。
- [x] 文档同步：ADR-0020（匿名嵌套说明；图边/邻接不需要块）、wire-format、schema-descriptor、README 双语孪生、ADR 索引。
- [x] `crates/acc-wasm` 按 wire 12 重建，Node golden 更新；发布 `v0.12.0`。

- [x] 声明层：`AccWire` struct 字段上的 `#[acc(children)]` 置 `TypeDesc.children`；`desc_to_json` 增 `"children": true`；线上字节不变；`crates/acc/tests/derive_roundtrip.rs` 锁定该标志；发布 `v0.12.1`。

## Phase 15 — 声明层保序 `Map<T>`（ADR-0021）

- [x] `crates/acc/src/map.rs`：插入保序 `Map<T>`（IndexMap 语义、字符串键、无新依赖），`encode_with_vocab`/`decode_with_vocab` 使用逐项 map key 语法，拒绝重复 key，可选 `serde` feature 支持。
- [x] `AccWire` derive：`child_desc` 解包 `Map<T>`，让嵌套声明类型仍出现在 `vocab_json`；泛型 `Map<T>` 字段通过 `Encode`/`Decode` 编码。
- [x] 测试：`crates/acc/tests/declared_map.rs`（顺序、替换/删除、wire 字节、词表拼写、重复/未知 id 错误、`AccWire` struct roundtrip）；`cargo test --offline` 与 clippy 通过。
- [x] 文档同步：ADR-0021 双语、ADR 索引、README 双语声明面、模块文档；`acc::VERSION` 保持 12。

## 阶段之外已落地

- [x] Rust 直接 typed 编码：`AccTyped` 派生、`TypedCell` / `TypedDocument`、一字节乐观 `payload_len` 回填、文档级定宽/vint profile（ADR-0015）。
- [x] `crates/acc-wasm` —— 通用 wasm 解码器（通用值、类型化记录批）、JS 加载器、Node 测试、入库的 wasm（ADR-0005）；acc-wasm 是独立 crate，用 `--target wasm32-unknown-unknown` 构建。
- [x] Open typed 文档：`#[acc(open)]` 声明 schema 为 open（`Spec::Struct { open: true }`），derive 生成 `TypedOpenDocument`，Rust 形状是 `(T, Value)`（variant map/Null extras；空 map 或 Null 不写 root segment；closed 仍是 `T` 并拒绝未知字段）；open 位是 schema 状态，不按值推断；完全动态的数据用 `Spec::Variant` / `acc::Value`。
- [x] JSON 文本 ↔ acc 字节直转（ADR-0017）：`encode_value_json` / `decode_value_json`（及 `_with_vocab`）按容器回填 variant 头；不建 `serde_json`/`acc::Value` 树、无 sizing pass；与树路径的一致性测试。
- [x] `acc::Value` 是唯一的值树；`serde_json` 移出依赖图（仅 dev-dependency），浮点文本用 `ryu`，可选的 `serde` feature 为 `acc::Value` 实现 `Serialize`/`Deserialize`，新增 `value_to_json_text`；`TypedRecords` 的行是 `acc::Value` map；删除 `encode_with_spec`/`decode_with_spec` 与 JSON 文档 cell 编解码器（ADR-0018）。线上格式不变，`VERSION` 仍为 10；`acc-wasm` 已重建且 Node 测试通过。
