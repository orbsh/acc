# acc

> **语言：** [English](README.md)（主版本） · 中文

acc 是一个 schema 驱动的二进制线格式。名字来自 aggregate（聚合）：一种编码把值、描述它的 schema 以及（通过词表）它使用的名字聚在一起。

## 主卖点：schema 就是 acc

schema 不是外部 IDL，也不是第二种线格式：它是带 tag 0（`TAG_SCHEMA`）的一等 acc 值，后面跟它自己的紧凑 schema 语法——每个节点一个 kind 字节（kind 0..26：null、bool、各种宽度整数与浮点、定宽与变长字节、uuid4/uuid7、vocab/quant/offset/vint 包装、str、bytes、list、map、struct、enum、variant，或 kind 26 = 引用调用方拥有的 schema 词表），struct 带字段名和 optional 位，嵌套深度跟着数据走。根 schema 保持内联以维持自描述；调用方声明 schema 词表作用域后，嵌套的复合 schema 可以用引用（kind 字节 + vint id，小 id 两个字节）。它随数据一起传输，可以比较、求哈希，用同一套 `Reader`/`Writer` 读写，并且能和数据一样任意嵌套（struct 套 struct、struct 的 list、struct 的 map）。带类型的记录批完全自描述：自己携带 schema，解码前不需要注册任何东西，也没有一条独立的 schema 信道需要同步。`Spec::to_value` / `Spec::from_value` 产出的 JSON 形状描述符树只是显示和交换形态，不是线上形态。自描述层还配了一个通用 wasm 解码器（`crates/acc-wasm`），不依赖任何词表就能解码值字节和类型化记录批。JSON Schema 只是这棵树的一种交换表示。

## 层次

- **声明值（declared values）**：闭合类型按 schema 编码字段：可选字段用 presence 位图，位置化的值按声明顺序写入，没有字段名、没有类型字节、没有帧长度。`AccWire` 为 Rust 类型生成编解码（v10 值模型不动这一层）。声明层容器有 `Vec<T>` 和插入保序的 `Map<T>`（ADR-0021）：map cell 是 count 后跟逐项 key（ADR-0012 key 语法，默认内联字符串，`encode_with_vocab`/`decode_with_vocab` 可写词表 id）再跟类型化值 cell。
- **Rust 直接 typed 值**：`AccTyped` 直接从 Rust struct 与 enum 生成 v11 struct 文档布局（`TypedDocument` / `TypedCell`；enum 变体映射到闭集 `enum` schema kind：unit = `null`，newtype = 载荷 schema，命名/元组 = `struct`），对 `payload_len` 使用一字节乐观回填，不经过 JSON 或 `acc::Value` 树。布局选择是运行时 `Options` 值：`Options::default()`（或 `Options::COMPACT`）把无符号整数写成 vint，`Options::FIXED` 保持声明的定宽，`with_int_encoding` 在预设上派生变体；`encode_typed_bytes_with` / `decode_typed_bytes_with` 接收它（`encode_typed_bytes` / `decode_typed_bytes` 用默认值），嵌套类型跟随同一选项。旧的 `AccWire` 声明层保持不变。`#[acc(open)]` 标在 struct 上声明 schema 的 open root variant segment（不是编码选项）：closed 结构以 `T` 编解码并拒绝未知字段；open 结构实现 `TypedOpenDocument`，API 形状为 `(T, Value)`（extras 是 variant map；空 map/`Null` 表示没有 root segment，无堆分配）。open/closed 位属于 schema，从不按值推断；完全动态的数据用 `Spec::Variant` / `acc::Value`。
- **variant 层**：任意自描述值（null、bool、uint、int、f64、string、bytes、array、保序 map）带一个头字节 `payload_len << 4 | type`（载荷 0..14 内联，15 = 转义 vint），然后是负载；容器由长度定界、无 count，每个值都能只靠头字节跳过。这是无 schema 的逃生口。正常路径用原生 `acc::Value` 树（`encode_value_with_spec`/`decode_value_with_spec`）；JSON 是边界，不是工作树。JSON 文本可以在两层都直接与 acc 字节互转、不建任何树：schema-less variant 层用 `encode_value_json` / `decode_value_json`（及 `_with_vocab`），每一种 `Spec` 形状（静态/optional/variant 字段、根 variant、open struct）用 `encode_json_with_spec` / `decode_json_with_spec`——都是一趟解析/写出，容器头回填（ADR-0017）。`acc` 不依赖 `serde_json`：serde 宿主打开可选的 `serde` feature 得到 `acc::Value` 的 `Serialize`/`Deserialize`（同一套 JSON 边界约定），`value_to_json_text` 把值树渲染成 JSON 文本（ADR-0018）。
- **struct 文档**：schema 驱动的记录：一串按固定顺序排列的区域（`定宽 | flags | 存在位图 | 可选定宽 | 根 variant 段 | 变长格 | children 块`），格无 tag、定宽格无长度、变长格自定界。开放根半是一个 variant 值；struct 还可以声明一个自递归的 `children` 块（ADR-0020）：一份同节点 schema 的匿名有序子列表，只在 Value/JSON 边界上有键（默认 `children`）。
- **Records**：variant 层里的同构记录数组：字段名写一次，然后每行一个 variant 值列表。自描述，不需要外部 schema。
- **类型化 collection / Typed records**：带 schema 的同质容器：`[schema 值][容器 kind 字节（array 或 map）][数据区]`；`TypedRecords` 是 struct schema 上的 array 情形。类型描述符随批传输，每格不带类型 tag；可选字段用每行 presence 位图；嵌套 struct/list/map 递归处理。

