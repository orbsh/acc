# 0014 — 存储优先的值模型：okm 的类型，一份文档布局

> **语言：** [English](0014-storage-first-value-model.md)（主版本） · 中文

**状态：** Proposed（2026-12-21）——价值主张级重构方案，待确认；作为下一个线上版本（`VERSION` 10）的一次破坏性落地。吸收 ADR-0012（逐条目 map 键形态）与 ADR-0013（头字节携带长度、通用值可跳过）；保留下来的规则在下文重申，其余线上布局整体替换。

## 背景

acc 是 okm 的负载与存储格式。它现在的形态是按"序列化优先"长出来的：通用值层里每个值都带类型 tag；schema 驱动的格是不透明的 `Spec::Bytes` 格、由 okm 侧编解码器（`okm-core/src/v2/types.rs`）解释；schema 自己的类型词汇比 okm 的值模型（`okm-value/src/value.rs` 的 `Variant` 加 okm 的字段包装类型）窄得多。对于一个主要职责是存储的格式，这是错误的优先级：

- okm 每个主键存一份文档、整片读值；存储需要：定宽字段在 schema 算出的偏移上零拷贝、可选字段不靠哨兵技巧、声明字段与开放字段在同一串字节里、按 schema 偏移和按长度跳过做到随机访问、小行紧凑。
- 处理/序列化（类型化批、帧）和通用/动态值（开放字段、JSON/wasm 交换）是同一套类型上的第二、第三个表面——必须服务它们，但不能让它们决定布局。
- okm 的类型模型已经有存储需要的形状：静态宽度整数、浮点、定长字节数组、uuid、词表 id、定点与偏移算术、varint、类型化向量、字符串/bytes，再加无宽度的动态 `Variant`（无符号/有符号最小大端、str、bytes、bool、null、array、map）。acc 应采用这套词汇，而不是逼 okm 把一切包进 `Bytes`。

## 决策

### 1. 类型：okm 的词汇作为 acc 的 schema kind

定宽 kind（字节宽度是 schema 常量；格是原始字节，无 tag、无长度）：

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
| `reverse<T>` | T 的宽度 | 位翻转的定宽标量（有序字节里降序） |
| `null` | 0 | 不存字节 |

变长 kind（格规则见 §2）：

| kind | 说明 |
|---|---|
| `str` | UTF-8，长度定界 |
| `bytes` | 原始字节，长度定界 |
| `varint<u16\|u32\|u64>` | 无符号前缀单调 varint（ADR-0011）；保序；自定界 |
| `list<T>` | 同质类型化列表（okm 的 `Vector<T>` 就是这个 kind；定宽元素打包，无逐元素帧） |
| `map<V>` | 字符串语义的键，逐条目键形态（§3）；不是列表约定 |
| `struct { fields }` | 命名字段、可选位图、递归文档布局（§2） |
| `dynamic` | 自描述的通用值（§2） |

对 okm 值模型的覆盖：`Variant` 的 `U8` `U16` `U32` `U64` `I64` `F64` `Str` `Bytes` `Bool` `Null` `Array` `Map` 对应定宽整数 kind、`f64`、`str`、`bytes`、`bool`、`null`、`list<dynamic>`、`map<dynamic>`；okm 的包装类型落成 `vocab<W>`、`varint<W>`、`quant<P>`、`offset(base)`、`reverse<T>`、`uuid4`/`uuid7`、`fixed_bytes(N)`，`Vector<T>` 变成 `list<T>`。纯消费方包装（`Secret`、`Ref`/`Refs` 的键嵌入）仍留在消费方语义里，不成为 acc 的 kind。

**动态值是无宽度的；固定宽度活在 schema 格里。** 通用值层的类型集合是 okm 的动态词汇（UInt、Int、F64、Str、Bytes、Bool、Null、Array、Map）：那里的整数是极简大端——无符号删掉前导零字节（永不为空），有符号是最短的符号扩展二补码——由头字节的长度定界；它们是变宽的大端，不是前缀 varint。类型化的 `u32` 字段在定宽区就是它的固定 4 字节；从 `u32` 写进去的动态值读回成 UInt（okm 的展宽规则，ADR-0010）。

**有符号数：不要 ZigZag。** varint 是一种无符号变长编码（这里前缀单调，字节序等于数值序）。ZigZag 不是 varint；它是压在有符号到无符号 varint 前面的双射，让小绝对值保持短，同时破坏数值顺序（不能进有序键）。本模型不含 ZigZag：定宽有符号字段是二补码大端定宽；动态有符号值是符号扩展的极简大端、由头长度定界；省空间的带符号字段类型是 `varint<uT>`；落在已知窗口里的有符号值用 `offset(base)` 或定宽。带符号的紧凑保序编码要来也是将来的显式包装决策，不是默认。

