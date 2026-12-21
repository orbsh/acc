//! The generic acc decoder for browsers and other JS hosts (ADR-0005).
//!
//! It decodes only what acc makes self-describing: the generic value layer and a schema-bearing
//! `TypedRecords` batch (its schema travels in the batch). Closed vocabularies — declared types,
//! fluxen's actions — are not decodable here without their schema; that is the consuming
//! project's decoder (fluxen ships its own extension decoder for its vocabulary).
//!
//! The wasm ABI is hand-rolled (no wasm-bindgen): `alloc`/`release` manage input bytes, and each
//! decode function returns a pointer to `[u32 little-endian json length][json bytes]`. Every
//! reply is `{"ok":true,"value":<json>}` or `{"ok":false,"error":"..."}`.

/// Result buffer layout: [u32 little-endian json length][json bytes].
fn reply(json: String) -> u32 {
    let bytes = json.into_bytes();
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&bytes);
    // Boxed slice: the allocation layout is exactly (4 + json len) bytes, so `release` can
    // reconstruct it as Vec<u8> with len == capacity without allocator-layout mismatch.
    Box::leak(out.into_boxed_slice()).as_mut_ptr() as u32
}

fn ok_value(value: &serde_json::Value) -> u32 {
    match serde_json::to_string(value) {
        Ok(json) => reply(format!("{{\"ok\":true,\"value\":{json}}}")),
        Err(e) => err_reply(format!("json: {e}")),
    }
}

fn err_reply(msg: impl std::fmt::Display) -> u32 {
    let text = msg.to_string();
    let quoted = serde_json::to_string(&text).unwrap_or_else(|_| "\"decode error\"".to_string());
    reply(format!("{{\"ok\":false,\"error\":{quoted}}}"))
}

/// Allocate `len` zeroed bytes for the JS side to write an input buffer into.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: u32) -> u32 {
    // Boxed slice: after `release(ptr, len)` the allocation layout is exactly `len` bytes.
    Box::leak(vec![0u8; len as usize].into_boxed_slice()).as_mut_ptr() as u32
}

/// Free a buffer previously returned by `alloc` or a decode function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn release(ptr: u32, len: u32) {
    if ptr != 0 && len != 0 {
        // SAFETY: the pointer and length come from a leaked Vec<u8> on the JS side of this ABI.
        drop(unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) });
    }
}

/// Decode one unframed generic value (`encode_value_bytes`) to JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn decode_value(ptr: u32, len: u32) -> u32 {
    if len == 0 {
        return err_reply("empty value");
    }
    // SAFETY: `ptr`/`len` come from `alloc` in the same wasm memory; the caller frees them.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    match acc::decode_value_bytes(bytes) {
        Ok(value) => ok_value(&value),
        Err(e) => err_reply(format!("value: {e}")),
    }
}

/// Decode one framed `TypedRecords` message (`VERSION` byte + schema + rows) to
/// `{"schema": <acc schema value>, "rows": [...]}`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn decode_typed_records(ptr: u32, len: u32) -> u32 {
    if len == 0 {
        return err_reply("empty message");
    }
    // SAFETY: same ABI as `decode_value`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    match acc::decode_frame::<acc::TypedRecords>(bytes) {
        Ok(batch) => {
            let schema = match batch.schema.to_value() {
                Ok(schema) => schema,
                Err(e) => return err_reply(format!("typed records schema: {e}")),
            };
            let out = serde_json::json!({ "schema": schema, "rows": batch.rows });
            ok_value(&out)
        }
        Err(e) => err_reply(format!("typed records: {e}")),
    }
}