带帧的消息是一个版本字节（`VERSION`，当前为 12）加编码后的值。值 tag 0 是 schema 值（schema kind 26 是 schema 词表引用）。variant 层的类型半字节是 1 uint、2 int（ZigZag vint）、3 f64、4 bool、5 null、6 str、7 bytes、8 array、9 map；类型 0 保留，10..15 空闲。map 键自带形态，一个键 vint：`0` 后跟 `[len vint][UTF-8]` 是内联字符串，`n >= 1` 是词表 id；variant map 与 schema 驱动的 `map<V>` 共用这套语法。定宽 schema 数字一律大端；`vint` 是无符号前缀单调变长整数（宽度由首字节前导 1 位数给出，负载大端，字节序等于值序），variant 层有符号整数是同一布局上的 ZigZag vint；非最小 vint 宽度拒收。`Spec::FixedBytes(N)` 是定宽原始字节，`Spec::Bytes` 是带长度前缀的原始字节。

JSON 边界约定：超出 JSON 精确 f64 整数范围（±(2^53 - 1)）的整数写成十进制文本字面量（输入两种形态都接受）；数字相关包装（`offset`、`quant`、`vocab`、`vint`）先换算成逻辑数字（`offset` 是绝对 i64，`quant` 是带 P 位小数的十进制数），再按前面规则处理。`uuid4`/`uuid7` 用 RFC 4122 带连字符文本。带类型二进制格是 `<kind>:<base64>`（`bytes:...`、`fixed_bytes:...`）；未知/透明的 variant 字节是 `acc:<base64>`。时间相关类型用 RFC 3339 文本。

字节层面的布局参考：[docs/internals/wire-format.zh-CN.md](docs/internals/wire-format.zh-CN.md)。

## 声明 schema

没有运行时的 `CollectionSchema` 对象：schema 就是一个 `Spec` 值，或者能产出它的 Rust 类型。声明面有四条，按线上携带什么来分：

| API | 声明方式 | schema 在线上 | 形态 |
|---|---|---|---|
| `AccTyped` derive | Rust struct 与 enum（`#[derive(AccTyped)]`；struct 默认 closed，`#[acc(open)]` 声明 open root variant segment；enum 变成闭集 `enum` kind；选项是传给 encode/decode 的 `Options` 值） | 带外（`typed_spec(&opts)`；open schema 经 `TypedOpenDocument`） | 一份 v11 struct 文档或嵌套 cell；closed 是 `T`，open 是 `(T, Value)`；`encode_typed_bytes[_with]` / `TypedCell::encode_typed_cell` |
| `TypedRecords` | 显式 `Spec` + `acc::Value` 行 map | 头部内联：`[schema 值][array 容器 kind 0x01][数据区]` | 自描述类型化 collection（struct schema 上的 array），用 `encode_frame` 或 `Encode` 编码 |
| `Records` | 字段名 + variant 行格 | 自描述 variant 形状（名字写一次，然后每行 variant 值） | 无 schema 的同构行；没有 `Spec` |
| `AccWire` derive | Rust 类型；生成 `Encode`/`Decode`/`Fields`/`Schema` | 带外；`vocab_json` 导出描述符树 | 闭合声明值（fluxen 的 action 列表和 `Outflow`） |