所有定宽数与浮点一律大端（okm 的线上）；acc 旧的 f64 小端以及 okm 与 acc 的字节序不一致随之消失。

### 2. 一份文档布局，区域都在同一个值里

struct 根的文档（一个存储行，或嵌套 struct）是一串按固定顺序排列的区域——没有第二个 slot 或段，也不存偏移：

```text
[定宽区]       必填定宽字段，声明序，原始字节
[存在位图]     ceil(可选字段数 / 8) 字节，LSB 在前；schema 没有可选字段时省略
[可选定宽]     存在着的可选定宽字段，声明序，原始字节
[var_len]      仅当 schema 有变长字段 且 有在场的 dynamic 字段时出现（一个 varint）
[变长格]       存在着的变长字段，声明序，各自定界
[dynamic 值]   唯一的 dynamic 字段（若在场），最后：一个通用值
```

- 定宽字段从文档字节 0 开始；每个字段的偏移是 schema 常量（必填定宽字段宽度的仿射和）。可选定宽字段按存在者声明序排列；偏移由位图加 schema 宽度算出（每 struct 至多 64 个可选字段，位图算术有界），缺席的可选字段零字节。不存可选区的长度。
- 复合类型（`list`、`map`、嵌套 `struct`）即使叶子全定宽也放在变长格；嵌套 struct 在自己的帧内编码一份自己的文档布局。（将来实测需要时可把静态尺寸的复合提升进定宽区。）
- 变长格无 tag（schema 知道类型）且自定界：
  - `str` = `[len varint][UTF-8]`；`bytes` = `[len varint][原始字节]`（长度就是它的帧）；
  - `varint<T>` = 前缀单调 varint 字节本身（靠前缀自定界，无额外帧）；
  - `list<T>` = `[payload_len varint][元素格...]`：定宽元素打包，变长元素按自己的格规则自定界；元素个数由载荷推出，不存；
  - `map<V>` = `[payload_len varint][键 值格...]`，条目走到载荷耗尽为止；不存 count；
  - 嵌套 `struct` = `[payload_len varint][嵌套文档]`；
  - `dynamic` = 一个通用值（头字节已经带长度，不再套帧）。
- 通用值层（动态格、`Records`、JSON/wasm 交换）保留 ADR-0013 的头字节 `[len:4][type:4]`：类型半字节 = okm 的动态词汇（0 留给 schema 值，其余空位留给以后），载荷长度 0..14 字节内联或 `15` + 转义 varint；载荷受限且必须正好读完；容器（`Array`、`Map`）是元素/条目的长度定界载荷，不带 count；map 条目用 §3 的键语法；每个通用值都能从自己的头直接跳过。`MAX_DEPTH = 64` 写读两侧同时生效。
- 每个 `struct` schema 至多一个 `dynamic` 字段；它永远在最后，并走存在位图。根为 `dynamic` 的 schema（没有声明字段的表）直接编码那个通用值，没有区域和位图。

**可选、变长、动态每个区域都需要各自的长度吗？** 除了做跳转需要的场合，任何区域都不带长度：

- 可选定宽区：不要长度——位图加 schema 宽度就给出它的范围和每个偏移。
- 变长区：默认不要区长度——schema 加位图说明哪些格在场，每个格自定界，所以前向解析和逐字段跳过都是每格 O(1)。唯一的 `var_len` varint 只在变长字段后面还有 dynamic 区时出现，让读者跳过全部变长格直接到动态值。
- 动态区：不要长度——通用值的头字节带载荷长度，而且它在最后（文档结尾也是它的界）。

**大区定位可以放尾部吗？** 定宽的尾部目录（例如 u32 `var_len`，或逐字段偏移）是可能的，但默认否决：变长区起点已经是 schema+位图算术；前缀 `var_len` 只在同时有变长半和动态半的文档上花 1–3 字节，而尾部目录让每份文档付固定字节；流式行（`TypedRecords`）没有整行总长，尾目录会破坏前向解析；存储本来就把整片值交给读者，尾向优先至多少一次读。如果将来实测大文档确实需要逐变长字段的偏移，尾部目录作为已记录选项保留。

写者形态：帧需要的长度（`str`/`bytes`/容器/嵌套 struct/`var_len`）由对内存里的值做尺寸预扫描算出（或直接取值的切片长度），然后写出遍历直接写借用的切片；不逐容器开临时缓冲。解码是单遍前向；随机访问靠 schema 算术加每格帧长度。

### 3. map 是自己的类型，不是 nTLV 数组

