use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, GenericArgument, LitStr, Member, PathArguments,
    Type,
};

#[derive(Default)]
struct SerdeInfo {
    skip_serializing_if: Option<syn::ExprPath>,
    default_fn: Option<syn::ExprPath>,
    has_default: bool,
    skip: bool,
}

struct FieldInfo {
    member: Member,
    /// Local binding name used in decode / enum variant patterns.
    name: String,
    ty: Type,
    optional: bool,
    option_inner: Option<Type>,
    skip_fn: Option<syn::ExprPath>,
    default_fn: Option<syn::ExprPath>,
    children: bool,
}

fn parse_serde(attrs: &[Attribute]) -> syn::Result<SerdeInfo> {
    let mut info = SerdeInfo::default();
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip_serializing_if") {
                let lit: LitStr = meta.value()?.parse()?;
                let path = syn::parse_str::<syn::ExprPath>(&lit.value())
                    .map_err(|e| syn::Error::new(lit.span(), format!("bad predicate: {e}")))?;
                info.skip_serializing_if = Some(path);
            } else if meta.path.is_ident("skip") {
                info.skip = true;
            } else if meta.path.is_ident("default") {
                if meta.input.peek(syn::Token![=]) {
                    let lit: LitStr = meta.value()?.parse()?;
                    let path = syn::parse_str::<syn::ExprPath>(&lit.value())
                        .map_err(|e| syn::Error::new(lit.span(), format!("bad default: {e}")))?;
                    info.default_fn = Some(path);
                }
                info.has_default = true;
            } else if meta.path.is_ident("rename") {
                let _: LitStr = meta.value()?.parse()?;
            } else if meta.path.is_ident("flatten") {
                // A flattened field is an ordinary optional field on the binary wire.
            } else if meta.input.peek(syn::Token![=]) {
                let _: Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let content;
                syn::parenthesized!(content in meta.input);
                let _: TokenStream2 = content.parse()?;
            }
            Ok(())
        })?;
    }
    Ok(info)
}

fn option_inner(ty: &Type) -> Option<Type> {
    let Type::Path(tp) = ty else {
        return None;
    };
    if tp.qself.is_some() {
        return None;
    }
    let last = tp.path.segments.last()?;
    if last.ident != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(ab) = &last.arguments else {
        return None;
    };
    if ab.args.len() != 1 {
        return None;
    }
    match &ab.args[0] {
        GenericArgument::Type(inner) => Some(inner.clone()),
        _ => None,
    }
}

fn build_field(
    index: usize,
    member: Member,
    ty: Type,
    attrs: &[Attribute],
) -> syn::Result<FieldInfo> {
    let info = parse_serde(attrs)?;
    let inner = option_inner(&ty);
    let optional = info.skip_serializing_if.is_some() || info.skip;
    let name = match &member {
        Member::Named(id) => id.to_string(),
        Member::Unnamed(i) => i.index.to_string(),
    };
    if optional && inner.is_none() && info.default_fn.is_none() && !info.has_default {
        return Err(syn::Error::new(
            ty.span(),
            "optional field needs Option<T>, #[serde(default)] or default = \"fn\"; the encoder cannot know what absent means",
        ));
    }
    let _ = index;
    Ok(FieldInfo {
        member,
        name,
        ty,
        optional,
        option_inner: inner,
        skip_fn: info.skip_serializing_if,
        default_fn: info.default_fn,
        children: field_is_children(attrs)?,
    })
}

fn named_fields(fields: &Fields) -> syn::Result<Vec<FieldInfo>> {
    match fields {
        Fields::Named(named) => {
            let mut out = Vec::new();
            for (i, f) in named.named.iter().enumerate() {
                let ident = f
                    .ident
                    .clone()
                    .ok_or_else(|| syn::Error::new(f.span(), "missing name"))?;
                out.push(build_field(
                    i,
                    Member::Named(ident),
                    f.ty.clone(),
                    &f.attrs,
                )?);
            }
            Ok(out)
        }
        Fields::Unit => Ok(Vec::new()),
        Fields::Unnamed(unnamed) => {
            let mut out = Vec::new();
            for (i, f) in unnamed.unnamed.iter().enumerate() {
                out.push(build_field(
                    i,
                    Member::Unnamed(syn::Index::from(i)),
                    f.ty.clone(),
                    &f.attrs,
                )?);
            }
            Ok(out)
        }
    }
}

