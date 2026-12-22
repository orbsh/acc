# acc

> **语言：** [English](README.md)（主版本） · 中文

acc 是一个 schema 驱动的二进制线格式。名字来自 aggregate（聚合）：一种编码把值、描述它的 schema 以及（通过词表）它使用的名字聚在一起。

## 主卖点：schema 就是 acc

schema 不是外部 IDL，也不是第二种线格式：它是带 tag 0（`TAG_SCHEMA`）的一等 acc 值，后面跟它自己的紧凑 schema 语法——每个节点一个 kind 字节（struct、list、map、标量，或 kind 10 = 引用调用方拥有的 schema 词表），struct 带字段名和 optional 位，嵌套深度跟着数据走。根 schema 保持内联以维持自描述；调用方声明 schema 词表作用域后，嵌套的复合 schema 可以用 2 字节引用。它随数据一起传输，可以比较、求哈希，用同一套 `Reader`/`Writer` 读写，并且能和数据一样任意嵌套（struct 套 struct、struct 的 list、struct 的 map）。带类型的记录批完全自描述：自己携带 schema，解码前不需要注册任何东西，也没有一条独立的 schema 信道需要同步。`Spec::to_value` / `Spec::from_value` 产出的 JSON 形状描述符树只是显示和交换形态，不是线上形态。自描述层还配了一个通用 wasm 解码器（`crates/acc-wasm`），不依赖任何词表就能解码值字节和类型化记录批。JSON Schema 只是这棵树的一种交换表示。

## 层次

- **声明值（declared values）**：闭合类型按 schema 编码字段：可选字段用 presence 位图，位置化的值按声明顺序写入，没有字段名、没有类型字节、没有帧长度。`AccWire` 为 Rust 类型生成编解码。
- **通用值层（the generic value layer）**：任意值（null、bool、int、uint、float、string、bytes、array、保序 map）带一个单字节类型 tag，然后是负载。这是无 schema 的逃生口。正常路径用原生 `acc::Value` 树（`encode_value_with_spec`/`decode_value_with_spec`）；`serde_json` 形态和 base64 只作为交换边界。
- **Records**：通用层里的同构记录数组：字段名写一次，然后每行一个带 tag 的值列表。自描述，不需要外部 schema。
- **Typed records**：带 schema 的记录批：类型描述符作为带 tag 的 schema 值（tag 0 + 紧凑 schema 语法）随批一起传输，所以每格不用带类型 tag；可选字段用每行的 presence 位图；嵌套结构、列表、map 递归处理。

带帧的消息是一个版本字节（`VERSION`，当前为 9）加编码后的值。值 tag 0 是 schema 值（schema kind 10 是 schema 词表引用）；通用值层的 tag 从 1 开始（`TAG_BYTES = 8` 是带长度前缀的原始字节串，JSON 里表现为 `acc:bytes:<base64>`）。Map 保持插入顺序。Schema kind 11 是透明 bytes（`Spec::Bytes`，可选固定宽度）。无符号整数用唯一一种前缀单调 varint（宽度由首字节前导 1 位数给出，负载大端，字节序等于值序），有符号整数用同一布局上的 zigzag varint；非最小宽度 varint 拒收。

字节层面的布局说明：当前 v9 格式见 [docs/internals/value-codec.zh-CN.md](docs/internals/value-codec.zh-CN.md)；ADR-0014 目标格式（存储优先值模型，`VERSION` 10，实现待做）的权威参考见 [docs/internals/wire-format.zh-CN.md](docs/internals/wire-format.zh-CN.md)。

## 想法

这些是格式围绕的性质；第一条是其余各条的根。

1. **schema 本身用 acc 写，tag 排在最前面，而且可以嵌套。** tag 0 是一等 schema 值，带自己的紧凑语法，所以 schema 和数据共用同一个 `Reader`/`Writer` 和同一种带版本的格式：不需要外部 IDL，不需要第二种线格式来表示类型，解码前也不需要查 schema 注册表。嵌套不是特例——struct 套 struct、struct 的 list、struct 的 map 都是这棵 schema 树上普通节点——同一棵树还承担比较、求哈希、转 JSON Schema 和随批头传输。schema 的 JSON 形状 map 形态（`Spec::to_value`）只用于显示和交换。

