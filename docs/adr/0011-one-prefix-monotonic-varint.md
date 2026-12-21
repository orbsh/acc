# 0011 — One unsigned varint: prefix-monotonic, byte order equals value order

> **Languages:** English (primary) · [中文](0011-one-prefix-monotonic-varint.zh-CN.md)

**Status:** Accepted (2026-12-21) — landed: `crates/acc/src/lib.rs` (`Writer::put_varint`, `Reader::get_varint`, golden and non-minimal tests), `VERSION = 9`; `crates/acc-wasm` rebuilt and its Node golden updated.

## Context

acc used LEB128 for its unsigned varint: 7 payload bits per byte with the high bit as continuation. LEB128 is compact for small values, but its byte order is the reverse of value order for the first byte (larger values have larger continuation bits, while small values start with a large low byte). okm's payload layer uses a different encoding — a prefix-monotonic varint whose first byte's leading ones give the width and whose payload is big-endian — so an integer could ride in an ordered index segment without a swap transform. Having two unsigned varints across the two repos meant one format could not simply embed the other's integer bytes.

## Decision

1. **One unsigned varint, prefix-monotonic.** Width `w` is 1..=9 bytes. The first byte starts with `w-1` ones and a zero terminator; the remaining bits of the first byte and the following bytes are the big-endian payload. Width 1 carries 7 bits (`0..2^7-1`), width 2 carries 14 bits (`2^7..2^14-1`), and each extra byte adds 7 payload bits up to width 8 (56 bits). Width 9 is `0xFF` followed by the full 8-byte big-endian `u64` (`2^56..2^64-1`). `0` is `[0x00]`, `127` is `[0x7F]`, `128` is `[0x80, 0x80]`, `1000` is `[0x83, 0xE8]`, and `u64::MAX` is nine bytes starting `0xFF`. Prefix bytes increase strictly with width, so lexicographic byte order equals numeric order.
2. **LEB128 is removed.** There is no second unsigned varint in acc. Every unsigned use — schema ids and field counts, string/bytes/list/map lengths and counts, generic value tags' numeric payloads, typed uint cells, native `acc::Value` uints, random-access skipping, vocabulary key ids — goes through `Writer::put_varint` / `Reader::get_varint`, and therefore changes together.
3. **ZigZag is unchanged.** Signed integers still map `i64 -> u64` with the same zigzag bijection (`0 -> 0`, `-1 -> 1`, `1 -> 2`, …) and then call `put_varint`; only the unsigned layout underneath changes. Signs and small magnitudes keep their one-byte encodings.
4. **The decoder derives width from the first byte and rejects non-minimal encodings.** `first.leading_ones() + 1` gives the width; a truncated first byte or payload is `Error::Eof`; a width wider than the value needs (for example `[0x80, 0x00]` encoding 0 in width 2, or a width-9 prefix carrying a value below `2^56`) is `Error::OverlongVarint`. The range of a width is therefore canonical on both encode and decode.
5. **Wire version 9.** The wire changes for every value whose varint is multi-byte, so `VERSION` moves from 8 to 9. Frames carry the version byte; unframed schema-supplied rows carry no version byte and change with their schema.

## Consequences

acc and okm now share one unsigned varint layout and its byte-value ordering property. Values below 128 encode to one byte as before; multi-byte encodings differ from LEB128 and old frames are refused at the version byte. ZigZag signed values and all other encodings are unchanged apart from the unsigned varint they contain. Length and count prefixes now also use the same prefix-monotonic form; lengths are never compared, so only the encoding compatibility matters.

Tests: `crates/acc/src/lib.rs` unit tests lock the golden bytes for `0`, `127`, `128`, `1000`, `16383`, `16384`, and `u64::MAX`, width boundaries, byte-order-equals-value-order, truncated input and non-minimal rejection; the existing suite exercises every varint path.
