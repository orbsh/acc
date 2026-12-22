# 0012 — map 键自带形态：词表 id 或内联字符串

> **语言：** [English](0012-per-entry-map-key-form.md)（主版本） · 中文

**状态：** Accepted（2026-12-21）——作为 ADR-0014 的一部分在 `VERSION` 10 落地（variant 头字节在 `crates/acc/src/lib.rs`；键语法实现在 `crates/acc/src/lib.rs` 与 `crates/acc/src/typed.rs`；map 级 tag 分裂退役）。取代 ADR-0003 的 map 级模式分裂（决策 4、5 的 tag 分家），退役 `TAG_MAP_VOCAB`。

## 背景

ADR-0003 把词表做成了 map 级模式：一个 tag 表示整个 map 的键都是内联字符串（`TAG_MAP`，10），另一个表示键全是词表 id（`TAG_MAP_VOCAB`，11），两种字节形态不可互换。对于"一个 map 里全是重复名字"或"全是新名字"的值，这够用；但键的形态决策放错了粒度：同一个 map 里的键频率差异很大。开放文档（okm 的动态半）每行重复少数热键，同时带着大量只出现一次的长尾名字；只有一个 map tag 时，编码器要么给每个名字都分配 id——字典被一次性键填满，有界 id 空间（okm 的字段名词汇表是 `u16`，到上限报 `VocabularyExhausted`）最终让写入变成错误——要么整个 map 放弃 id，丢掉热键的字节收益。acc 内部也看得到同样的不对称：一个 map 键是否命中表项，是这个键的属性，不是包围它的 map 的属性。

## 决策

1. **一个 map tag；键自带形态。** 通用值层只有一个 map tag（`TAG_MAP = 10`）。map 的载荷就是它的条目，按 ADR-0013 以长度定界（不带 count）；每条是键后跟一个通用值（头字节按 ADR-0013）。键是一个 varint，含义为：
   - `0`：后跟内联字符串——`length varint + UTF-8 字节`。`0` 不是合法的词表 id（id 从 1 起），所以这个转义不花额外空间。
   - `n ≥ 1`：当前作用域的词表 id `n`。
   `TAG_MAP_VOCAB = 11` 退役；tag 11 空出。`VERSION` 9 → 10。条目保持插入顺序，同一个 map 可以自由混用两种键形态。
2. **代价与不变量。** id 键是 `[id varint][带 tag 值]`——id ≤ 127 仍是一字节，和旧词表 map 一样。内联字符串键是 `[0][len varint][UTF-8][带 tag 值]`——比 v9 的字符串键 map 条目多一个字节；换来的是 map 类型只有一种编码，且逐键选择永远可用。重复键按解析后的名字跨两种形态检查：同一个 map 里内联 `"x"` 与解析为 `"x"` 的 id 算重复。未知 id、重复 id、作用域不匹配仍是错误。
3. **编解码器只是只读解析器；分配归调用方。** 编码按共享引用接收作用域的表；名字在表里有 id 的键写成 id，其余键写成内联字符串。编解码器从不创建 id。当前 API 的隐式编码期 intern（`encode_value_vocab`、`encode_*_with_vocab`、带 `Some(vocab)` 的 `encode_value_with_spec`）取消；需要 id 的调用方先在自己的表里分配（okm：字段名词典面；fluxen：连接作用域的本地表）。`Vocab::intern` 保留为调用方侧的追加操作。
4. **没有 id 时，无作用域解码降级而不是失败。** 只含内联键的 map 不需要任何词表作用域即可解码（`decode_value`）；没有声明作用域的 id 键仍是错误。带作用域解码接受两种形态的任意混合，嵌套 map 沿用同一作用域（ADR-0003 决策 5 不变）。
5. **schema 驱动的 map 格用同一种键字段。** `Spec::Map` 格的键语义上是字符串（map 是字符串键的，id 指的就是它表项命名的那个字符串——词表改的是键的拼写，不是 map 的类型）。它的格编码从 `count + (字符串键, 值格)*` 改为 `count + (键, 值格)*`，键用与通用 map 相同的 varint：`0` 引出内联字符串（`len` + UTF-8），`n ≥ 1` 是作用域 id；值格仍按内层 schema 编码，schema 语法不变（map kind 8 仍只跟值 schema）。逐键形态自描述，所以 schema 不需要 vocab/无 vocab 两种变体——同一份 schema 字节能解两种拼写，作用域缺席只在真有 id 键时才要紧。
6. **保持不变的部分。** `Spec::Struct` 的字段名只在 schema 头里写一次，不用词表——结构仍走 struct。schema 驱动的标量、复合与 struct 格仍按声明 tag-free、定宽格无长度。`Vocab` 语义（调用方拥有、带外、id 从 1 起、静态或只追加、作用域配对是契约）不变。schema 词表（`SchemaVocab`，kind 10）是另一张表，不受影响。

