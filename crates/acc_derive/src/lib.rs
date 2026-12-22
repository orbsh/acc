// Unit tests may use the unwrap/panic vocabulary the production targets are
// denied (a panicking test is a failing test). `cfg(test)` is on only for this
// crate's own test build; `tests/` crates set the same line at their own root.
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]

mod typed;
mod wire;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use syn::{DeriveInput, parse_macro_input};

fn into_ts(result: syn::Result<TokenStream2>) -> TokenStream {
    match result {
        Ok(output_stream2) => output_stream2.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// The `acc` binary wire codec: `Encode`, `Decode`, `Fields` and the schema descriptor.
///
/// `ui_acrete` is listed as an inert helper so a type carrying fluxen's variant
/// attributes still derives when that crate's `ops` feature is off; the derive never
/// reads it.
#[proc_macro_derive(AccWire, attributes(acc, ui_acrete))]
pub fn acc_wire(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    into_ts(wire::derive_wire(&ast))
}

/// Direct Rust-type encoder/decoder for the v10 schema-driven typed layout: generates
/// `TypedDocumentFor<P>` / `TypedCellFor<P>` for every profile plus the default `TypedDocument`
/// / `TypedCell` API (default: `compact`, varint unsigned ints) with the v10 region order and
/// optimistic `payload_len` backfill. `#[acc(profile = "fixed")]` / `#[acc(profile = "compact")]`
/// generate convenience methods for the fixed presets. No JSON or `acc::Value` tree is built;
/// `Option<T>` fields are optional, other fields required.
#[proc_macro_derive(AccTyped, attributes(acc))]
pub fn acc_typed(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    into_ts(typed::derive_typed(&ast))
}
