# acc 线上格式——权威参考

> **语言：** [English](wire-format.md)（主版本） · 中文

**状态：** 当前格式（`VERSION` 11：ADR-0019 增加闭集 `enum` kind 并重排变长 kind；其中 ADR-0014 存储优先值模型不变；已在 `crates/acc/src` 落地）的规范参考。本页是字节布局与编码规则的唯一出处；决策与理由在 [ADR-0014](../adr/0014-storage-first-value-model.zh-CN.md) 以及它吸收（0012、0013）和引用（0003、0006、0007、0008、0009、0011）的 ADR 里。

## 1. 词汇与分层

- **`vint`**——无符号前缀单调变长整数（§2）。
- **`variant`**——自描述值层：无需 schema 即可解码；以头字节开头，头里带类型与载荷长度。
- **`struct`**——schema 驱动的记录/文档：命名字段、可选位图、有序区域（§5）。
- **`variant` 字段**——声明为 `variant` kind 的 struct 字段；一个普通自定界变长格，承载一个 variant 值。
- **根 variant 段**——struct 文档的开放、无 schema 半（okm 的动态半）：作为根级区域的一个 variant 值。
- **`dynamic`**——只作形容词（"此处没有静态 schema"）。无 schema 时编码为 `variant`，有 schema 时编码为 `struct`/类型化 `collection`。
- **`collection`**——带 schema 的同质容器：`[schema][容器 kind][数据区]`，自描述里唯一允许嵌入 schema 的地方（§7）。

两层共用一个读者：**variant 层**（自定界，头字节定型）与 **struct/文档层**（schema 定型，格无 tag）。调用方永远知道自己在读哪一层，因为它知道有没有 schema：没有 schema 时字节就是 `variant`；有 schema（带外或 collection 头）时按 schema 的区域布局读。没有哪个线上字节在"struct 布局 / variant"之间切换；`TAG_SCHEMA = 0` 是 schema 值的标记，类型半字节 0 被保留，variant 永远不会被误认成 schema。

## 2. `vint`——无符号前缀单调变长整数

宽度 `w` 为 1..=9 字节。`w ≤ 8` 时首字节以 `w-1` 个前导 1 后接 0 终止；宽度 9 是单字节 `0xFF` 后接完整 8 字节大端 `u64`。首字节剩余位与后续字节是大端载荷。宽度 1 承载 7 位（`0..127`），每加一字节多 8 位载荷（`w = 8` 承载 56 位），宽度 9 承载全部 64 位。字节序等于数值序。非最小宽度拒收（`Error::OverlongVarint`）。

```text
0                  -> 00
127                -> 7F
128                -> 80 80
1000               -> 83 E8
16383              -> BF FF
2^56 - 1           -> FE FF FF FF FF FF FF FF
u64::MAX           -> FF FF FF FF FF FF FF FF FF
```

宽度边界：`w = 1`（前缀 `0x00`）0..127；`w = 2`（`0x80`）128..16383；每加一宽度多 8 位载荷，直到 `w = 8`（`0xFE`，最大 `2^56 - 1`）；`w = 9`（`0xFF` + 8 字节 BE）承载 `u64` 的其余部分。

### 2.1 构造

对 `v < 2^56`，宽度 `w` 是 1..=8 中满足 `v < 2^((w-1)*8 + (8-w))` 的最小整数；首字节是 `prefix(w) | 高载荷位`，其中 `prefix(w) = ((!0xFFFFu16 >> (w-1)) >> 8) as u8`，后跟剩余 `(w-1)` 个载荷字节（大端）。对 `v ≥ 2^56`，宽度为 9：字节 `0xFF` 后跟 `v.to_be_bytes()`。只允许最小宽度；解码器拒收不是最小宽度的编码。

### 2.2 ZigZag（仅 variant 有符号整数）

`zigzag(i64) = ((i << 1) ^ (i >> 63)) as u64`；逆变换 `(z >> 1) as i64 ^ -((z & 1) as i64)`。只用于 `variant` 有符号整数（`Int`），它们不是键材料。定宽有符号 schema 字段用二补码大端、不用 ZigZag；省空间的无符号 schema 字段直接用 `vint<W>`；`vint` 从不带符号。

## 3. schema 值

schema 是一等 acc 值：`TAG_SCHEMA = 0`（单字节 `0x00`）后跟紧凑 schema 语法。通用 variant 解码器拒收类型半字节 0。

### 3.1 schema kind

