// Generic acc decoder loader: wraps acc_wasm.wasm's hand-rolled ABI.
//
// The wasm exports alloc/release for input bytes; decode_value/decode_typed_records return a
// pointer to [u32 LE json length][json bytes]. Every call replies with `{ok: true, value}` or
// `{ok: false, error}`.

export async function createDecoder(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`decoder fetch failed: ${res.status}`);
  return createDecoderFromBytes(await res.arrayBuffer());
}

export async function createDecoderFromBytes(bytes) {
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return wrap(instance);
}

function wrap(instance) {
  const ex = instance.exports;

  function call(fn, bytes) {
    if (!(bytes instanceof Uint8Array)) bytes = new Uint8Array(bytes);
    const len = bytes.byteLength;
    const ptr = ex.alloc(len) >>> 0;
    if (len) new Uint8Array(ex.memory.buffer, ptr, len).set(bytes);
    let outPtr;
    try {
      outPtr = ex[fn](ptr, len) >>> 0;
    } finally {
      ex.release(ptr, len);
    }
    const view = new DataView(ex.memory.buffer);
    const outLen = view.getUint32(outPtr, true);
    const out = new Uint8Array(ex.memory.buffer, outPtr + 4, outLen).slice();
    ex.release(outPtr, 4 + outLen);
    const text = new TextDecoder().decode(out);
    try {
      return JSON.parse(text);
    } catch (e) {
      return { ok: false, error: `decoder reply is not JSON: ${e}` };
    }
  }

  return {
    decodeValue: (bytes) => call("decode_value", bytes),
    decodeTypedRecords: (bytes) => call("decode_typed_records", bytes),
  };
}