`TypedRecords` 是 collection 的入口：

```rust
use acc::{Field, Spec, TypedRecords, Value};

let schema = Spec::structure(vec![
    Field { name: "slot".into(), ty: Spec::Str, optional: false },
    Field { name: "price".into(), ty: Spec::U64, optional: true },
]);
let batch = TypedRecords {
    schema,
    rows: vec![Value::Map(vec![
        ("slot".into(), Value::Str("a".into())),
        ("price".into(), Value::Uint(3)),
    ])],
};
let bytes = acc::encode_frame(&batch)?; // VERSION + schema + array kind + rows
```

`Spec` 可以直接用字面量构造（`Spec::U32`、`Spec::List`、`Spec::Struct { fields, open, children }`），也可以用 JSON 描述符（`Spec::from_value`）或 JSON Schema（`Spec::from_json_schema`）；JSON 形态是交换/显示形态，不是线上形态。描述符语法有专门参考：[docs/schema-descriptor.zh-CN.md](docs/schema-descriptor.zh-CN.md)。`TypedRecords` 的行是按字段名索引的 `acc::Value` map，不是 `AccTyped` 值；`AccTyped` 类型的 schema 可以从 `T::typed_spec(&opts)` 取得，但没有把它的值转成 `TypedRecords` 行的适配器。线格式还定义了 `map` 容器（`0x02`），当前 Rust API 只暴露 array 情形（`TypedRecords`）。列没有共同类型或不需要 schema 时用无 schema 的 `Records`。两者的字节布局见 [docs/internals/wire-format.zh-CN.md](docs/internals/wire-format.zh-CN.md) §7；决策见 ADR-0014 §4。

## 想法

这些是格式围绕的性质；第一条是其余各条的根。

1. **schema 本身用 acc 写，tag 排在最前面，而且可以嵌套。** tag 0 是一等 schema 值，带自己的紧凑语法，所以 schema 和数据共用同一个 `Reader`/`Writer` 和同一种带版本的格式：不需要外部 IDL，不需要第二种线格式来表示类型，解码前也不需要查 schema 注册表。嵌套不是特例——struct 套 struct、struct 的 list、struct 的 map 都是这棵 schema 树上普通节点——同一棵树还承担比较、求哈希、转 JSON Schema 和随批头传输。schema 的 JSON 形状 map 形态（`Spec::to_value`）只用于显示和交换。

2. **声明值不带字段 id。** protobuf 为每个在场字段付一个字段 tag，换来 schema 演进和跳过未知字段的能力。两端已经共享闭合 schema 时，这个 id 就是纯开销：acc 的声明值是位置化的，只有一个 presence 位图，没有逐字段 tag。

3. **类型化的行没有逐格 tag。** 一批记录声明了 schema 之后，每个格按声明类型编码：字符串只带长度前缀，整数是 varint，定宽值直接写，可选字段只占行位图的一位。嵌套结构用同一规则递归。

4. **struct array 保持自描述。** `Records` 每批写一次形状，而不是每行重复键名（JSON/CBOR/MessagePack 对 map 列表的做法），也不要求 schema 存在批外（protobuf、Avro、FlatBuffers、Parquet 的前提）。带 schema 的类型化批把这个取舍从"重复 tag"换成"批头一次 schema"。

5. **JSON Schema 是交换格式，不是定义。** acc 的 schema 树是主形态。`Spec::to_json_schema` / `Spec::from_json_schema` 双向转换，嵌套 schema 也包含在内：`struct` → 带 `properties`/`required`/`additionalProperties: false` 的 object，optional → 从 `required` 省略，list → `items`，map → `additionalProperties`，variant → `true`，标量 → 对应 JSON 类型；闭集 `enum` 在接受的子集里没有形态，导出直接拒绝。JSON Schema 的 object 不承载字段顺序，所以顺序放在 `x-acc-order` 里；JSON 混在一起的符号性和宽度放在 `x-acc-kind` 里。导入只接受这个结构子集，不认识的断言关键字（pattern、enum、ref、带声明字段的开放对象）直接拒绝而不是悄悄丢掉。