fn bit_index(fields: &[FieldInfo]) -> Vec<(usize, usize)> {
    let mut bit = 0usize;
    let mut out = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        if f.optional {
            out.push((i, bit));
            bit += 1;
        }
    }
    out
}

fn optional_count(fields: &[FieldInfo]) -> usize {
    fields.iter().filter(|f| f.optional).count()
}

/// Emit the presence bitmap statements. `access(i, field)` yields an expression of type `&Field`.
fn gen_presence(
    fields: &[FieldInfo],
    access: impl Fn(usize, &FieldInfo) -> TokenStream2,
) -> TokenStream2 {
    let mut stmts = Vec::new();
    for (i, bit) in bit_index(fields) {
        let f = &fields[i];
        let expr = access(i, f);
        if f.option_inner.is_some() {
            stmts.push(quote! {
                if ::core::option::Option::is_some(#expr) {
                    __bits |= 1u64 << #bit;
                }
            });
        } else if let Some(pred) = &f.skip_fn {
            stmts.push(quote! {
                if !#pred(#expr) {
                    __bits |= 1u64 << #bit;
                }
            });
        }
    }
    quote! { #(#stmts)* }
}

/// Emit encoding of the field values in declaration order.
fn gen_encode_fields(
    fields: &[FieldInfo],
    access: impl Fn(usize, &FieldInfo) -> TokenStream2,
) -> TokenStream2 {
    let mut stmts = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let expr = access(i, f);
        if !f.optional {
            stmts.push(quote! { ::acc::Encode::encode(#expr, __w)?; });
        } else if f.option_inner.is_some() {
            stmts.push(quote! {
                if let ::core::option::Option::Some(__v) = #expr {
                    ::acc::Encode::encode(__v, __w)?;
                }
            });
        } else if let Some(pred) = &f.skip_fn {
            stmts.push(quote! {
                if !#pred(#expr) {
                    ::acc::Encode::encode(#expr, __w)?;
                }
            });
        }
    }
    quote! { #(#stmts)* }
}

/// Emit decoding of the field values in declaration order; `construct` receives the local
/// binding identifiers in field order and returns the constructed value expression.
fn gen_decode_fields(
    fields: &[FieldInfo],
    construct: impl Fn(&[TokenStream2]) -> TokenStream2,
) -> TokenStream2 {
    let bits = bit_index(fields);
    let bit_of =
        |fi: usize| -> Option<usize> { bits.iter().find(|(i, _)| *i == fi).map(|(_, b)| *b) };
    let mut locals = Vec::new();
    let mut stmts = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let local = format_ident!("__f{}", i);
        let ty = &f.ty;
        if let Some(bit) = bit_of(i) {
            if let Some(inner) = &f.option_inner {
                stmts.push(quote! {
                    let #local = if (__bits & (1u64 << #bit)) != 0 {
                        ::core::option::Option::Some(<#inner as ::acc::Decode>::decode(__r)?)
                    } else {
                        ::core::option::Option::None
                    };
                });
            } else {
                let default_expr = if let Some(df) = &f.default_fn {
                    quote! { #df() }
                } else {
                    quote! { ::core::default::Default::default() }
                };
                stmts.push(quote! {
                    let #local = if (__bits & (1u64 << #bit)) != 0 {
                        <#ty as ::acc::Decode>::decode(__r)?
                    } else {
                        #default_expr
                    };
                });
            }
        } else {
            stmts.push(quote! {
                let #local = <#ty as ::acc::Decode>::decode(__r)?;
            });
        }
        locals.push(quote! { #local });
    }
    let value = construct(&locals);
    quote! {
        #(#stmts)*
        Ok(#value)
    }
}

/// A field marked `#[acc(children)]` is the struct's children block (ADR-0020).
fn field_is_children(attrs: &[Attribute]) -> syn::Result<bool> {
    let mut children = false;
    for attr in attrs {
        if !attr.path().is_ident("acc") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("children") {
                children = true;
            }
            Ok(())
        })?;
    }
    Ok(children)
}

fn field_desc(f: &FieldInfo) -> TokenStream2 {
    let name = &f.name;
    let ty = &f.ty;
    let optional = f.optional;
    let child = match child_desc(ty) {
        Some(c) => quote! { ::core::option::Option::Some(#c) },
        None => quote! { ::core::option::Option::None },
    };
    quote! {
        ::acc::FieldDesc { name: #name, ty: stringify!(#ty), optional: #optional, child: #child }
    }
}

/// The nested descriptor for a field type when it names one of our own schema types.
///
/// Containers (`Option`, `Vec`, `Box`, arrays) are unwrapped to their element type; primitives,
/// strings and the foreign containers (`Map`, `HashMap`, `serde_json::Value`, `Number`) carry
/// no descriptor. Any other single-segment path is a type in this crate and its `desc` is
/// linked, which is how the vocabulary dump reaches nested types without a hand-kept list.
fn child_desc(ty: &Type) -> Option<TokenStream2> {
    match ty {
        Type::Reference(r) => child_desc(&r.elem),
        Type::Array(a) => child_desc(&a.elem),
        Type::Path(tp) if tp.qself.is_none() => {
            let last = tp.path.segments.last()?;
            let name = last.ident.to_string();
            match name.as_str() {
                "Option" | "Vec" | "Box" | "Map" => {
                    if let PathArguments::AngleBracketed(ab) = &last.arguments {
                        for a in &ab.args {
                            if let GenericArgument::Type(inner) = a {
                                return child_desc(inner);
                            }
                        }
                    }
                    None
                }
                "String" | "str" | "bool" | "u8" | "u16" | "u32" | "u64" | "usize" | "i8"
                | "i16" | "i32" | "i64" | "f32" | "f64" | "Value" | "HashMap" | "BTreeMap"
                | "Arc" | "Rc" | "Number" => None,
                _ => {
                    if last.arguments.is_empty() {
                        Some(quote! { <#ty as ::acc::Schema>::desc })
                    } else {
                        None
                    }
                }
            }
        }
        _ => None,
    }
}

fn struct_impl(ident: &syn::Ident, fields: &Fields) -> syn::Result<TokenStream2> {
    // Transparent newtype: `#[serde(transparent)]` tuple struct delegates to its single field.
    if let Fields::Unnamed(unnamed) = fields
        && unnamed.unnamed.len() == 1
    {
        let f = unnamed
            .unnamed
            .first()
            .ok_or_else(|| syn::Error::new(ident.span(), "missing field"))?;
        let ty = &f.ty;
        let child = match child_desc(ty) {
            Some(c) => quote! { ::core::option::Option::Some(#c) },
            None => quote! { ::core::option::Option::None },
        };
        return Ok(quote! {
            impl ::acc::Encode for #ident {
                fn encode(&self, w: &mut ::acc::Writer) -> ::core::result::Result<(), ::acc::Error> {
                    ::acc::Encode::encode(&self.0, w)
                }
            }
            impl ::acc::Decode for #ident {
                fn decode(r: &mut ::acc::Reader<'_>) -> ::core::result::Result<Self, ::acc::Error> {
                    ::core::result::Result::Ok(Self(<#ty as ::acc::Decode>::decode(r)?))
                }
            }
            impl ::acc::Schema for #ident {
                fn desc() -> &'static ::acc::TypeDesc {
                    static DESC: ::acc::TypeDesc = ::acc::TypeDesc {
                        name: stringify!(#ident),
                        is_enum: false,
                        children: false,
                        fields: &[
                            ::acc::FieldDesc {
                                name: "0",
                                ty: stringify!(#ty),
                                optional: false,
                                child: #child,
                            }
                        ],
                        variants: &[],
                    };
                    &DESC
                }
            }
        });
    }
    if matches!(fields, Fields::Unnamed(_)) {
        return Err(syn::Error::new(
            ident.span(),
            "acc wire derive: unnamed structs must have exactly one (transparent) field",
        ));
    }
    let fs = named_fields(fields)?;
    let m = optional_count(&fs);
    let presence = gen_presence(&fs, |_, f| {
        let member = &f.member;
        quote! { &self.#member }
    });
    let encode_fields = gen_encode_fields(&fs, |_, f| {
        let member = &f.member;
        quote! { &self.#member }
    });
    let construct = |locals: &[TokenStream2]| -> TokenStream2 {
        let inits: Vec<TokenStream2> = fs
            .iter()
            .zip(locals)
            .map(|(f, l)| {
                let member = &f.member;
                quote! { #member: #l }
            })
            .collect();
        quote! { Self { #(#inits),* } }
    };
    let decode_fields = gen_decode_fields(&fs, construct);
    let descs: Vec<TokenStream2> = fs.iter().map(field_desc).collect();
    let children_flag = fs.iter().any(|f| f.children);
    Ok(quote! {
        impl ::acc::Fields for #ident {
            const OPTIONALS: usize = #m;
            fn presence(&self) -> u64 {
                let mut __bits: u64 = 0;
                #presence
                __bits
            }
            fn encode_fields(&self, __w: &mut ::acc::Writer) -> ::core::result::Result<(), ::acc::Error> {
                #encode_fields
                ::core::result::Result::Ok(())
            }
            fn decode_fields(__r: &mut ::acc::Reader<'_>, __bits: u64) -> ::core::result::Result<Self, ::acc::Error> {
                #decode_fields
            }
        }
        impl ::acc::Encode for #ident {
            fn encode(&self, w: &mut ::acc::Writer) -> ::core::result::Result<(), ::acc::Error> {
                let __bits = <Self as ::acc::Fields>::presence(self);
                ::acc::write_bits(w, __bits, <Self as ::acc::Fields>::OPTIONALS);
                <Self as ::acc::Fields>::encode_fields(self, w)
            }
        }
        impl ::acc::Decode for #ident {
            fn decode(r: &mut ::acc::Reader<'_>) -> ::core::result::Result<Self, ::acc::Error> {
                let __bits = ::acc::read_bits(r, <Self as ::acc::Fields>::OPTIONALS)?;
                <Self as ::acc::Fields>::decode_fields(r, __bits)
            }
        }
        impl ::acc::Schema for #ident {
            fn desc() -> &'static ::acc::TypeDesc {
                static DESC: ::acc::TypeDesc = ::acc::TypeDesc {
                    name: stringify!(#ident),
                    is_enum: false,
                    children: #children_flag,
                    fields: &[ #(#descs),* ],
                    variants: &[],
                };
                &DESC
            }
        }
    })
}

fn is_packed(attrs: &[Attribute]) -> syn::Result<bool> {
    let mut packed = false;
    for attr in attrs {
        if !attr.path().is_ident("acc") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("packed") {
                packed = true;
            }
            Ok(())
        })?;
    }
    Ok(packed)
}

fn variant_name(v: &syn::Variant) -> String {
    v.ident.to_string()
}

fn enum_impl(ident: &syn::Ident, data: &syn::DataEnum, packed: bool) -> syn::Result<TokenStream2> {
    let n = data.variants.len();
    if n == 0 {
        return Err(syn::Error::new(ident.span(), "empty enum"));
    }
    if n > 255 {
        return Err(syn::Error::new(
            ident.span(),
            "enum has more than 255 variants",
        ));
    }
    if packed {
        return packed_enum_impl(ident, data);
    }
    let mut encode_arms = Vec::new();
    let mut decode_arms = Vec::new();
    let mut variant_descs = Vec::new();
    for (idx, v) in data.variants.iter().enumerate() {
        let vid = &v.ident;
        let idx_u8 = idx as u8;
        let vname = variant_name(v);
        match &v.fields {
            Fields::Unit => {
                encode_arms.push(quote! { Self::#vid => { __w.put_u8(#idx_u8); } });
                decode_arms.push(quote! { #idx_u8 => Ok(Self::#vid), });
                variant_descs.push(quote! {
                    ::acc::VariantDesc { name: #vname, fields: &[], payloads: &[] }
                });
            }
            Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                let f = unnamed
                    .unnamed
                    .first()
                    .ok_or_else(|| syn::Error::new(vid.span(), "missing field"))?;
                let ty = &f.ty;
                encode_arms.push(quote! {
                    Self::#vid(__inner) => {
                        __w.put_u8(#idx_u8);
                        ::acc::Encode::encode(__inner, __w)?;
                    }
                });
                decode_arms.push(quote! {
                    #idx_u8 => {
                        let __inner = <#ty as ::acc::Decode>::decode(__r)?;
                        Ok(Self::#vid(__inner))
                    }
                });
                let (fchild, payloads) = match child_desc(ty) {
                    Some(c) => (
                        quote! { ::core::option::Option::Some(#c) },
                        quote! { &[#c] },
                    ),
                    None => (quote! { ::core::option::Option::None }, quote! { &[] }),
                };
                let fdesc = quote! {
                    ::acc::FieldDesc {
                        name: "0",
                        ty: stringify!(#ty),
                        optional: false,
                        child: #fchild,
                    }
                };
                variant_descs.push(quote! {
                    ::acc::VariantDesc { name: #vname, fields: &[#fdesc], payloads: #payloads }
                });
            }
            Fields::Unnamed(unnamed) => {
                let nf = unnamed.unnamed.len();
                let binds: Vec<TokenStream2> = (0..nf)
                    .map(|i| {
                        let id = format_ident!("__t{}", i);
                        quote! { #id }
                    })
                    .collect();
                let tys: Vec<&Type> = unnamed.unnamed.iter().map(|f| &f.ty).collect();
                let enc: Vec<TokenStream2> = binds
                    .iter()
                    .map(|b| quote! { ::acc::Encode::encode(#b, __w)?; })
                    .collect();
                encode_arms.push(quote! {
                    Self::#vid(#(#binds),*) => {
                        __w.put_u8(#idx_u8);
                        #(#enc)*
                    }
                });
                let lets: Vec<TokenStream2> = tys
                    .iter()
                    .enumerate()
                    .map(|(i, ty)| {
                        let id = format_ident!("__f{}", i);
                        quote! { let #id = <#ty as ::acc::Decode>::decode(__r)?; }
                    })
                    .collect();
                let ids: Vec<TokenStream2> = (0..nf)
                    .map(|i| {
                        let id = format_ident!("__f{}", i);
                        quote! { #id }
                    })
                    .collect();
                decode_arms.push(quote! {
                    #idx_u8 => {
                        #(#lets)*
                        Ok(Self::#vid(#(#ids),*))
                    }
                });
                let mut fd: Vec<TokenStream2> = Vec::new();
                let mut payload_fns: Vec<TokenStream2> = Vec::new();
                for (i, ty) in tys.iter().enumerate() {
                    let nm = i.to_string();
                    let (child, payload) = match child_desc(ty) {
                        Some(c) => (quote! { ::core::option::Option::Some(#c) }, Some(c)),
                        None => (quote! { ::core::option::Option::None }, None),
                    };
                    if let Some(c) = payload {
                        payload_fns.push(quote! { #c });
                    }
                    fd.push(quote! {
                        ::acc::FieldDesc {
                            name: #nm,
                            ty: stringify!(#ty),
                            optional: false,
                            child: #child,
                        }
                    });
                }
                variant_descs.push(quote! {
                    ::acc::VariantDesc {
                        name: #vname,
                        fields: &[#(#fd),*],
                        payloads: &[#(#payload_fns),*],
                    }
                });
            }
            Fields::Named(_named) => {
                let fs = named_fields(&v.fields)?;
                let m = optional_count(&fs);
                let present: Vec<TokenStream2> = {
                    let preds = gen_presence(&fs, |_, f| {
                        let id = format_ident!("{}", f.name);
                        quote! { #id }
                    });
                    vec![
                        quote! {
                            let mut __bits: u64 = 0;
                            #preds
                        },
                        quote! {
                            ::acc::write_bits(__w, __bits, #m);
                        },
                    ]
                };
                let enc = gen_encode_fields(&fs, |_, f| {
                    let id = format_ident!("{}", f.name);
                    quote! { #id }
                });
                let idents: TokenStream2 = names_pat(&fs);
                let write_bits_stmt = &present[1];
                let bits_block = &present[0];
                encode_arms.push(quote! {
                    Self::#vid { #idents } => {
                        __w.put_u8(#idx_u8);
                        #bits_block
                        #write_bits_stmt
                        #enc
                    }
                });
                let construct = |locals: &[TokenStream2]| -> TokenStream2 {
                    let inits: Vec<TokenStream2> = fs
                        .iter()
                        .zip(locals)
                        .map(|(f, l)| {
                            let id = format_ident!("{}", f.name);
                            quote! { #id: #l }
                        })
                        .collect();
                    quote! { Self::#vid { #(#inits),* } }
                };
                let dec = gen_decode_fields(&fs, construct);
                let dec_for_arm = if m == 0 {
                    dec.clone()
                } else {
                    quote! {
                        let __bits = ::acc::read_bits(__r, #m)?;
                        #dec
                    }
                };
                decode_arms.push(quote! {
                    #idx_u8 => {
                        #dec_for_arm
                    }
                });
                let fd: Vec<TokenStream2> = fs.iter().map(field_desc).collect();
                variant_descs.push(quote! {
                    ::acc::VariantDesc { name: #vname, fields: &[#(#fd),*], payloads: &[] }
                });
            }
        }
    }
    Ok(quote! {
        impl ::acc::Encode for #ident {
            fn encode(&self, __w: &mut ::acc::Writer) -> ::core::result::Result<(), ::acc::Error> {
                match self {
                    #(#encode_arms)*
                }
                ::core::result::Result::Ok(())
            }
        }
        impl ::acc::Decode for #ident {
            fn decode(__r: &mut ::acc::Reader<'_>) -> ::core::result::Result<Self, ::acc::Error> {
                let __tag = __r.get_u8()?;
                match __tag {
                    #(#decode_arms)*
                    __other => ::core::result::Result::Err(::acc::Error::Variant(__other, stringify!(#ident))),
                }
            }
        }
        impl ::acc::Schema for #ident {
            fn desc() -> &'static ::acc::TypeDesc {
                static DESC: ::acc::TypeDesc = ::acc::TypeDesc {
                    name: stringify!(#ident),
                    is_enum: true,
                    children: false,
                    fields: &[],
                    variants: &[ #(#variant_descs),* ],
                };
                &DESC
            }
        }
    })
}

fn names_pat(fs: &[FieldInfo]) -> TokenStream2 {
    let ids: Vec<TokenStream2> = fs
        .iter()
        .map(|f| {
            let id = format_ident!("{}", f.name);
            match &f.member {
                Member::Named(_) => quote! { #id },
                Member::Unnamed(i) => {
                    let idx = i.index;
                    quote! { #idx: #id }
                }
            }
        })
        .collect();
    quote! { #(#ids),* }
}

fn packed_enum_impl(ident: &syn::Ident, data: &syn::DataEnum) -> syn::Result<TokenStream2> {
    let n = data.variants.len();
    let mut tag_bits = 1usize;
    while (1usize << tag_bits) < n {
        tag_bits += 1;
    }
    if tag_bits >= 8 {
        return Err(syn::Error::new(
            ident.span(),
            "packed enum needs fewer than 128 variants",
        ));
    }
    let spare = 8 - tag_bits;
    let mut enc_arms = Vec::new();
    let mut dec_arms = Vec::new();
    let mut variant_descs = Vec::new();
    for (idx, v) in data.variants.iter().enumerate() {
        let vid = &v.ident;
        let idx_u8 = idx as u8;
        let vname = variant_name(v);
        let Fields::Unnamed(unnamed) = &v.fields else {
            return Err(syn::Error::new(
                vid.span(),
                "packed enum variants must be newtype variants around a Fields struct",
            ));
        };
        if unnamed.unnamed.len() != 1 {
            return Err(syn::Error::new(
                vid.span(),
                "packed enum variants must be newtype variants around a Fields struct",
            ));
        }
        let f = unnamed
            .unnamed
            .first()
            .ok_or_else(|| syn::Error::new(vid.span(), "missing field"))?;
        let inner = &f.ty;
        enc_arms.push(quote! {
            Self::#vid(__inner) => {
                let __bits = <#inner as ::acc::Fields>::presence(__inner);
                let __m = <#inner as ::acc::Fields>::OPTIONALS;
                let __low = (__bits & ((1u64 << #spare) - 1)) as u8;
                __w.put_u8(#idx_u8 | (__low << #tag_bits));
                if __m > #spare {
                    ::acc::write_bits(__w, __bits >> #spare, __m - #spare);
                }
                <#inner as ::acc::Fields>::encode_fields(__inner, __w)?;
            }
        });
        dec_arms.push(quote! {
            #idx_u8 => {
                let __m = <#inner as ::acc::Fields>::OPTIONALS;
                let __rest = if __m > #spare {
                    ::acc::read_bits(__r, __m - #spare)?
                } else {
                    0u64
                };
                let __mask = if __m >= 64 { u64::MAX } else { (1u64 << __m) - 1 };
                let __bits = (__low | (__rest << #spare)) & __mask;
                let __payload = <#inner as ::acc::Fields>::decode_fields(__r, __bits)?;
                Ok(Self::#vid(__payload))
            }
        });
        let (fchild, payloads) = match child_desc(inner) {
            Some(c) => (
                quote! { ::core::option::Option::Some(#c) },
                quote! { &[#c] },
            ),
            None => (quote! { ::core::option::Option::None }, quote! { &[] }),
        };
        variant_descs.push(quote! {
            ::acc::VariantDesc {
                name: #vname,
                fields: &[::acc::FieldDesc {
                    name: "0",
                    ty: stringify!(#inner),
                    optional: false,
                    child: #fchild,
                }],
                payloads: #payloads,
            }
        });
    }
    let tag_mask = ((1u16 << tag_bits) - 1) as u8;
    Ok(quote! {
        impl ::acc::Encode for #ident {
            fn encode(&self, __w: &mut ::acc::Writer) -> ::core::result::Result<(), ::acc::Error> {
                match self {
                    #(#enc_arms)*
                }
                ::core::result::Result::Ok(())
            }
        }
        impl ::acc::Decode for #ident {
            fn decode(__r: &mut ::acc::Reader<'_>) -> ::core::result::Result<Self, ::acc::Error> {
                let __head = __r.get_u8()?;
                let __tag = __head & #tag_mask;
                let __low = (__head >> #tag_bits) as u64;
                match __tag {
                    #(#dec_arms)*
                    __other => ::core::result::Result::Err(::acc::Error::Variant(__other, stringify!(#ident))),
                }
            }
        }
        impl ::acc::Schema for #ident {
            fn desc() -> &'static ::acc::TypeDesc {
                static DESC: ::acc::TypeDesc = ::acc::TypeDesc {
                    name: stringify!(#ident),
                    is_enum: true,
                    children: false,
                    fields: &[],
                    variants: &[ #(#variant_descs),* ],
                };
                &DESC
            }
        }
    })
}

pub fn derive_wire(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let ident = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            ident.span(),
            "acc wire derive does not support generic types; write the impls by hand",
        ));
    }
    match &input.data {
        Data::Struct(data) => struct_impl(ident, &data.fields),
        Data::Enum(data) => {
            let packed = is_packed(&input.attrs)?;
            enum_impl(ident, data, packed)
        }
        Data::Union(_) => Err(syn::Error::new(
            ident.span(),
            "acc wire derive supports structs and enums only",
        )),
    }
}