kind 字节 0..127（bit 7 只在 struct 字段的 kind 字节里是可选项，其它位置必须为 0）。

| kind | 名称 | kind 字节后的载荷 |
|---|---|---|
| 0 | `null` | 无（宽度 0） |
| 1 | `bool` | 无（宽度 1） |
| 2 | `u8` | 无（宽度 1） |
| 3 | `u16` | 无（宽度 2） |
| 4 | `u32` | 无（宽度 4） |
| 5 | `u64` | 无（宽度 8） |
| 6 | `i8` | 无（宽度 1） |
| 7 | `i16` | 无（宽度 2） |
| 8 | `i32` | 无（宽度 4） |
| 9 | `i64` | 无（宽度 8） |
| 10 | `f32` | 无（宽度 4） |
| 11 | `f64` | 无（宽度 8） |
| 12 | `fixed_bytes(N)` | `N` 为 vint（1..=usize） |
| 13 | `uuid4` | 无（宽度 16） |
| 14 | `uuid7` | 无（宽度 16） |
| 15 | `vocab<W>` | `W` 为 vint，取 1、2、4、8、16 之一 |
| 16 | `quant<P>` | `P` 为 vint（小数位数；固定 i64，宽度 8） |
| 17 | `offset(base)` | `base` 为 ZigZag vint（逻辑 i64；wire u32 位移，宽度 4） |
| 18 | `vint<W>` | `W` 为 vint，取 2、4、8 之一（无符号值域） |
| 19 | `str` | 无（变长） |
| 20 | `bytes` | 无（变长） |
| 21 | `list<T>` | 嵌套 schema `T` |
| 22 | `map<V>` | 嵌套 schema `V`（键为字符串语义；§4） |
| 23 | `struct` | 字段数 vint、struct flags 字节、然后字段 |
| 24 | `enum` | 变体数 vint，然后每变体 `[名字长 vint][UTF-8]` + 嵌套载荷 schema |
| 25 | `variant` | 无 |
| 26 | `ref` | schema 词表 id 为 vint（ADR-0007） |

**定宽 kind** 是 0..17（null 宽 0；`vocab<W>` 宽 W；`quant` 宽 8；`offset` 宽 4；uuid 16；fixed_bytes N）。**变长 kind** 是 18..26（`vint`、`str`、`bytes`、`list`、`map`、`struct`、`enum`、`variant`，以及展开后按目标 schema 的宽度分类的 `ref`）。

**`struct` 载荷：** `field_count`（vint）、`struct_flags`（一字节：bit 0 = 该 schema 允许根 variant 段；bit 1 = 该 schema 声明了 children 块；bits 2..7 必须为 0），bit 1 置位时紧跟 children 边界键（`[len vint][UTF-8]`，非空），然后 `field_count` 个字段。children 块的元素 schema 就是这个 struct 自己（自递归节点，ADR-0020）：子文档放在专门的区里，不会把同一个 schema 再写一遍。一个字段 = 名字（`[len vint][UTF-8]`）、kind 字节（`optional 位 0x80 | kind id`）、再跟该 kind 的参数/嵌套 schema。限制：深度 64（`MAX_DEPTH`）、同 struct 内重复字段名拒收、每 struct 至多 64 个可选字段、enum 的变体名 1..=65536 个且非空唯一、宽度/参数必须合法。声明了 children 块的 struct 可以没有声明字段；无 schema 的根用 `variant`（没有声明字段的 struct 拒收）。与 children 键同名的声明字段拒收。

**`enum`（24）载荷：** `variant_count` vint（`1..=65536`），随后每变体一个非空唯一名字（`[len vint][UTF-8]`）加嵌套载荷 schema。unit 变体是 `null` schema（宽 0，无载荷字节）；newtype 变体是载荷类型的 schema；命名或元组变体是 `struct` schema。名字只在 schema；线上按索引识别变体。enum 标签宽度由数量推出：count <= 256 为 1 字节，257..=65536 为 2 字节大端。64 层上限适用于变体子树。

**`enum` 单元格：** `[标签][所选变体的载荷单元格]`。载荷单元格按所选变体的 schema 单元格规则（定宽载荷写原始字节，变长载荷写自定界单元格）。unit 变体只有标签。标签 >= count 报错。根 schema 为 `enum` 的文档只有 enum 单元格字节：无 flags、无 presence bitmap、无分区。作为 struct 字段，`enum` 是变长 kind（required 进变长格、不占 bitmap 位；optional 占一位 presence bitmap，absent 零字节）。