2. **声明值不带字段 id。** protobuf 为每个在场字段付一个字段 tag，换来 schema 演进和跳过未知字段的能力。两端已经共享闭合 schema 时，这个 id 就是纯开销：acc 的声明值是位置化的，只有一个 presence 位图，没有逐字段 tag。

3. **类型化的行没有逐格 tag。** 一批记录声明了 schema 之后，每个格按声明类型编码：字符串只带长度前缀，整数是 varint，定宽值直接写，可选字段只占行位图的一位。嵌套结构用同一规则递归。

4. **struct array 保持自描述。** `Records` 每批写一次形状，而不是每行重复键名（JSON/CBOR/MessagePack 对 map 列表的做法），也不要求 schema 存在批外（protobuf、Avro、FlatBuffers、Parquet 的前提）。带 schema 的类型化批把这个取舍从"重复 tag"换成"批头一次 schema"。

5. **JSON Schema 是交换格式，不是定义。** acc 的 schema 树是主形态。`Spec::to_json_schema` / `Spec::from_json_schema` 双向转换，嵌套 schema 也包含在内：`struct` → 带 `properties`/`required`/`additionalProperties: false` 的 object，optional → 从 `required` 省略，list → `items`，map → `additionalProperties`，dynamic → `true`，标量 → 对应 JSON 类型。JSON Schema 的 object 不承载字段顺序，所以顺序放在 `x-acc-order` 里；JSON 混在一起的符号性放在 `x-acc-kind: "uint"` 里。导入只接受这个结构子集，不认识的断言关键字（pattern、enum、ref、带声明字段的开放对象）直接拒绝而不是悄悄丢掉。

6. **词表接口让 map 键数字化。** 高频 map 键可以换成数字 id，通过调用方拥有、带外传递的带作用域词表解析。每张词表有一个 `VocabId` 作用域和独立的 id 空间（id 从 1 开始，永不复用）；消费处在编码/解码时声明作用域 id，词表从不写进编码值，形态是静态的或只追加的。结构不需要这个：带类型的记录批把字段名在 schema 头里写一次，所以词表只服务动态 map 面。独立的 schema 词表对复合 schema 子树做同样的事：`SchemaVocab`/`SchemaVocabs`（同样是带作用域、带外、id 从 1 起、静态或只追加的形态，独立注册表所以不会和键名 id 相撞）支撑 schema kind 10 引用；根 schema 保持内联，重复的嵌套 schema 只花 2 字节。

7. **它的边界。** acc 的无符号 varint 是前缀单调的（字节序等于值序），但 acc 不是有序键编码：有符号整数是 zigzag，长度和 presence 位图不是键，记录和 map 保持调用方顺序；整个键都要按字节排序时请用专门的有序编码。acc 不是列式，也不打算靠字段跳过做前向兼容：闭合 schema 的演进靠版本或 schema 身份，而不是给每个字段付 tag。

## 布局

- `crates/acc`：编解码器本体：帧、声明值 trait（`Encode`、`Decode`、`Fields`、`Schema`）、通用值层、`Records`、typed records、词表、随机顶层字段访问（`access.rs`）和 JSON Schema 互换。
- `crates/acc-wasm`：面向自描述层（通用值 + `TypedRecords`）的通用 wasm 解码器，带 JS 加载器、Node 测试和入库的 `acc_wasm.wasm`。
- `crates/acc_derive`：`AccWire` 派生，为 Rust 类型生成 `Encode`、`Decode`、`Fields` 和 `Schema`。

## 使用方

- fluxen：渲染器的线协议和动作词表。
- reflux：同一编解码器的 Python 绑定和 Rust SDK。
- DevTools：fluxen 的 Chrome 扩展用自己那份类型化 wasm 解 fluxen 词表；acc 提供自描述层的通用解码器（ADR-0005）。
- okm：使用通用值层和类型化行作为负载编码（okm 自己的键仍用 okm 的有序键编码；v2 合并文档已确定，见 okm ADR-0093）。

## 历史

2026-12-21 从 `fluxen` 的 `crates/acc` 切出（保留历史）。最初的格式决定是 fluxen 仓库的 ADR 0080；格式自身的决定在 [docs/adr](docs/adr/README.zh-CN.md)。
