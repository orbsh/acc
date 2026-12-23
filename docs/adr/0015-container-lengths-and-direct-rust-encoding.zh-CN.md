# 0015 — 容器载荷长度与 Rust 类型直接 typed 编码

> **语言：** [English](0015-container-lengths-and-direct-rust-encoding.md)（主版本） · 中文

**状态：** Accepted（2026-12-22）——已落地于 `crates/acc/src/typed.rs`（`TypedCell`、`TypedDocument`、`encode_typed_bytes`、`decode_typed_bytes`、`encode_typed_document_cell`、`decode_typed_document_cell`）、`crates/acc/src/lib.rs`（`Writer::reserve_payload_len` / `finish_payload_len`）与 `crates/acc_derive`（`AccTyped`）；测试见 `crates/acc/tests/typed_derive.rs`。wire 格式不变：ADR-0013 拥有 variant 头，ADR-0014 拥有文档布局与 typed `payload_len` 格；本记录拥有编码策略以及建立在其上的 Rust 类型直接编码器。编译期 profile 机制（决策 3：`TypedProfile`、`FixedProfile` / `VintProfile`、`#[acc(profile = ...)]`）已被 [ADR-0016](0016-runtime-encoding-options.zh-CN.md) 取代：布局选择是传给 encode/decode 的运行时 `Options` 值，derive 不再接编码属性；布局、回填与 typed trait 决策保留。

## 背景

v9 的容器存元素个数（count）。v10 只存一个字节长度（typed `list` / `map` / 嵌套 `struct` 的 `payload_len` vint，variant 数组/map 则是头字节里的长度）。长度让复合值可以 O(1) 跳过和边界校验：读前缀、越过载荷，不解码子元素。对变长元素，count 做不到这一点；对定宽元素，count 可以从字节长度反推（`payload_len / width`）。

写侧因此有顺序代价：长度必须在载荷之前，编码器不能先写元素再结束容器，除非事先知道长度，或者预留空间后回填。主序列化路径是 Rust 值到 acc 值的映射，JSON 只是边界/交换路径，不是驱动场景。下面先比较各方案，再给出实现选择。

## 决策