6. **词表接口让 map 键数字化。** 高频 map 键可以换成数字 id，通过调用方拥有、带外传递的带作用域词表解析。每张词表有一个 `VocabId` 作用域和独立的 id 空间（id 从 1 开始，永不复用）；消费处在编码/解码时声明作用域 id，词表从不写进编码值，形态是静态的或只追加的。形态是逐条目的，不是整个 map 的：键 vint `0` 引出内联字符串，`n >= 1` 是 id，所以热键占一个字节、冷键与溢出键保持内联、同一个 map 可混用。编码只读解析词表，从不 intern；分配归调用方。结构不需要这个：带类型的记录批把字段名在 schema 头里写一次。独立的 schema 词表对复合 schema 子树做同样的事：`SchemaVocab`/`SchemaVocabs`（同样是带作用域、带外、id 从 1 起、静态或只追加的形态，独立注册表所以不会和键名 id 相撞）支撑 schema kind 26 引用；根 schema 保持内联。

7. **一份声明，可切换的编码选项。** 类型化的 Rust 声明在运行时 `Options` 值下编码：默认（compact）把无符号整数写成 vint，线上更小；`Options::FIXED` 保持声明宽度，cell 可预测，适合存储和直接访问；`Options::default().with_int_encoding(...)` 在预设上派生变体。选项是数据——表声明、配置值、生成的调用方都能携带它——并作用于整份文档（嵌套类型跟随同一个值）。预设是 `Options::COMPACT` 和 `Options::FIXED`；新旋钮是新的 `Options` 字段加 `with_*` setter，不会是新的 profile 名字或 derive 属性。导出的 `Spec` 记录最终 kind。

8. **它的边界。** acc 的无符号 vint 是前缀单调的（字节序等于值序），但 acc 不是有序键编码：定宽有符号字段是二补码（不做符号翻转），variant 层有符号整数是 ZigZag，长度和 presence 位图不是键，记录和 map 保持调用方顺序；顺序变换归消费方键层。整个键都要按字节排序时请用专门的有序编码。acc 不是列式，也不打算靠字段跳过做前向兼容：闭合 schema 的演进靠版本或 schema 身份，而不是给每个字段付 tag。

## 布局

- `crates/acc`：编解码器本体：帧、声明值 trait（`Encode`、`Decode`、`Fields`、`Schema`）、通用值层、`Records`、typed records、词表、随机顶层字段访问（`access.rs`）和 JSON Schema 互换。
- `crates/acc-wasm`：面向自描述层（通用值 + `TypedRecords`）的通用 wasm 解码器，带 JS 加载器、Node 测试和入库的 `acc_wasm.wasm`。
- `crates/acc_derive`：`AccWire` 派生，为 Rust 类型生成 `Encode`、`Decode`、`Fields` 和 `Schema`；`AccTyped` 派生，生成 v11 typed 布局的 `TypedDocument` / `TypedCell`（`#[acc(open)]` 时生成 `TypedOpenDocument`），含 enum。

## 使用方

- fluxen：渲染器的线协议和动作词表。
- reflux：同一编解码器的 Python 绑定和 Rust SDK。
- DevTools：fluxen 的 Chrome 扩展用自己那份类型化 wasm 解 fluxen 词表；acc 提供自描述层的通用解码器（ADR-0005）。
- okm：使用通用值层和类型化行作为负载编码（okm 自己的键仍用 okm 的有序键编码；v2 合并文档已确定，见 okm ADR-0093）。

## 版本

发布 tag 为 `v0.<wire>.<patch>`：次版本号就是线上的 `VERSION` 字节（`v0.10.x` 对应 wire 版本 10），修订号只在 wire 版本不变时递增。wire 变化一定推进次版本（`0.10` → `0.11`）；在 Cargo 的 0.x 规则下 `^0.10` 不接受 `0.11`，所以 wire 变化永远不会成为兼容升级。不改 wire 字节的 Rust API 增补与修缺陷走修订版。Rust API 尚未稳定期间主版本保持 0；宣布 1.0，或者把 wire 版本放到主版本位置（`v10.0.x`），是另一个决定——一旦兼容的次版本升级不能再承载 wire 变化，wire 版本就必须是主版本号。

## 历史

2026-12-21 从 `fluxen` 的 `crates/acc` 切出（保留历史）。最初的格式决定是 fluxen 仓库的 ADR 0080；格式自身的决定在 [docs/adr](docs/adr/README.zh-CN.md)。