`map<V>` 是区别于 `list<T>` 的独立类型；map 语义上键是字符串（保持插入序、按内容判等），从不编码成一条带名字 tag 的帧数组。线上是条目组成的长度定界载荷，每个条目的键用 varint 自带形态（ADR-0012）：`0` → 内联字符串（`[len varint][UTF-8]`），`n ≥ 1` → 当前作用域的词表 id。热键花一个 id 字节；冷键与溢出键保持内联字符串；同一个 map 可以混用。schema 驱动的 `map<V>` 格与通用 `Map` 值用同一套键语法。无作用域解码接受全部内联键的 map、拒收 id 键；重复键按解析后的名字跨两种形态检查；词表由调用方拥有、带外、id 从 1 起、永不重排。没有 `id = 0` 的数组约定，也没有 `(id, type, len, value)` 帧列表。

### 4. schema 是 acc 的值；嵌入点是明确的

schema 仍是一等 acc 值（`TAG_SCHEMA = 0` 加紧凑 kind 语法），扩展到 §1 的 kind：kind 字节空间为 0..127（bit 7 仍是 struct 字段的可选标志），包装 kind 带自己的参数（`fixed_bytes(N)`、`vocab<W>`、`quant<P>`、`offset(base)`、`reverse<inner>`、`varint<W>`），复合 kind 带嵌套 schema，struct 带字段数与名字。限制：深度 64、同 struct 内重复字段名拒收、每 struct 至多 64 个可选字段、不可递归（schema 是有限树；schema 词表引用展开后也是有限树；ADR-0007 的 kind 10 保留）。

允许的嵌入点——只有这三处：

1. **批/文档头。** 自描述批或独立文档是 `[schema 值][行或值字节]`（`TypedRecords`，以及单文档包装）；schema 词表引用可压缩重复的复合 schema，根保持内联，一批一个 schema。
2. **声明的 `schema` 字段 kind。** 文档字段可以声明为 `schema` kind，承载作为数据的 schema 值（元数据行、子 schema 注册表）；外层 schema 显式地给这个位置定型。
3. **带外（存储默认）。** 表元数据（okm 元数据面 / 声明）持有 schema；行字节不带。

`dynamic` 通用值仍拒收 `TAG_SCHEMA = 0`（schema 不能藏在无类型值里）；schema 不能包含自身；schema 词表引用需要已声明的作用域。

### 5. acc 保留什么

重构替换值类型集合与文档布局；以下既有特性仍属于价值主张：schema 作为值及其 JSON 描述符转换与 JSON Schema 交换（ADR-0004、0006）；schema 词表引用（ADR-0007）；调用方拥有、带作用域、静态或只追加的词表（ADR-0003）并按逐条目扩展（ADR-0012）；tag-free 的 schema 驱动格与每 struct 的存在位图（ADR-0002）；带外 schema 编解码与原生值树、JSON/base64 只在边界（ADR-0008）；动态字段/两种根放置（ADR-0010）；保序 map 与透明 bytes；前缀单调 varint（ADR-0011）；核心里的随机字段访问（ADR-0009）如今由 schema 偏移与头长度支撑；类型化记录批与遗留的 `Records` 批；fluxen 使用的声明值层（`AccWire` derive、`Fields`/`Schema` 描述符、`vocab_json`）——本次重构不动它；通用 wasm 解码器与 PyO3 绑定；严格校验（深度、非最小 varint、重名/重键、载荷边界）；版本字节、发布纪律与双语 ADR 文档。

### 6. 迁移与待确认点

一次破坏性落地，`VERSION` 9 → 10：吸收 PLAN Phase 9/10（ADR-0012/0013 保留下来的规则已含在上面，其余布局被替换）。schema 字节变（新 kind 与参数，okm 类型变成类型化 kind 而不是 `Bytes` 格），每份文档布局变（上面的区域），每个通用值变（头字节），所有消费方重生成 golden：okm v2（文档编解码、类型映射、元数据 schema）、fluxen/reflux（目前在 v8——直接从 v8 跳到 v10）、acc-wasm 及 Node golden、`bindings/acc-py`。声明层 `AccWire` 不变。

开工前要确认的点：

1. 类型表与包装：§1 的 kind（含 `f32`、`uuid4`/`uuid7`、`vocab<W>`、`quant<P>`、`offset(base)`、`reverse<T>`、`varint<W>`、作为 okm `Vector<T>` 的 `list<T>`），以及去掉 ZigZag。
2. 所有定宽数与浮点用大端；动态整数用无宽度极简大端（okm 的动态线上）而不是前缀 varint。
3. 区域顺序 `定宽 | 位图 | 可选定宽 | var_len? | 变长格 | dynamic`；`var_len` 只在有在场的 dynamic 区之前出现；不要尾部目录。
4. 每 struct 一个 `dynamic` 字段，永远在最后；根 `dynamic` 没有区域。
5. schema 嵌入点严格按 §4 的三处（含 `schema` 字段 kind）。
6. 与 okm/fluxen/reflux/wasm/py 切换同批的单一 `VERSION` 10 落地。