1. **只保留 `payload_len` 一个定界字段，不再存 count。** 容器带自己的编码字节长度，不再同时带元素个数。count 需要每个容器多一个 vint，重复同一事实（两个字段可能互相矛盾），而且写的时候长度仍然必须先知道，编码收益为零。定宽 list 的个数是 `payload_len / width`；变长 list/map 的个数只能通过走载荷求出，这和不存长度只存 count、无法跳过时的情况一样。
2. **Rust 类型直接 typed 编码器采用一字节乐观回填。** `Writer` 先为 `payload_len` 预留一个占位字节，子节点直接写进目标缓冲，随后原地填 vint。`payload_len < 128` 时直接覆盖占位字节；更宽时在占位处插入差额字节，把该容器的载荷整体右移一次（`copy_within`）。不需要逐容器临时缓冲，也不需要第二遍 sizing。实现为 `Writer::reserve_payload_len` / `Writer::finish_payload_len`，供生成的 typed cell 使用。
3. **`AccTyped` 从 Rust 字段直接生成 v10 typed 布局，并由文档级 profile 参数化。** derive 生成泛型 `TypedDocumentFor<P>` / `TypedCellFor<P>` 实现（`P: TypedProfile` 是零大小的编译期 marker），以及默认 `TypedDocument` / `TypedCell` API；后者固定为 `DefaultProfile = VintProfile`（compact）。因此不写 profile 属性时类型默认使用 `compact`；`#[acc(profile = "fixed")]` / `#[acc(profile = "compact")]` 按固定名字显式选择内置 profile；derive 为每个选中的 profile 生成固有方法 `encode_<name>`、`decode_<name>`、`typed_spec_<name>`。profile 是一个固定的预设，不是自由名字配独立参数：`fixed` 是 `FixedProfile`（`u16`/`u32`/`u64` → `U16`/`U32`/`U64` 定宽 cell），`compact` 是 `VintProfile`（默认；`u16` → `Vint(2)`、`u32` → `Vint(4)`、`u64` → `Vint(8)` 变长 cell；`u8` 保持 `U8`，因为 schema 没有 `Vint(1)` 宽度）。新增或修改预设是 acc 的改动，不是每个文档自由混搭参数；文档属性无法产生 `profile = "fixed"` 却配 vint 整数这种自相矛盾的组合。确实需要自定义布局时仍可手写 `TypedProfile` 实现。okm 这类存储消费方在自己的生成代码里选 `fixed`（其 derive 生成 fixed profile 实现），所以应用类型不需要写 profile 属性。有符号整数、浮点、bool、字符串、`Vec<T>`、`BTreeMap<String, V>`、`Option<T>` 字段、嵌套 `AccTyped` struct 和 `acc::Value` 语义不变。嵌套的 derive struct 对任意 `P` 都实现 trait，因此父文档的 profile 会递归作用于嵌套文档。每个 profile 生成自己的 schema；自描述批通过 schema 头区分 profile，out-of-band 调用方通过命名方法或 `encode_typed_bytes_as` / `decode_typed_bytes_as` 显式选择 profile。刻意不使用字段级编码属性。v9 的声明层 `AccWire` 布局不是 `AccTyped` 的兼容目标；它只为 fluxen 等既有声明层消费方保留。目前支持非泛型的命名 struct；暂不支持 unnamed struct 和泛型类型。编码直接读 Rust 字段，不构造 `serde_json::Value` 或 `acc::Value` 树；定宽 cell 直接写原始字节，变长 cell 自定界，list/map/struct cell 使用上面的乐观回填。
4. **schema/native 与 JSON 边界路径继续用 sizing pass。** `encode_cell` / `encode_document` 与 variant 编码器仍在写之前算长度，因为它们处理的是 `acc::Value` 或 `serde_json::Value` 树，树节点上没有编码尺寸缓存。对这些路径，单遍缓存长度的计划是合适的后续优化；当前实现可能在各级父节点重复计算子节点长度。
5. **JSON 文本是一等的跨语言边界，variant 层有直转路径。** 嵌入运行时（steel、lua 以及其他没有 acc SDK 的语言）保持 JSON 形状的值模型；要求每种嵌入语言都有 acc SDK 会违背“让嵌入语言保持简单”的初衷。因此 JSON 文本是真实边界、不只是降级回落：variant 层用 `encode_value_json` / `decode_value_json`（以及 `_with_vocab`）在 JSON 文本与 acc variant 字节之间直转，跳过 `serde_json::Value` 树和 `acc::Value` 树，每个容器闭合时计算自己的头长度（[ADR-0017](0017-direct-json-text.zh-CN.md)）。schema 感知/typed 的 JSON 边界（`encode_with_spec` / `decode_with_spec`、`TypedRecords`）仍通过 `serde_json::Value` 树转换；schema 感知的 JSON 文本解析器不在格式设计中。序列化性能工作仍放在 Rust typed 路径和 value 树尺寸计划上。

## 考虑过的替代方案