**`ref`（26）：** vint id，指向调用方声明的 schema 词表（`SchemaVocabs`，id 从 1 起，带外）。编码器根保持内联，可把嵌套复合节点替换成 ref；解码器在任意位置解析 ref（含根 ref）并要求已声明作用域；ref 展开为有限树；不可递归。

## 4. map 与 array

map 是自己的 kind；不是带名字 tag 的帧数组。键语法在 variant 层与 schema 驱动的 `map<V>` 格中完全相同：

```text
key   = 00 [len vint][UTF-8 字节]        内联字符串（0 不是合法的词表 id）
      | n vint (n >= 1)                  当前 map-key 作用域的词表 id
```

map 保持插入序；解析后同名的两个键算重复（错误），包括一个内联、一个 id 的混合情形。没有 map-key 作用域时只有内联键能解码，id 键报错；作用域里未知 id 报错。编解码器从不 intern；表由调用方拥有、带外；id 从 1 起、永不重排。

**variant array / map**（§6）：头字节的类型半字节是 `Array` 或 `Map`；载荷是 variant 值拼接（array）或 `[键][variant 值]` 条目拼接（map）。没有元素/键计数；载荷长度定界遍历。

**schema 驱动的格：**

```text
list<T> 格 = [payload_len vint][元素格...]
map<V>  格 = [payload_len vint][ [键][按 V 的值格] ... ]
```

没有 count。`list<T>` 的定宽元素裸打包、无逐元素帧；payload_len 必须是元素宽度的整数倍。变长元素按各自格规则（`str` = `[len vint][UTF-8]`、嵌套 `struct` = `[payload_len vint][文档]`、`variant` = 它的头等）。map 值按 `V` 的格规则；map 键用上面的键语法（允许词表 id、逐条目与内联字符串混用）。解码走到载荷正好耗尽；尾部残缺的条目/元素是错误。

## 5. `struct` 文档布局

struct 根的文档（一个存储行，或嵌套 struct）是一串按固定顺序排列的区域；没有第二个 slot 或段，不存偏移，没有尾目录：

布局为什么是这样、而不是逐字段 tag、保留槽位、存位图大小或存区偏移：[layout-rationale.zh-CN.md](layout-rationale.zh-CN.md)。

```text
[定宽区]         必填定宽字段，声明序，原始字节
[flags 字节]     schema 有声明字段且灵活时才出现
                   bit 0  有可选字段在场 -> 后跟存在位图
                   bit 1  变长区非空
                   bit 2  根 variant 段在场
                   bit 3  children 块存在（非空）
                   bits 4..7 必须为 0
[存在位图]       ceil(可选字段数 / 8) 字节，LSB 在前；仅当 bit 0 置位
[可选定宽]       存在着的可选定宽字段，声明序，原始字节
[根 variant 段] 仅当 bit 2 置位时一个 variant 值
[变长格]         存在着的变长字段，声明序，各自定界
[children 块]    仅当 bit 3 置位：[payload_len vint][子文档...]，每个子文档都
                 是同 schema 的文档（ADR-0020）
```

规则：

- **退化布局。** 定宽区可以为空（下一个存在的区域从字节 0 开始）。只有必填定宽字段的 struct 就是定宽区本身：无 flags 字节、无位图。根为 `variant` 的 schema（没有声明字段的表）就是那一个 variant 值的字节：无 flags、无位图、无区域。flags 字节只在 schema 有声明字段且灵活（有可选字段、变长字段、开放根半或 children 块）时存在。根开放半只允许在 struct schema 的 bit 0 置位时出现；否则 flags bit 2 必须为 0。children 块只允许在 struct schema 的 bit 1 置位时出现；否则 flags bit 3 必须为 0，且 bit 3 置位但 children 区为空是错误。
- **定宽区与可选定宽。** 定宽字段偏移是 schema 常量：必填定宽字段宽度自字节 0 累加。可选定宽字段按存在者声明序打包；偏移由存在位图加 schema 宽度算出。缺席可选字段零字节。所有类别的可选字段（定宽、变长、`variant`）共用一个位图，按声明序，LSB 在前。
- **根 variant 段。** 承载 struct 文档的开放半。默认在变长格之前：偏移靠 schema+位图算术（定宽宽度 + 在场可选定宽宽度），到达开放半不用读任何头，跳过靠它自己的头长度。放变长格之后是已记录的备选（两种都不需要区长度，因为变长格自定界；但后者每次打开开放半都要走一遍变长帧头）。原生 `acc::Value` API 把开放半表示成未声明字段的 variant map；解码出的根 variant 为 `Null` 表示开放半为空。
- **children 块与普通字段的区别（匿名嵌套，ADR-0020）**。children 区不是字段：没有字段格、没有存在位图位、线上也没有名字——一个节点恰好拥有一个同 schema 的有序子列表，所以这个列表是匿名的、类型递归的。图的边没有这种形态：边是定形记录（`in`、`out`、`body`……），端点 id 是普通的声明字段，而 schema 驱动的格本来就是位置式的、没有逐行字段名，所以一条边就是普通 struct。节点的邻接表是普通的声明列表字段，不是 children 块。
- **变长格。** 对声明序里每个必填或在场的变长字段（按位图位），格字节为：

