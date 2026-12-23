// Generic acc decoder Node test: `node crates/acc-wasm/test/decoder.test.mjs` (build first).
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createDecoderFromBytes } from "../js/acc.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasm = await readFile(path.join(here, "..", "acc_wasm.wasm"));
const dec = await createDecoderFromBytes(wasm);
const hex = (s) => Uint8Array.from(Buffer.from(s, "hex"));

// Unframed generic value: {"a":1} (variant map, head 0x59 = payload 5, type 9).
const VALUE = hex("590001611202");

// Framed TypedRecords (VERSION 0x0a): schema struct {slot: str, price: u64}, rows a/1 and b/2.
const TYPED = hex(
  "0a0017020004736c6f74130570726963650501180b00000000000000010201610b0000000000000002020162",
);

{
  const reply = dec.decodeValue(VALUE);
  assert.equal(reply.ok, true, JSON.stringify(reply));
  assert.deepEqual(reply.value, { a: 1 });
}

{
  const reply = dec.decodeTypedRecords(TYPED);
  assert.equal(reply.ok, true, JSON.stringify(reply));
  assert.deepEqual(reply.value, {
    schema: {
      struct: [
        { name: "slot", type: "str" },
        { name: "price", type: "u64" },
      ],
    },
    rows: [
      { slot: "a", price: 1 },
      { slot: "b", price: 2 },
    ],
  });
}

// Error paths reply {ok: false, error} instead of throwing or panicking.
{
  const empty = dec.decodeValue(new Uint8Array());
  assert.equal(empty.ok, false);
  assert.match(empty.error, /empty value/);
}
{
  const bad = dec.decodeValue(hex("ff"));
  assert.equal(bad.ok, false);
}
{
  // Wrong wire version in the frame header.
  const wrong = TYPED.slice();
  wrong[0] = 5;
  const reply = dec.decodeTypedRecords(wrong);
  assert.equal(reply.ok, false);
  assert.match(reply.error, /version/i);
}
{
  // A framed message is not an unframed generic value.
  const reply = dec.decodeValue(TYPED);
  assert.equal(reply.ok, false);
}

console.log("decoder tests OK");
