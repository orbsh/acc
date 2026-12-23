# 0016 —— 运行时编码选项取代编译期 profile

> **语言：** [English](0016-runtime-encoding-options.md)（主版本） · 中文

**状态：** Accepted（2026-12-23）——已落地于 `crates/acc/src/typed.rs`（`Options`、`IntEncoding`、带 `opts: &Options` 的 `TypedCell` / `TypedDocument`、`encode_typed_bytes_with` / `decode_typed_bytes_with` 与文档格辅助函数）、`crates/acc/src/lib.rs`（重导出）与 `crates/acc_derive/src/typed.rs`（无编码属性；`#[acc(...)]` 拒收并提示 `Options`）；测试见 `crates/acc/tests/typed_derive.rs` 以及派生的拒收单元测试。取代 [ADR-0015](0015-container-lengths-and-direct-rust-encoding.zh-CN.md) 的 `TypedProfile` / `#[acc(profile = ...)]` 机制；ADR-0015 的布局、回填与 typed trait 决策保留。wire 格式不变（`VERSION` 10）：选项只在格式已有的 kind 之间选择。

## 背景

ADR-0015 给 `AccTyped` 加了文档级 profile：带一个关联常量 `INT_ENCODING` 的 `TypedProfile` trait、两个零大小 marker 类型 `FixedProfile` 和 `VintProfile`、`DefaultProfile = VintProfile`、derive 生成的 `TypedDocumentFor<P>` / `TypedCellFor<P>` 实现，以及可选的 `#[acc(profile = "...")]` 属性（生成固定名字的便捷方法 `encode_<name>`、`decode_<name>`、`typed_spec_<name>`）。`crates/acc_derive` 的属性解析只认字面量字符串 `"fixed"` 和 `"compact"`。

一旦想要第二个旋钮（容器框法、map 键词表、字符串格形态……），三个局限立刻出现：

- 每个组合是一个独立类型：预设随旋钮数增长，每个预设还需要 marker 类型、属性字面量、`acc_derive` 里的一条解析分支。
- 选择只在编译期生效。运行时声明的存储表（okm 的 meta face schema、配置文件、每表声明）带不了选项值；调用方只能分支到两个单态化调用点。
- Rust 类型层没有可读的「默认 + 改一个旋钮」；组合名字得靠记忆，就是组合爆炸的文档问题。
- 属性住在字符串解析器里：跨 crate 的可组合性差——生成代码要选布局（okm 的 derive 或任何宏）就得吐字面量属性串。

属性从来不是选布局必需的：derive 的实现本来就对 `P` 泛型，不写属性时 `encode_typed_bytes_as::<T, FixedProfile>` 就能用；属性只生成便捷方法。（目前没有下游仓库用 `AccTyped`：okm 自建 `Spec` 走 spec 驱动编解码，fluxen 用声明层 `AccWire`。）

## 决策

1. **Options 是运行时值，带默认和预设。** `crates/acc/src/typed.rs` 里的 `pub struct Options { int_encoding: IntEncoding }`；`Default` 是 compact（`IntEncoding::Vint`）。预设是关联常量：`Options::COMPACT`（即默认）和 `Options::FIXED`。改一个旋钮：`.with_int_encoding(IntEncoding::Fixed)` 返回副本；旋钮通过 `.int_encoding()` 读取。以后加旋钮只加字段、枚举和 `with_*` setter——不加 marker 类型、不加预设名字、不加属性字面量。

2. **typed trait 去掉类型参数。** `TypedCell` / `TypedDocument` 直接实现（没有 `TypedCellFor<P>` / `TypedDocumentFor<P>`）：
   - `fn fixed_width(opts: &Options) -> Option<usize>`（原 `const FIXED_WIDTH`），
   - `fn typed_spec(opts: &Options) -> Spec`，
   - `fn encode_typed_cell(&self, w: &mut Writer, opts: &Options, depth: usize) -> Result<(), Error>` 及解码对应方法，
   - `TypedDocument::encode_typed_document` / `decode_typed_document` 带 `opts: &Options`，随 `depth` 一起往下传。嵌套的 derive struct 与容器格传同一个引用，一份文档只跟一个选项值。

3. **API。** `encode_typed_bytes(&v)` / `decode_typed_bytes(bytes)` 签名不变，用 `Options::default()`（compact）。新增 `encode_typed_bytes_with(&v, &opts)` / `decode_typed_bytes_with(bytes, &opts)`；嵌套格辅助函数改为 `encode_typed_document_cell[_with]` / `decode_typed_document_cell[_with]`。删除 `*_as::<T, P>` 函数、`TypedProfile`、`FixedProfile`、`VintProfile`、`DefaultProfile`、`TypedCellFor`、`TypedDocumentFor`。

4. **derive 不再接编码属性。** `#[derive(AccTyped)]` 生成 typed 实现；唯一接受的 `#[acc(...)]` 标记是 `#[acc(open)]`，它声明 schema 的 open root variant segment（`Spec::Struct { open: true }`，对应 `TypedOpenDocument` 和 `(T, Value)` 形状），不是编码 profile。其它 `#[acc(...)]` 属性是编译错误，提示改传 `Options`。生成器（okm 的 derive 或任何宏）发出带选项值的调用，不吐编码属性串。

5. **wire 格式不变。** 选项只在 v10 已有的 kind 之间选择：`IntEncoding::Fixed` 把 `u16` / `u32` / `u64` 映到 `U16` / `U32` / `U64` 定宽格；`IntEncoding::Vint` 映到 `Vint(2)` / `Vint(4)` / `Vint(8)` 变长格（`u8` 与有符号整数保持定宽）。schema 仍记录结果 kind、仍是契约；解码必须拿到与编码相同的选项（不匹配时 schema/格校验失败，与以前的 profile 不匹配一样）。`VERSION` 仍是 10。

## 后果

- 每个无符号整数格编码时对选项做一次分支（循环不变、可预测）；其他 kind 的布局与选项无关。`fixed_width` 变成 spec 驱动编解码已经在用的同一个运行时判定（`fixed_width(spec)`），不再有一份平行的编译期版本。
- 选项变成数据：可存、可经泛型代码传、可按表运行时选取；嵌套类型靠构造跟随。
- acc 0.x 上的破坏性 API 变更，wire 不变：泛型 trait、`*_as` 函数与 profile 属性都删除。

## 被否决的替代方案

- **const 泛型 `Options<const VINT: bool>`**：保住单态化，但每个组合仍是类型，不能运行时选，改预设的一个旋钮要类型级 setter；组合数只是从属性挪到类型参数。
- **运行时枚举分派到单态化调用**（`match opts { ... => encode_typed_bytes_as::<T, FixedProfile>(..) }`）：封闭预设集保住编译期函数体，但 match 分支随旋钮相乘，仍没有开放组合。
- **编译期预设与运行时 `Options` 并存**：同一个旋钮两套机制；只能留一套。
- **把每个旋钮都写进 derive 属性**（`#[acc(ints = "...", ...)]`）：字符串拼的旋钮袋子，校验推进 proc macro，属性跨 crate 不可组合；ADR-0015 反对字段级属性的理由仍然成立。