| 声明 kind | 格字节 |
|---|---|
| `str` | `[len vint][UTF-8]` |
| `bytes` | `[len vint][原始字节]` |
| `vint<W>` | vint 字节本身（自定界；无额外帧） |
| `list<T>` | `[payload_len vint][元素格...]` |
| `map<V>` | `[payload_len vint][条目...]` |
| `struct`（嵌套） | `[payload_len vint][嵌套文档]` |
| `variant` | 一个 variant 值（头里带载荷长度，无外层帧） |

- 任何地方都没有区长度。存在性来自 flags 字节；范围来自 schema 常量+位图（可选定宽）、variant 头长度（根 variant）、文档/帧结尾加每格自身框法（变长格）。自身规则自定界的变长格（str/bytes/vint/variant）不带额外长度；容器与嵌套 struct 带前置 `payload_len vint`，整个格可 O(1) 跳过。
- 边界与深度：写读两侧 `MAX_DEPTH = 64`（struct/list/map/variant 嵌套）；嵌套格的载荷必须正好读完；文档最后一个在场格之后的尾随字节是错误。

## 6. variant 层

```text
variant = [头字节] [载荷；恰好是头里的长度字节]
头字节  = (payload_len << 4) | type      高 4 位 payload_len 0..14，低 4 位 type
        | 0xF0 | type，后跟 vint payload_len    载荷长度 >= 15 的转义
```

类型半字节 0 留给 schema 值（`0x00` 开始 schema，永不作为 variant）。载荷长度是精确的：载荷被限制在该字节数内，且必须被该类型的解码器正好读完。

| type | 名称 | 载荷 |
|---|---|---|
| 1 | `UInt` | 无符号整数，vint |
| 2 | `Int` | 有符号整数，ZigZag vint |
| 3 | `F64` | 8 字节 IEEE 754 大端 |
| 4 | `Bool` | 1 字节，0 或 1 |
| 5 | `Null` | 0 字节 |
| 6 | `Str` | UTF-8 字节（长度即头的载荷长度，无内层长度） |
| 7 | `Bytes` | 原始字节 |
| 8 | `Array` | variant 值拼接；无 count |
| 9 | `Map` | `[键][variant 值]` 条目；无 count；键语法见 §4 |
| 10..15 | 空闲 | 整值解码按未知类型拒收；部分访问器按长度跳过 |

规则：载荷长度必须与类型一致（F64 = 8、Bool = 1、Null = 0、UInt/Int = 实际消耗的 vint 字节数）；类型自身的校验照常（Str 的 UTF-8、整数的最小 vint、Map 的解析名去重）；容器解码到载荷正好耗尽；`MAX_DEPTH = 64`。每个 variant 值都能只靠头字节跳过：读头、取长度（内联半字节或转义 vint）、越过载荷。每个 variant 自描述；struct 内的 `variant` 字段和根 variant 段用的就是这些字节。

variant 层承载 okm 值模型的无宽度形状：`U8/U16/U32/U64` 展宽为 `UInt`（okm 的展宽规则），`I64` 为 `Int`，加上 `F64`、`Str`、`Bytes`、`Bool`、`Null`、`Array`、`Map`。固定宽度属于 schema 格，不属于 variant 值。

## 7. collection 与 schema 嵌入

schema 只能在集合粒度自描述地嵌入：

```text
typed collection = [schema 值：00 + schema 语法（内联或 kind 26 ref）]
                   [容器 kind 字节：0x01 array | 0x02 map]
                   [数据区]
```

`array` 数据区是元素的 `list<schema>` 格编码（`[payload_len vint][元素格...]`）；`map` 数据区是带键条目的 `map<schema>` 格编码（键按 §4，值按该 schema）。一个 schema 管所有元素；`TypedRecords` 就是 `struct` schema 上的 array 情形（每行一份文档）。词表作用域（map-key 作用域，以及头是 `ref` 时的 schema 词表作用域）由调用方带外提供；线上不带表也不带作用域 id。

