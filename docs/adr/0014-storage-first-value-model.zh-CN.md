# 0014 — 存储优先的值模型：okm 的值层移入 acc

> **语言：** [English](0014-storage-first-value-model.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——已在 `crates/acc/src` 落地为 wire `VERSION` 10：schema kind 0..25、struct 文档区域、带头长度可跳过的 variant 头字节、逐条目 map 键（按调用方词表只读解析）、类型化 collection（`TypedRecords` 是 array 情形）以及 v10 包装类型；测试在 `crates/acc/tests/`（`wire_v10.rs` 锁定规范字节）。字节层面的规范参考：[docs/internals/wire-format.zh-CN.md](../internals/wire-format.zh-CN.md)。术语：`varint` → **`vint`**；自描述值类型 `dynamic` → **`variant`**；`dynamic` 只保留形容词义（"此处没有静态 schema"）。okm 的文档/ADR 搬运（§5）和下游切换仍在 PLAN Phase 11 跟踪。

## 背景与归属

acc 是 okm 的值格式。okm 只管键、组织（slot/面/词典/索引 reduce 路径）、查询与算法；**值这一侧从 okm 移出，归 acc**：值类型、schema、包装、variant、词表、文档/集合布局及其编解码。okm-value 的值词汇（`Variant`、`Dict`、包装、动态段编解码）以及 okm 关于编码的文档/ADR 都移到 acc；okm 只是值字节的消费者，只保留与键空间耦合的部分。

现在的 acc 是按序列化优先长出来的（通用值逐格带 tag；schema 格是不透明的 `Spec::Bytes`、由 okm 侧编解码解释；schema 词汇很窄）。存储需要直接使用 okm 的值词汇：定宽字段在 schema 偏移上零拷贝、可选字段不靠哨兵、声明与开放字段在同一串字节里、按 schema 偏移与长度跳过做随机访问、小行紧凑。序列化与通用值只是同一套类型上的表面，不是布局的主导。

## 决策

### 0. 术语

| 术语 | 含义 |
|---|---|
| `vint` | 无符号前缀单调变长整数（原 `varint`，ADR-0011）。改名避免与 `variant` 混淆。 |
| `variant` | 自描述、无 schema 的值层（原 `Dynamic`/通用值）：类型 tag + 载荷，无需 schema 即可读。与 Parquet/Snowflake 的 VARIANT 同名。 |
| `struct` | schema 驱动的记录/文档（命名字段、可选位图、下面的区域）。dynamic 位置给了 schema 就是 struct。 |
| `dynamic` | 只作形容词："此处没有静态 schema"；无 schema 时编码成 `variant`，给了 schema 时编码成 `struct`/类型化 `collection`。不是类型 kind，不是 tag。 |
| `collection` | 带 schema 的同质容器：schema（或 schema 词表引用）+ 容器 kind（`array`/`map`）+ 数据区。自描述里唯一允许嵌入 schema 的地方。 |

### 1. 类型：okm 的词汇作为 acc 的 schema kind

定宽 kind（宽度是 schema 常量；格是原始字节，无 tag、无长度）：

| kind | 宽度 | 线上 |
|---|---|---|
| `bool` | 1 | 0/1 |
| `u8` `u16` `u32` `u64` | 1 / 2 / 4 / 8 | 无符号大端 |
| `i8` `i16` `i32` `i64` | 1 / 2 / 4 / 8 | 二补码大端 |
| `f32` `f64` | 4 / 8 | IEEE 754 大端 |
| `fixed_bytes(N)` | N | N 个原始字节 |
| `uuid4` `uuid7` | 16 | 16 个原始字节（在定长字节之上的语义 kind） |
| `vocab<W>`（W ∈ 1,2,4,8,16） | W | 无符号 BE id，指向该字段由调用方拥有的数据词表 |
| `quant<P>` | 8 | 定点 i64（值 × 10^P） |
| `offset(base)` | 4 | 距 schema 固定基址的 u32 位移（逻辑 i64） |
| `null` | 0 | 不存字节 |

变长 kind：

| kind | 说明 |
|---|---|
| `str` | UTF-8，长度定界 |
| `bytes` | 原始字节，长度定界 |
| `vint<u16\|u32\|u64>` | 无符号前缀单调变长整数；保序；自定界 |
| `list<T>` | 同质类型化列表（okm 的 `Vector<T>` 就是这个 kind；定宽元素打包，无逐元素帧） |
| `map<V>` | 字符串语义的键，逐条目键形态（§3）；不是列表约定 |
| `struct { fields }` | 命名字段、可选位图、递归文档布局（§2） |
| `variant` | 自描述值：可作字段、list/map 元素，或根级开放半 |

对 okm 值模型的覆盖：`Variant` 的 `U8` `U16` `U32` `U64` `I64` `F64` `Str` `Bytes` `Bool` `Null` `Array` `Map` 对应定宽整数 kind、`f64`、`str`、`bytes`、`bool`、`null`、`list<variant>`、`map<variant>`（schema 已知时用类型化 `list<T>`/`map<V>`）；包装类型落成 `vocab<W>`、`vint<W>`、`quant<P>`、`offset(base)`、`uuid4`/`uuid7`、`fixed_bytes(N)`，`Vector<T>` 变成 `list<T>`。纯消费方包装（`Secret`、`Ref`/`Refs` 的键嵌入）仍留在消费方语义里，不成为 acc 的 kind。排序变换（`Reverse<T>`、键前缀的符号翻转）属于键层：留在 okm 的键编码里，不进 acc 的值 schema（acc 的值不按字节序比较）。

**有符号数、ZigZag、vint。** vint 是无符号变长编码（前缀单调：字节序=数值序），所以有符号值必须经一次有符号→无符号映射才能走 vint。三种映射各有取舍：**ZigZag**（`i -> (i << 1) ^ (i >> 63)`）让正负小绝对值都只占一字节、无分支，但破坏数值序——适合 `variant` 值（不是键材料），不适合有序字节；**符号翻转**（`i -> (i as uN) ^ sign_bit`）保序，但每个负数都落到范围顶端，-1 变成九字节 vint——有顺序没紧凑；**定宽二补码**则是有序 schema 字段本来就有的形态，宽度就是符号，不需要映射。决策：定宽有符号 schema 字段是二补码大端、不用 ZigZag（顺序来自宽度，键上的顺序变换由调用方键层做）；省空间的无符号字段用 `vint<uT>`；已知窗口内的有符号值用 `offset(base)` 或定宽；没有有符号 vint 字段类型。`variant` 层整数用 **vint**：无符号直接编，有符号 ZigZag 后走 vint——ZigZag 唯一保留之处，已确认（variant 值不是键材料）。

所有定宽数一律大端（okm 的线上）；acc 旧的 f64 小端消失。

### 2. 一份文档布局，区域都在同一个值里

struct 根的文档（一个存储行，或嵌套 struct）是一串按固定顺序排列的区域——没有第二个 slot 或段，不存偏移，也没有尾部目录：

```text
[定宽区]        必填定宽字段，声明序，原始字节
[flags 字节]    schema 是"灵活"的（有可选字段、变长字段，或开放根 variant 半）时才出现：
                  bit 0  有可选字段在场 -> 后跟存在位图
                  bit 1  变长区非空
                  bit 2  根 variant 段在场
                  bits 3..7 保留（必须为 0）
[存在位图]      ceil(可选字段数 / 8) 字节，LSB 在前；仅当 bit 0 置位（否则所有可选字段都缺席）
[可选定宽]      存在着的可选定宽字段，声明序，原始字节
[根 variant 段] 仅当 bit 2 置位时有一个 variant 值（头字节带载荷长度）；okm 行的开放半
[变长格]        存在着的变长字段，声明序；各自按 schema kind 自定界
```

- 定宽字段从字节 0 开始；每个偏移是 schema 常量。可选定宽字段按存在者声明序排列；偏移由位图加 schema 宽度算出（每 struct 至多 64 个可选字段，算术有界）。缺席可选字段零字节。schema 没有可选、变长、开放根字段时，没有 flags 字节也没有位图。
- **每个区域都可省略，布局随 schema 退化。** 只有定宽字段的 struct 就是定宽区本身（无 flags 字节）。只有根开放半、没有声明字段的 struct 根本不套 flags/区域——归一化为根 `variant` schema，文档就是一个 `variant` 值，形如 JSON。flags 字节只在 schema 有声明字段且灵活时存在；存在时 bit 0 控制位图是否出现，bit 1–2 说明后面的区是否存在。定宽区为空时下一个区就从字节 0 开始。
- **框法判别是 schema，不是头字节。** 调用方永远知道手里是哪一种：没有 schema 时字节就是 `variant`，以 variant 头字节开头；有 schema（带外或 collection 头）时按该 schema 的区域布局走，flags 字节只细化这份文档实际带了哪些 schema 允许的区域。没有哪个线上字节用来判"定宽 / flags / variant"；文档不会被误读成 variant，因为 variant 是在无 schema 下读的，而带内 schema 只以 collection 头 / schema 值的形式出现。
- **可选半内部的顺序。** 可选定宽字段在自己的区里，位于根 variant 和变长格之前；可选变长字段与 `variant` 类型字段是后面区域里按位图控制的存在帧，按声明序排列。也就是说可选半同样是定宽在前、变长在后，和必填字段一致。
- 复合类型（`list`、`map`、嵌套 `struct`）即使叶子全定宽也放在变长格；嵌套 struct 在自己的帧里编码一份自己的文档布局。（将来实测需要时可把静态尺寸的复合提升进定宽区。）
- 变长格无 tag 且自定界：`str` = `[len vint][UTF-8]`；`bytes` = `[len vint][原始字节]`；`vint<T>` = vint 字节本身；`list<T>` = `[payload_len vint][元素格...]`（定宽元素打包，变长元素按格规则自定界，元素个数由载荷推出）；`map<V>` = `[payload_len vint][键 值格...]`（无 count）；嵌套 `struct` = `[payload_len vint][嵌套文档]`；`variant` 类型字段 = 一个 variant 值，头字节带长度（不再套帧）。
- **字段与根开放半。** 字段可以声明为 `variant`，就是普通的自定界变长格（可多个）。另外 struct schema 可以声明一个开放根半（okm 的动态段）：它就是上面的根级 `variant` 段，在变长格之前、最后的一个区域，存在性在 flags bit 2。根为 `variant` 的 schema（没有声明字段的表）只编码那个 variant，没有区域、flags、位图。
- **每个区域的长度？全不要。** 存在性来自 flags 字节；范围来自：schema 常量+位图（可选定宽）、variant 头长度（根 variant）、文档/帧结尾加每格自定界（变长区）。把根 variant 段放在变长格之前，它就成了 schema+位图算出的偏移（到达开放半不用读任何头，跳过靠它的头长度）；变长格在最后，由文档/帧尾定界。把根 variant 放最后同样不需要区长度——变长格自定界，读者走一遍它们的帧头就能到 variant——但每次打开开放半都要为每个在场的变长字段多读一次帧头；前面这种放法是默认（上面四个带 bit 的区域），最后放法是冷字段访问占主导时的备选。
- `variant` 层保留 ADR-0013 的头字节 `[len:4][type:4]`：类型半字节 = okm 的动态词汇（0 留给 schema，其余空位留给以后），载荷长度 0..14 字节内联或 `15` + 转义 vint；载荷受限且必须正好读完；容器（`array`、`map`）是元素/条目的长度定界载荷、无 count；map 条目用 §3 的键语法；每个 variant 值都能从头字节直接跳过。`MAX_DEPTH = 64` 写读两侧同时生效。
- 写者：帧需要的长度由对内存里的值做尺寸预扫描算出，写出遍历直接写借用的切片；不逐容器开临时缓冲。解码单遍前向；随机访问靠 schema 算术加每格自身长度。

**布局为什么是这样。** 对照过的替代方案：

- **可选字段：存在位图 vs 逐字段 tag vs 保留槽位。** 位图是 `ceil(可选字段数 / 8)` 字节——可选字段不超过 8 个时 1 B，schema 上限 64 个时 8 B——且只在 flags bit 0 表明有可选字段在场时写，全缺席的行只付 1 字节。逐字段 tag（protobuf 式）每个在场字段约付 1 字节字段号（类型已由 schema 给出，不进 tag），只在在场数低于 `ceil(N/8)` 时才比位图省（N = 64 时 8 个在场字段打平，省下的每行也就几个字节）。结构上的损失更重：tag 布局让定宽字段的偏移从 schema 常量变成顺序走出来的结果，零拷贝、`field_span` / `decode_field` / 原地写依赖的偏移算术、有界跳过全丢；tag 顺带买到的未知字段跳过在这里也没用，acc 的 struct 是 schema 严格的（未知字段是错误，没有要跳的东西）。保留槽位（每个可选字段占满宽度、用哨兵表示缺席）保住常量偏移，任一固定字段都能原地改写，但每行按 schema 全宽付：60 个可选 `u64` 列只在场 1 个就是 480 B，位图布局是 1 + 8 位图 + 8 值；而且没有通用哨兵——`u8` / `u64` 占满值域，缺席要么侵蚀值域（NaN-boxing 式），要么又得带存在性表；稀疏行还会被拉散到多个 cache line，为省一次位测和一次有界（≤64）的宽度累加赔上扫描带宽。原地改写是保留槽位唯一划算的场景，抵不过稀疏时的空间损失。
- **位图大小是算出来的，不存。** 可选字段数是 schema 常量，`ceil(N/8)` 也是；把大小写进 flags 等于存一个必须和 schema 一致的派生值（多一条一致性拒收），破坏「不存大小」。真正需要的按需适配已经由 flags bit 0 承担：没有在场可选字段就一个位图字节都不写。截掉位图尾部的零字节考虑过并放弃：那需要长度字段，最稀疏的行也只省 7 字节。
- **存在位只覆盖可选字段。** 必填变长格每份文档都有，不带位；可选变长格上的位不能省，因为缺席与在场空值不同（`str` 的 `""`、空 `list` / `map`、在场的 `variant` `Null` 都是值；缺席是键缺席，ADR-0002），长度为 0 分不出这两者。
- **flags 字节紧跟在定宽区之后。** 定宽区宽度是 schema 常量，所以 flags、随后的位图（同样是 schema 常量）和可选定宽格都从算出的偏移开始；变长格自定界、排在最后、由文档/帧尾定界，「先合变长长度才能找到 flags」的问题不存在。每区存偏移也考虑过并否决：每个区的起点本来就能算（常量 + 位图、variant 头长度），存偏移每行每区多一个 varint，写者必须回填，任何改长度的编辑都会让后面的偏移失效（原地写和 `replace_field` 跟着破），解码还多一层一致性校验；而且到某个具体变长格仍要逐帧走过前面的长度头，存偏移省不掉这一步。

### 3. map 是自己的类型，不是 nTLV 数组

`map<V>` 是区别于 `list<T>` 的独立类型；键语义上是字符串（保持插入序、按内容判等）；从不编码成带名字 tag 的帧数组。条目组成的长度定界载荷；每个条目的键是自带形态的 vint（ADR-0012）：`0` → 内联字符串（`[len vint][UTF-8]`），`n ≥ 1` → 当前作用域的词表 id（id 从 1 起，调用方拥有，带外，永不重排）。热键一个 id 字节；冷键与溢出键保持内联；同一个 map 混用。schema 驱动的 `map<V>` 格与 variant `Map` 值用同一套键语法。无作用域解码接受全内联 map、拒收 id 键；重复键按解析后的名字跨形态查；没有 `id = 0` 数组约定，也没有 `(id, type, len, value)` 帧列表。

### 4. schema 是 acc 的值；嵌入在集合粒度

schema 仍是一等 acc 值（`TAG_SCHEMA = 0` 加紧凑 kind 语法），扩展到 §1 的 kind：kind 字节空间 0..127（bit 7 仍是 struct 字段的可选标志），包装 kind 带参数（`fixed_bytes(N)`、`vocab<W>`、`quant<P>`、`offset(base)`、`vint<W>`），复合 kind 带嵌套 schema，struct 带字段数与名字。限制：深度 64、同 struct 内重复字段名拒收、每 struct 至多 64 个可选字段、不可递归（schema 是有限树；schema 词表引用展开后也是有限树；schema 词表引用保留（ADR-0007），本编号里是 kind 25）。

单个值在自身内部带描述它的 schema 没有意义——直接用 `variant` 更省——所以 schema 只在**集合**粒度嵌入：

1. **类型化 collection**（自描述、带 schema）：头 = `[schema 值 | schema 词表引用]`，然后容器 kind（`array` 或 `map`），然后数据区——元素（array）或带键条目（map）按 schema 的格规则编码。一个 schema 管所有元素；`TypedRecords` 批就是 `array` 这一情形（schema + 行）；`map` 情形在一个 schema 下承载带键的值。
2. **带外**（存储默认）：表元数据（okm 元数据面 / 声明）持有 schema；行字节是 struct，不带任何 schema 字节。

没有 `schema` 字段 kind；schema 不能藏在 `variant` 里（variant 层拒收 type 0），不能包含自身，schema 词表引用需要已声明的作用域。

### 5. acc 保留什么，okm 留什么

acc 拥有并保留：schema 作为值及其 JSON 描述符/JSON Schema 交换；schema 词表引用；调用方词表（作用域、静态/只追加、逐条目键形态）；tag-free 的 schema 驱动格与存在位图；类型化 collection/批与 `Records`；头长度可跳过的 variant 层；带外 schema 编解码与原生值树（JSON/base64 只在边界）；保序 map、透明 bytes；前缀单调 vint；核心里的随机字段访问；严格校验；fluxen 用的声明值层（`AccWire` derive、`Fields`/`Schema`/`vocab_json`）；wasm 解码器与 PyO3 绑定；版本字节与发布纪律。

okm 保留：键与键布局（段/面/slot）、ns 与字段名词典及其存储面、声明/计划机制、索引/reduce/路径索引、查询与算法。对值字节 okm 只是消费者；okm-value 的类型换成 acc 类型。

**落地时从 okm 移到 acc 的文档与 ADR**（连同 `.zh-CN.md` 孪生）：okm ADR-0004（值侧与包装）、ADR-0012（对象模型/动态段——字段名词汇表面留在 okm，拆分或搬走并留 okm 指针）、ADR-0018（存储值即原生值）、ADR-0032（Vocab<N> 分类值——值编码部分）、ADR-0057（动态段块表）、ADR-0060（条目头字节与 codec crate）、ADR-0092（声明载荷是类型化列）、ADR-0093（值编码 v2 合并 acc 文档）；`docs/internals/dynamic-segment.md`（退役存根）、`MODELING.md` 的值编码小节、`okm-value` 的模块文档（`value.rs`、`segment.rs`、`varint.rs`、包装）。键/面/查询类 ADR 留在 okm。okm-value 的值词汇变成 acc 代码（okm-value 重导出 acc 或溶解进 okm 的消费层）——记在本 ADR 名下。

### 6. 迁移与确认点

一次破坏性落地，`VERSION` 9 → 10：吸收 PLAN Phase 9/10（ADR-0012/0013 保留的规则已含在上面）；术语变化（`varint` → `vint`、`Dynamic` → `variant`、`collection`）在同一批提交里落到代码与文档。schema 字节变（新 kind/参数，okm 类型变成类型化 kind 而不是 `Bytes`），文档布局变（上面的区域），variant 值变（头字节、vint 整数、逐条目 map 键）。acc crate 的实现已带测试落地（`crates/acc/tests/wire_v10.rs`）；下游重生成 golden（okm v2、fluxen/reflux、acc-wasm + Node golden、`bindings/acc-py`）仍在 PLAN Phase 11 跟踪。`AccWire` 声明层不动。

已落地的决定：

1. 术语：`vint`、`variant`、`struct`、`collection`；`dynamic` 只作形容词。
2. §1 的类型/包装，全部大端；`variant` 整数 = vint，有符号 variant = ZigZag 压 vint（定宽有符号字段仍是二补码大端、不用 ZigZag）。
3. 文档布局：`定宽 | flags 字节 | 位图? | 可选定宽 | 根 variant 段 | 变长格`；无逐区长度、无 `var_len`、无尾目录；根 variant 默认在变长格之前（放最后是备选）；flags 位是 optional/variable/variant-present，只有"有声明字段且灵活"的 schema 才有 flags 字节；框法由"有没有 schema"决定，不由头字节判别。
4. 字段级 `variant` 字段是普通自定界变长格；开放半另有一个根级 variant 段；每 struct 一个开放半。
5. schema 只在类型化 collection（`[schema|ref][array|map][数据区]`）和带外嵌入；没有 `schema` 字段 kind。
6. 单一 `VERSION` 10 已在 acc 落地；§5 的 okm 搬运清单与下游切换仍在 PLAN Phase 11 跟踪。