## 考虑过的替代方案

- **保留两个 tag，只在 `TAG_MAP_VOCAB` 上加 `0` 转义。** 解决了混合 map，但同一个 map 类型仍有两种编码，且对不混用的 map 仍被迫做 map 级模式选择；否决——形态属于键。
- **把键形态标志放进值 tag 字节并调整条目顺序（`[tag|flag][key][payload]`）。** 内联键零额外字节，但值 tag 的 bit 7 变成上下文相关（只在 map 条目内有意义），并把键解码耦合到值 tag；否决——每个内联键一字节比上下文相关的 tag 规则便宜。
- **在键 varint 里留一位（`id << 1 | form`）。** 把一字节 id 范围砍半（id ≥ 64 变两字节）去省字符串的一字节；否决——热 id 正是词表存在的路径。
- **一个 map 内分两段（id 在前、字符串在后）。** 省掉每字符串一字节，但破坏插入顺序，除非再加顺序字段；否决。
- **把频率策略做进 acc（第二次出现才 intern）。** 策略属于表的所有者——okm 字典有自己的只追加规则、容量与晋升判据，fluxen 连接表有自己的；acc 提供逐键形态与解析器，不提供策略。

## 后果

- 混合 map 可表达：热键花一个 id 字节，冷键与溢出的键保持内联字符串，有界字典到上限不再让写入失败——okm 适配器对不打算 intern 的名字不再分配 id 即可（哪些名字该拿 id 是 okm 的晋升策略，归 okm 决定）。
- `VERSION` 9 → 10；每个通用层的 map 都换 tag 字节（v9 `TAG_MAP` 10 的条目多一个 `0` 转义；v9 `TAG_MAP_VOCAB` 11 的 id 条目字节不变、挪到 tag 10 下），每个 schema 驱动的 `Spec::Map` 格都换键字节（同样的 `0` 转义）；各消费方 golden 都会变：fluxen 帧、reflux Python 绑定测试、okm 文档（`__okm_dynamic__` map 与 dynamic-only 根）、`acc-wasm` 及其 Node golden、`bindings/acc-py`。
- API 表面：编码函数改收 `&Vocab` 而非 `&mut Vocab`（不做内部修改）；`encode_value_bytes_with_vocab`、`TypedRecords::encode_with_vocab`、`encode_value_with_spec` 随之调整；schema 驱动的编解码路径把可选作用域同时穿进 `Spec::Map` 格与 `Spec::Dynamic` 格；解码签名除接受两种键形态外不变。
- 落地时同步的文档：ADR-0003（状态行与决策 4–5）、ADR-0006/0008/0010 中 `TAG_MAP_VOCAB`/tag 11 的提及、README 层次与想法 6、`docs/internals/value-codec.md`（值 tag 表、map 条目、schema map 格、字节示例）、PLAN Phase 9。
- 测试：混合 map（id 与内联并存）、只含内联键的无作用域 map、无作用域的 id 键拒收、跨形态重复键、嵌套 map 共作用域、`TypedRecords`/`encode_with_spec` 的动态格、schema 驱动 `Spec::Map` 格的两种键形态与无作用域情形、旧 tag 11 按未知 tag 拒收。