Rust API 把 array 情形暴露为 `TypedRecords { schema: Spec, rows }`（行是按字段名索引的 `acc::Value` map，每列一个值；`Spec::structure` 或 `Spec::from_value` 构造 schema）；`map` 容器目前只有线格式语法，没有公开的 Rust 类型。`Records` 是无 schema 的 variant 层替代。存储文档通常**不带 schema**：表元数据持有它（okm 元数据面 / 声明），行是一份 struct 文档（§5）。不存在 `schema` 字段 kind；schema 不能出现在 variant 值里（类型 0 拒收），没有命名定义，schema 词表 ref 需要已声明作用域；唯一的递归是 struct 的 children 块，其子文档使用同一个 struct schema（ADR-0020）。

## 8. 词表规则

- 两张独立的带作用域注册表，都属于调用方、都在带外：map-key 词表（`Vocab` / `Vocabs`，作用域 `VocabId`）与 schema 词表（`SchemaVocab` / `SchemaVocabs`）。键名与 schema id 在各自命名空间里，永不冲突。
- id 从 1 起；0 永远不是合法 id（在 map 键里它是内联字符串的转义）。id 分配后永不变。静态表把 id 定为位置 + 1；只追加表按首次写入顺序追加。编解码器从不分配或 intern：编码按只读引用接收作用域的表，由调用方分配。
- 作用域配对是调用方契约：id 键的字节换一个作用域就解出别的名字，编解码器检测不了。缺作用域只禁 id 形态（内联键和全内联 map 照常解码）；作用域不存在在入口报错。variant 值里的嵌套 map 和 list 共用该作用域。
- `vocab<W>` 是定宽 schema kind：W 字节无符号大端 id，指向该字段的数据词表（调用方拥有）；表永不上线。

## 9. 限制与拒收

`MAX_DEPTH = 64`（schema 树、struct/list/map/variant 嵌套、ref 展开）；每 struct 至多 64 个可选字段；重复 struct 字段名、解析后重复的 map 键、重复的 schema 词表项拒收；非最小 vint 拒收；载荷长度必须正好读完（尾随字节拒收）；未知 variant 类型由整值解码拒收（部分访问器可跳过）；未知词表 id、map 键里的 id 0、id 形态缺作用域、不支持的包装参数（非法 vocab 宽度、未知的 `vint<W>` 宽度）、带框载荷的尾随字节、超过深度上限，全部是错误。

## 10. 字节示例

`vint`：`0 -> 00`、`127 -> 7F`、`128 -> 80 80`、`1000 -> 83 E8`、`u64::MAX -> FF FF FF FF FF FF FF FF FF`。

`struct { a: u32（必填）, b?: str }` 且允许开放根半的 schema：

```text
00        TAG_SCHEMA
17        struct（kind 23）
02        两个字段
01        struct flags：bit 0 = 允许开放根半
01 61     字段 a：len 1，"a"
04        kind u32（4）
01 62     字段 b：len 1，"b"
93        kind str（19）| optional 位 0x80
```

`a = 1`、`b = "x"`、开放半 = variant `Null` 的文档：

```text
00 00 00 01   定宽区：u32 BE 1
07            flags：bit0 有可选在场、bit1 变长区非空、bit2 根 variant 在场
01            存在位图：b 在场
              （无可选定宽字段）
05            根 variant：头 len 0，type Null（5）-> 0x05
01 78         变长格 b：len 1 + "x"
```

同一文档，`b` 缺席且开放半缺席：

```text
00 00 00 01   定宽区
00            flags：bit0/bit1/bit2 全清零
              （无位图、无根 variant、无变长格）
```

`[1, 2]` 的类型化 `list<u32>` 格：`08 00 00 00 01 00 00 00 02`（`payload_len` 8，两个打包 u32）。

内联键 `"k"` → `1` 的类型化 `map<u32>` 格：`07 00 01 6B 00 00 00 01`（`payload_len` 7；键 `0x00`、len 1、`k`；值格 u32 1）。

variant map `{"a": 1}`：`59 00 01 61 12 02`——头 `0x59` = payload_len 5，type `Map`（9）；内联键（`00`、len 1、`a`）；值 `Int` 1 = 头 `0x12`（len 1，type 2）+ ZigZag vint `0x02`。