- **只存 count（v9）。** 每容器一个 vint，写时单遍；解码可按 count 预分配。但失去变长元素的 O(1) 跳过/随机访问，因为到容器末尾必须解码或跳过每个元素。v10 需要存储/访问能力，故否决；定宽元素的 count 本来也可从 `payload_len` 反推。
- **同时存 `payload_len` 和 `count`。** 写之前仍然必须知道长度，所以第二个字段并不能消除 sizing 或回填；每个 list/map/array 至少多一字节，而且两个值可能不一致，需要交叉校验规则和额外畸形输入类。唯一收益是解码时精确 `Vec::with_capacity` 提示，不值得在 wire 里放冗余字段。否决。
- **逐容器临时缓冲再拼接。** 正确且简单，但每个容器（第一版 v10 甚至每个标量）都分配并拷贝一次，嵌套容器每层都需要缓冲。只有看不到整棵树的流式写者，或错误时必须不污染输出（原子性）才值得。否决作为常规编码路径。
- **整条消息先写临时缓冲再复制一次。** 省掉逐容器分配，但容器内嵌长度仍需在缓冲里通过 sizing 或回填解决；只是额外多一次分配和一次整消息拷贝，对嵌套长度问题没有帮助。只适合输出端不是可回溯 `Vec` 或错误路径不能触碰输出的场景。否决作为通用策略。
- **所有地方都用 sizing pass。** 不移动载荷，字节只写一遍；大字符串/bytes 的长度计算是 O(1)，适合大载荷。代价是值树的第二遍遍历，而且没有缓存长度计划时会按层重复计算子长度。保留给 value 树/JSON 编码器；不作为 Rust 直接编码器默认，因为小行和小容器会多一次可避免的遍历。
- **schema 感知的 JSON 文本解析器，在解析时记录尺寸。** 它跳过 `serde_json::Value`，在解析这一趟自底向上算长度。直文本契约按 schema 走，覆盖每一种 `Spec` 形状——静态与 optional 字段、variant 字段、根 variant 以及 open struct 文档（[ADR-0017](0017-direct-json-text.zh-CN.md)）；schema-less 的 variant 层只是 `Spec::Variant` 这个子集。typed 树转换是 schema 引导拼写的参照，不是把 schema 形状排除出直文本契约的理由。
- **字段级编码属性。** 逐字段 `#[acc(...)]` 切换（例如把单个整数标成 `Vint`）会把布局决定散落到每个字段声明上，生成的文档难读。profile 把开关放在文档级，嵌套类型天然保持一致，每个选定 profile 仍然只产生一份明确 schema。目前否决。
- **Rust 对象先转 `acc::Value` / `serde_json::Value`，再复用现有 schema 编码器。** 这多出中间树和 sizing pass（本工作之前测过 native/typed 单行有额外开销）；derive 直接写同样的 wire 字节，不需要中间分配。否决作为 typed 序列化路径。

## 后果

- wire 兼容：`AccTyped` 编码与针对生成 schema 的 `encode_with_spec` 逐字节一致（测试覆盖固定字段、可选固定/变长字段、嵌套 struct、list、map，以及超过 127 字节、触发扩宽移位的载荷）。同一批字节上 `decode_typed_bytes` 与 `decode_with_spec` 结果一致。
- `AccWire` 声明层不受影响，继续使用基于 count 的声明布局；它没有 `payload_len` 成本，保持 v9 的性能。`AccTyped` 是 Rust 类型可选的 v10 typed 布局。
- 回填代价：小载荷只覆盖单字节占位，不拷贝；大于等于 128 字节的载荷会原地移动一次该容器的载荷；多层嵌套且每层前缀都扩宽时，内层字节可能每层祖先都移动一次。若某类负载被巨大的嵌套容器主导，下一步可对这些形状退回单遍缓存长度计划；逐容器临时缓冲仍不作为通用路径。
- 解码性能：变长容器没有精确元素个数，`Vec`/`BTreeMap` 只能按 payload 长度启发式或动态扩容；换取有界 sub-reader 和 O(1) 跳过。常数量级的取舍，不是算法复杂度变化。
- Open typed 文档：`#[acc(open)]` 把 schema 标为 open（`Spec::Struct { open: true }`），derive 生成 `TypedOpenDocument`；Rust 形状是 `(T, Value)`（extras 是 variant map，`Null` 也表示无），该元组实现 `TypedDocument` / `TypedCell`；空 map/`Null` 不写 root variant segment，也不堆分配。closed struct 仍是 `T` 并拒绝未知字段；open/closed 位是 schema 状态，从不按值推断。完全动态的数据用 `Spec::Variant` / `acc::Value`。
- API 限制：`AccTyped` 只支持命名 struct，暂不支持泛型；`Option<T>` 表示字段可选而非独立 cell 类型；map key 目前是内联字符串（直接 typed 路径暂无 vocabulary scope）；`Dyn` 除 `acc::Value` 外尚未映射。默认 profile 是 `compact`；内置 profile 是固定预设（`fixed`、`compact`），目前唯一开关是无符号整数编码，`compact` 下 `u8` 和有符号整数仍保持定宽。`TypedDocumentFor<P>` / `TypedCellFor<P>` 公开，手写实现可复用相同的回填辅助函数；便捷 profile 方法生成在各个 derive 类型上。
