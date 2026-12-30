use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, PathArguments, Type};

struct TypedField {
    member: syn::Member,
    name: String,
    cell_ty: Type,
    optional: bool,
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

fn collect_fields(fields: &Fields) -> syn::Result<Vec<TypedField>> {
    let Fields::Named(named) = fields else {
        return Err(syn::Error::new(
            fields.span(),
            "AccTyped supports named structs only",
        ));
    };
    let mut out = Vec::new();
    for f in &named.named {
        let ident = f
            .ident
            .clone()
            .ok_or_else(|| syn::Error::new(f.span(), "missing field name"))?;
        let name = ident.to_string();
        let inner = option_inner(&f.ty);
        let optional = inner.is_some();
        let cell_ty = inner.unwrap_or_else(|| f.ty.clone());
        out.push(TypedField {
            member: syn::Member::Named(ident),
            name,
            cell_ty,
            optional,
        });
    }
    Ok(out)
}

pub fn derive_typed(input: &DeriveInput) -> syn::Result<TokenStream2> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            input.generics.span(),
            "AccTyped does not support generic types yet",
        ));
    }
    let ident = &input.ident;
    if let Data::Enum(data) = &input.data {
        return derive_enum(input, data);
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "AccTyped supports structs and enums only",
        ));
    };
    let mut open = false;
    for attr in &input.attrs {
        if !attr.path().is_ident("acc") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("open") {
                open = true;
                Ok(())
            } else {
                Err(meta.error(
                    "AccTyped takes only `#[acc(open)]`; encoding options go through `Options` (encode_typed_bytes_with / decode_typed_bytes_with, or Options::FIXED)",
                ))
            }
        })?;
    }
    let fields = collect_fields(&data.fields)?;
    let optional_count = fields.iter().filter(|f| f.optional).count();
    if optional_count > 64 {
        return Err(syn::Error::new(
            data.fields.span(),
            "AccTyped supports at most 64 optional fields",
        ));
    }

    let spec_fields: Vec<TokenStream2> = fields
        .iter()
        .map(|f| {
            let name = &f.name;
            let ty = &f.cell_ty;
            let optional = f.optional;
            quote! {
                ::acc::Field {
                    name: ::std::string::String::from(#name),
                    ty: <#ty as ::acc::TypedCell>::typed_spec(__opts),
                    optional: #optional,
                }
            }
        })
        .collect();

    let optional_present: Vec<TokenStream2> = fields
        .iter()
        .filter(|f| f.optional)
        .map(|f| {
            let member = &f.member;
            quote! {
                if self.#member.is_some() {
                    __has_optional_present = true;
                }
            }
        })
        .collect();

    let flexible_terms: Vec<TokenStream2> = fields
        .iter()
        .map(|f| {
            let ty = &f.cell_ty;
            quote! { || <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() }
        })
        .collect();

    let has_variable: Vec<TokenStream2> = fields
        .iter()
        .map(|f| {
            let member = &f.member;
            let ty = &f.cell_ty;
            if f.optional {
                quote! {
                    if self.#member.is_some() {
                        __has_variable |= <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none();
                    }
                }
            } else {
                quote! {
                    __has_variable |= <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none();
                }
            }
        })
        .collect();

    let required_fixed: Vec<TokenStream2> = fields
        .iter()
        .filter(|f| !f.optional)
        .map(|f| {
            let member = &f.member;
            let ty = &f.cell_ty;
            quote! {
                if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some() {
                    <#ty as ::acc::TypedCell>::encode_typed_cell(
                        &self.#member,
                        __w,
                        __opts,
                        __depth + 1,
                    )?;
                }
            }
        })
        .collect();

    let optional_bits: Vec<TokenStream2> = fields
        .iter()
        .filter(|f| f.optional)
        .enumerate()
        .map(|(bit, f)| {
            let member = &f.member;
            let bit = bit as u64;
            quote! {
                if self.#member.is_some() {
                    __bits |= 1u64 << #bit;
                }
            }
        })
        .collect();

    let optional_fixed: Vec<TokenStream2> = fields
        .iter()
        .filter(|f| f.optional)
        .map(|f| {
            let member = &f.member;
            let ty = &f.cell_ty;
            quote! {
                if let ::core::option::Option::Some(__v) = &self.#member {
                    if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some() {
                        <#ty as ::acc::TypedCell>::encode_typed_cell(
                            __v,
                            __w,
                            __opts,
                            __depth + 1,
                        )?;
                    }
                }
            }
        })
        .collect();

    let encode_variable: Vec<TokenStream2> = fields
        .iter()
        .map(|f| {
            let member = &f.member;
            let ty = &f.cell_ty;
            if f.optional {
                quote! {
                    if let ::core::option::Option::Some(__v) = &self.#member {
                        if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                            <#ty as ::acc::TypedCell>::encode_typed_cell(
                                __v,
                                __w,
                                __opts,
                                __depth + 1,
                            )?;
                        }
                    }
                }
            } else {
                quote! {
                    if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                        <#ty as ::acc::TypedCell>::encode_typed_cell(
                            &self.#member,
                            __w,
                            __opts,
                            __depth + 1,
                        )?;
                    }
                }
            }
        })
        .collect();

    let locals: Vec<TokenStream2> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let local = format_ident!("__f{}", i);
            let ty = &f.cell_ty;
            quote! {
                let mut #local: ::core::option::Option<#ty> = ::core::option::Option::None;
            }
        })
        .collect();

    let decode_required_fixed: Vec<TokenStream2> = fields
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.optional)
        .map(|(i, f)| {
            let local = format_ident!("__f{}", i);
            let ty = &f.cell_ty;
            quote! {
                if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some() {
                    #local = ::core::option::Option::Some(
                        <#ty as ::acc::TypedCell>::decode_typed_cell(
                            __r,
                            __opts,
                            __depth + 1,
                        )?,
                    );
                }
            }
        })
        .collect();

    let decode_optional_fixed: Vec<TokenStream2> = fields
        .iter()
        .enumerate()
        .filter(|(_, f)| f.optional)
        .scan(0u64, |bit, (i, f)| {
            let current = *bit;
            *bit += 1;
            Some((current, i, f))
        })
        .map(|(bit, i, f)| {
            let local = format_ident!("__f{}", i);
            let ty = &f.cell_ty;
            quote! {
                if (__present_bits & (1u64 << #bit)) != 0
                    && <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some()
                {
                    #local = ::core::option::Option::Some(
                        <#ty as ::acc::TypedCell>::decode_typed_cell(
                            __r,
                            __opts,
                            __depth + 1,
                        )?,
                    );
                }
            }
        })
        .collect();

    let decode_variable: Vec<TokenStream2> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let local = format_ident!("__f{}", i);
            let ty = &f.cell_ty;
            if f.optional {
                let bit = fields.iter().take(i).filter(|x| x.optional).count() as u64;
                quote! {
                    if (__present_bits & (1u64 << #bit)) != 0
                        && <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none()
                    {
                        __expected_variable = true;
                        #local = ::core::option::Option::Some(
                            <#ty as ::acc::TypedCell>::decode_typed_cell(
                                __r,
                                __opts,
                                __depth + 1,
                            )?,
                        );
                    }
                }
            } else {
                quote! {
                    if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                        __expected_variable = true;
                        #local = ::core::option::Option::Some(
                            <#ty as ::acc::TypedCell>::decode_typed_cell(
                                __r,
                                __opts,
                                __depth + 1,
                            )?,
                        );
                    }
                }
            }
        })
        .collect();

    let construct_fields: Vec<TokenStream2> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let member = &f.member;
            let local = format_ident!("__f{}", i);
            let name = &f.name;
            if f.optional {
                quote! { #member: #local }
            } else {
                quote! {
                    #member: match #local {
                        ::core::option::Option::Some(__v) => __v,
                        ::core::option::Option::None => {
                            return ::core::result::Result::Err(
                                ::acc::Error::Value(
                                    ::std::format!("missing field {:?}", #name)
                                )
                            );
                        }
                    }
                }
            }
        })
        .collect();

    let field_names: Vec<&String> = fields.iter().map(|f| &f.name).collect();
    let spec_open = if open {
        quote! { true }
    } else {
        quote! { false }
    };
    let flexible_expr = if open {
        quote! { true }
    } else {
        quote! { #optional_count > 0 #(#flexible_terms)* }
    };
    let encode_open_prelude = if open {
        quote! {
            let __declared_names: &[&str] = &[#(#field_names),*];
            let __open_pairs: &[(::std::string::String, ::acc::Value)] = match __extras {
                ::acc::Value::Map(__pairs) => __pairs.as_slice(),
                ::acc::Value::Null => &[],
                _ => {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        "root variant segment must be a variant map or null"
                            .to_string(),
                    ));
                }
            };
            for (__i, (__k, _)) in __open_pairs.iter().enumerate() {
                if __declared_names.contains(&__k.as_str()) {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!("duplicate field {:?}", __k),
                    ));
                }
                if __open_pairs[..__i].iter().any(|(__pk, _)| __pk == __k) {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!("duplicate map key {:?}", __k),
                    ));
                }
            }
            let __open_present = !__open_pairs.is_empty();
        }
    } else {
        quote! {}
    };
    let encode_flags_bit = if open {
        quote! { | ((__open_present as u8) << 2) }
    } else {
        quote! {}
    };
    let encode_open_segment = if open {
        quote! {
            if __open_present {
                <::acc::Value as ::acc::TypedCell>::encode_typed_cell(
                    __extras,
                    __w,
                    __opts,
                    __depth + 1,
                )?;
            }
        }
    } else {
        quote! {}
    };
    let decode_open_init = if open {
        quote! {
            let mut __extras = ::acc::Value::Map(::std::vec::Vec::new());
        }
    } else {
        quote! {}
    };
    let decode_bit2 = if open {
        quote! {
            if __bit2 {
                let __segment = <::acc::Value as ::acc::TypedCell>::decode_typed_cell(
                    __r,
                    __opts,
                    __depth + 1,
                )?;
                let __declared_names: &[&str] = &[#(#field_names),*];
                match __segment {
                    ::acc::Value::Null => {}
                    ::acc::Value::Map(__pairs) => {
                        for (__i, (__k, _)) in __pairs.iter().enumerate() {
                            if __declared_names.contains(&__k.as_str()) {
                                return ::core::result::Result::Err(::acc::Error::Value(
                                    ::std::format!("duplicate field {:?}", __k),
                                ));
                            }
                            if __pairs[..__i].iter().any(|(__pk, _)| __pk == __k) {
                                return ::core::result::Result::Err(::acc::Error::Value(
                                    ::std::format!("duplicate map key {:?}", __k),
                                ));
                            }
                        }
                        __extras = ::acc::Value::Map(__pairs);
                    }
                    _ => {
                        return ::core::result::Result::Err(::acc::Error::Value(
                            "root variant segment must be a variant map or null"
                                .to_string(),
                        ));
                    }
                }
            }
        }
    } else {
        quote! {
            if __bit2 {
                return ::core::result::Result::Err(::acc::Error::Value(
                    "document: root variant segment present but the schema has no open half"
                        .into(),
                ));
            }
        }
    };
    let decode_return = if open {
        quote! {
            ::core::result::Result::Ok((
                Self { #(#construct_fields),* },
                __extras,
            ))
        }
    } else {
        quote! {
            ::core::result::Result::Ok(Self {
                #(#construct_fields),*
            })
        }
    };
    let encode_body = quote! {
        if __depth > ::acc::MAX_DEPTH {
            return ::core::result::Result::Err(::acc::Error::Value(
                ::std::format!(
                    "document: nesting exceeds {}",
                    ::acc::MAX_DEPTH
                )
            ));
        }
        #encode_open_prelude
        let mut __has_optional_present = false;
        #(#optional_present)*
        let __flexible = #flexible_expr;
        let mut __has_variable = false;
        #(#has_variable)*
        #(#required_fixed)*
        if __flexible {
            let __flags = (__has_optional_present as u8)
                | ((__has_variable as u8) << 1)
                #encode_flags_bit;
            __w.put_u8(__flags);
            if __has_optional_present {
                let mut __bits: u64 = 0;
                #(#optional_bits)*
                ::acc::write_bits(__w, __bits, #optional_count);
            }
            #(#optional_fixed)*
            #encode_open_segment
            #(#encode_variable)*
        }
        ::core::result::Result::Ok(())
    };
    let decode_body = quote! {
        if __depth > ::acc::MAX_DEPTH {
            return ::core::result::Result::Err(::acc::Error::Value(
                ::std::format!(
                    "document: nesting exceeds {}",
                    ::acc::MAX_DEPTH
                )
            ));
        }
        let __optional_count: usize = #optional_count;
        let __flexible = #flexible_expr;
        #decode_open_init
        #(#locals)*
        #(#decode_required_fixed)*
        let mut __present_bits: u64 = 0;
        if __flexible {
            let __flags = __r.get_u8()?;
            if __flags & 0b1111_1000 != 0 {
                return ::core::result::Result::Err(::acc::Error::Value(
                    ::std::format!(
                        "document: flags byte has reserved bits set ({__flags:#04x})"
                    )
                ));
            }
            let __bit0 = (__flags & 0b0000_0001) != 0;
            let __bit1 = (__flags & 0b0000_0010) != 0;
            let __bit2 = (__flags & 0b0000_0100) != 0;
            if __bit0 {
                if __optional_count == 0 {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        "document: flags bit 0 set but the schema has no optional fields"
                            .into(),
                    ));
                }
                let __bits = ::acc::read_bits(__r, __optional_count)?;
                if __optional_count < 64 && (__bits >> __optional_count) != 0 {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        "document: presence bitmap has bits set above the optional field count"
                            .into(),
                    ));
                }
                __present_bits = __bits;
            }
            #(#decode_optional_fixed)*
            #decode_bit2
            let mut __expected_variable = false;
            #(#decode_variable)*
            if __bit1 != __expected_variable {
                return ::core::result::Result::Err(::acc::Error::Value(
                    "document: flags bit 1 disagrees with the present variable fields"
                        .into(),
                ));
            }
        }
        #decode_return
    };
    let impls = if open {
        quote! {
            impl ::acc::TypedOpenDocument for #ident {
                fn typed_spec(__opts: &::acc::Options) -> ::acc::Spec {
                    ::acc::Spec::Struct {
                        fields: ::std::vec![ #(#spec_fields),* ],
                        open: #spec_open,
                        children: None,
                    }
                }

                fn encode_typed_open_document(
                    &self,
                    __extras: &::acc::Value,
                    __w: &mut ::acc::Writer,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<(), ::acc::Error> {
                    #encode_body
                }

                fn decode_typed_open_document(
                    __r: &mut ::acc::Reader<'_>,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<(Self, ::acc::Value), ::acc::Error> {
                    #decode_body
                }
            }
        }
    } else {
        quote! {
            impl ::acc::TypedDocument for #ident {
                fn typed_spec(__opts: &::acc::Options) -> ::acc::Spec {
                    ::acc::Spec::Struct {
                        fields: ::std::vec![ #(#spec_fields),* ],
                        open: #spec_open,
                        children: None,
                    }
                }

                fn encode_typed_document(
                    &self,
                    __w: &mut ::acc::Writer,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<(), ::acc::Error> {
                    #encode_body
                }

                fn decode_typed_document(
                    __r: &mut ::acc::Reader<'_>,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<Self, ::acc::Error> {
                    #decode_body
                }
            }

            impl ::acc::TypedCell for #ident {
                fn fixed_width(_opts: &::acc::Options) -> ::core::option::Option<usize> {
                    ::core::option::Option::None
                }
                fn typed_spec(__opts: &::acc::Options) -> ::acc::Spec {
                    <Self as ::acc::TypedDocument>::typed_spec(__opts)
                }
                fn encode_typed_cell(
                    &self,
                    __w: &mut ::acc::Writer,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<(), ::acc::Error> {
                    ::acc::encode_typed_document_cell_with(self, __w, __opts, __depth)
                }
                fn decode_typed_cell(
                    __r: &mut ::acc::Reader<'_>,
                    __opts: &::acc::Options,
                    __depth: usize,
                ) -> ::core::result::Result<Self, ::acc::Error> {
                    ::acc::decode_typed_document_cell_with(__r, __opts, __depth)
                }
            }
        }
    };
    Ok(impls)
}

struct EnumField {
    name: String,
    ty: Type,
    access: TokenStream2,
}

fn option_field_error(ty: &Type) -> syn::Result<()> {
    if option_inner(ty).is_some() {
        return Err(syn::Error::new(
            ty.span(),
            "AccTyped enum variant fields cannot be Option<T>; wrap the enum field instead",
        ));
    }
    Ok(())
}

fn derive_enum(input: &DeriveInput, data: &syn::DataEnum) -> syn::Result<TokenStream2> {
    for attr in &input.attrs {
        if !attr.path().is_ident("acc") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("open") {
                Err(meta.error("AccTyped does not support #[acc(open)] on enums"))
            } else {
                Err(meta.error(
                    "AccTyped takes only `#[acc(open)]`; encoding options go through `Options` (encode_typed_bytes_with / decode_typed_bytes_with, or Options::FIXED)",
                ))
            }
        })?;
    }
    if data.variants.is_empty() {
        return Err(syn::Error::new(
            input.span(),
            "AccTyped does not support an enum with no variants",
        ));
    }
    if data.variants.len() > 65536 {
        return Err(syn::Error::new(
            input.span(),
            "AccTyped supports at most 65536 enum variants",
        ));
    }
    let ident = &input.ident;
    let variant_count = data.variants.len();
    let mut spec_variants: Vec<TokenStream2> = Vec::new();
    let mut encode_arms: Vec<TokenStream2> = Vec::new();
    let mut decode_arms: Vec<TokenStream2> = Vec::new();
    for (index, variant) in data.variants.iter().enumerate() {
        let vid = &variant.ident;
        let vname = vid.to_string();
        let index_lit = index;
        match &variant.fields {
            Fields::Unit => {
                spec_variants.push(quote! {
                    ::acc::EnumVariant {
                        name: ::std::string::String::from(#vname),
                        ty: ::acc::Spec::Null,
                    }
                });
                encode_arms.push(quote! {
                    Self::#vid => {
                        ::acc::write_enum_tag(__w, #index_lit, #variant_count)?;
                    }
                });
                decode_arms.push(quote! {
                    #index_lit => ::core::result::Result::Ok(Self::#vid),
                });
            }
            Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                let ty = &unnamed.unnamed[0].ty;
                option_field_error(ty)?;
                spec_variants.push(quote! {
                    ::acc::EnumVariant {
                        name: ::std::string::String::from(#vname),
                        ty: <#ty as ::acc::TypedCell>::typed_spec(__opts),
                    }
                });
                encode_arms.push(quote! {
                    Self::#vid(__inner) => {
                        ::acc::write_enum_tag(__w, #index_lit, #variant_count)?;
                        <#ty as ::acc::TypedCell>::encode_typed_cell(
                            __inner,
                            __w,
                            __opts,
                            __depth + 1,
                        )?;
                    }
                });
                decode_arms.push(quote! {
                    #index_lit => {
                        let __inner = <#ty as ::acc::TypedCell>::decode_typed_cell(
                            __r,
                            __opts,
                            __depth + 1,
                        )?;
                        ::core::result::Result::Ok(Self::#vid(__inner))
                    }
                });
            }
            Fields::Unnamed(unnamed) => {
                let mut fields = Vec::new();
                let mut pattern = Vec::new();
                let mut construct = Vec::new();
                for (i, f) in unnamed.unnamed.iter().enumerate() {
                    option_field_error(&f.ty)?;
                    let name = format!("f{i}");
                    let local = format_ident!("__f{}", i);
                    fields.push(EnumField {
                        name: name.clone(),
                        ty: f.ty.clone(),
                        access: quote! { #local },
                    });
                    pattern.push(quote! { #local });
                    construct.push(quote! { #local });
                }
                let EnumPayloadCode {
                    spec: payload_spec,
                    encode: payload_encode,
                    decode: payload_decode,
                } = enum_fields_code(&fields, &pattern, &construct, true)?;
                spec_variants.push(quote! {
                    ::acc::EnumVariant {
                        name: ::std::string::String::from(#vname),
                        ty: #payload_spec,
                    }
                });
                encode_arms.push(quote! {
                    Self::#vid(#(#pattern),*) => {
                        ::acc::write_enum_tag(__w, #index_lit, #variant_count)?;
                        #payload_encode
                    }
                });
                decode_arms.push(quote! {
                    #index_lit => {
                        #payload_decode
                        ::core::result::Result::Ok(Self::#vid(#(#construct),*))
                    }
                });
            }
            Fields::Named(named) => {
                let mut fields = Vec::new();
                let mut names = Vec::new();
                for f in &named.named {
                    let field_ident = f
                        .ident
                        .clone()
                        .ok_or_else(|| syn::Error::new(f.span(), "missing field name"))?;
                    option_field_error(&f.ty)?;
                    let name = field_ident.to_string();
                    fields.push(EnumField {
                        name,
                        ty: f.ty.clone(),
                        access: quote! { #field_ident },
                    });
                    names.push(field_ident);
                }
                let pattern: Vec<TokenStream2> = names.iter().map(|n| quote! { #n }).collect();
                let locals: Vec<TokenStream2> = (0..fields.len())
                    .map(|i| {
                        let local = format_ident!("__v{}", i);
                        quote! { #local }
                    })
                    .collect();
                let EnumPayloadCode {
                    spec: payload_spec,
                    encode: payload_encode,
                    decode: payload_decode,
                } = enum_fields_code(&fields, &pattern, &locals, false)?;
                spec_variants.push(quote! {
                    ::acc::EnumVariant {
                        name: ::std::string::String::from(#vname),
                        ty: #payload_spec,
                    }
                });
                encode_arms.push(quote! {
                    Self::#vid { #(#names),* } => {
                        ::acc::write_enum_tag(__w, #index_lit, #variant_count)?;
                        #payload_encode
                    }
                });
                let construct_named: Vec<TokenStream2> = names
                    .iter()
                    .zip(locals.iter())
                    .map(|(n, local)| quote! { #n: #local })
                    .collect();
                decode_arms.push(quote! {
                    #index_lit => {
                        #payload_decode
                        ::core::result::Result::Ok(Self::#vid { #(#construct_named),* })
                    }
                });
            }
        }
    }
    let typed_spec = quote! {
        ::acc::Spec::Enum {
            variants: ::std::vec![ #(#spec_variants),* ],
        }
    };
    Ok(quote! {
        impl ::acc::TypedCell for #ident {
            fn fixed_width(_opts: &::acc::Options) -> ::core::option::Option<usize> {
                ::core::option::Option::None
            }

            fn typed_spec(__opts: &::acc::Options) -> ::acc::Spec {
                #typed_spec
            }

            fn encode_typed_cell(
                &self,
                __w: &mut ::acc::Writer,
                __opts: &::acc::Options,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                if __depth > ::acc::MAX_DEPTH {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!("document: nesting exceeds {}", ::acc::MAX_DEPTH),
                    ));
                }
                match self {
                    #(#encode_arms)*
                }
                ::core::result::Result::Ok(())
            }

            fn decode_typed_cell(
                __r: &mut ::acc::Reader<'_>,
                __opts: &::acc::Options,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                if __depth > ::acc::MAX_DEPTH {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!("document: nesting exceeds {}", ::acc::MAX_DEPTH),
                    ));
                }
                let __tag = ::acc::read_enum_tag(__r, #variant_count)?;
                match __tag {
                    #(#decode_arms)*
                    _ => ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!("enum: unexpected variant tag {__tag}"),
                    )),
                }
            }
        }

        impl ::acc::TypedDocument for #ident {
            fn typed_spec(__opts: &::acc::Options) -> ::acc::Spec {
                <Self as ::acc::TypedCell>::typed_spec(__opts)
            }

            fn encode_typed_document(
                &self,
                __w: &mut ::acc::Writer,
                __opts: &::acc::Options,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                <Self as ::acc::TypedCell>::encode_typed_cell(self, __w, __opts, __depth)
            }

            fn decode_typed_document(
                __r: &mut ::acc::Reader<'_>,
                __opts: &::acc::Options,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                <Self as ::acc::TypedCell>::decode_typed_cell(__r, __opts, __depth)
            }
        }
    })
}

struct EnumPayloadCode {
    spec: TokenStream2,
    encode: TokenStream2,
    decode: TokenStream2,
}

fn enum_fields_code(
    fields: &[EnumField],
    pattern: &[TokenStream2],
    locals: &[TokenStream2],
    tuple_pattern: bool,
) -> syn::Result<EnumPayloadCode> {
    let _ = tuple_pattern;
    let mut spec_fields: Vec<TokenStream2> = Vec::new();
    let mut encode_fixed: Vec<TokenStream2> = Vec::new();
    let mut encode_variable: Vec<TokenStream2> = Vec::new();
    let mut has_variable_terms: Vec<TokenStream2> = Vec::new();
    let mut decode_fixed: Vec<TokenStream2> = Vec::new();
    let mut decode_variable: Vec<TokenStream2> = Vec::new();
    let mut local_decls: Vec<TokenStream2> = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let name = &field.name;
        let ty = &field.ty;
        let access = &field.access;
        spec_fields.push(quote! {
            ::acc::Field {
                name: ::std::string::String::from(#name),
                ty: <#ty as ::acc::TypedCell>::typed_spec(__opts),
                optional: false,
            }
        });
        encode_fixed.push(quote! {
            if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some() {
                <#ty as ::acc::TypedCell>::encode_typed_cell(
                    #access,
                    __w,
                    __opts,
                    __depth + 1,
                )?;
            }
        });
        encode_variable.push(quote! {
            if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                <#ty as ::acc::TypedCell>::encode_typed_cell(
                    #access,
                    __w,
                    __opts,
                    __depth + 1,
                )?;
            }
        });
        has_variable_terms.push(quote! {
            if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                __flexible = true;
            }
        });
        let local = &locals[i];
        local_decls.push(quote! {
            let mut #local: ::core::option::Option<#ty> = ::core::option::Option::None;
        });
        decode_fixed.push(quote! {
            if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_some() {
                #local = ::core::option::Option::Some(
                    <#ty as ::acc::TypedCell>::decode_typed_cell(
                        &mut __pr,
                        __opts,
                        __depth + 1,
                    )?,
                );
            }
        });
        decode_variable.push(quote! {
            if <#ty as ::acc::TypedCell>::fixed_width(__opts).is_none() {
                #local = ::core::option::Option::Some(
                    <#ty as ::acc::TypedCell>::decode_typed_cell(
                        &mut __pr,
                        __opts,
                        __depth + 1,
                    )?,
                );
            }
        });
    }
    let spec = quote! {
        ::acc::Spec::Struct {
            fields: ::std::vec![ #(#spec_fields),* ],
            open: false,
            children: None,
        }
    };
    let encode = quote! {
        let __payload_pos = __w.reserve_payload_len();
        let mut __flexible = false;
        #(#has_variable_terms)*
        #(#encode_fixed)*
        if __flexible {
            __w.put_u8(0b0000_0010);
            #(#encode_variable)*
        }
        __w.finish_payload_len(__payload_pos)?;
    };
    let decode = quote! {
        let __payload_len = __r.get_usize()?;
        let __payload = __r.get_slice(__payload_len)?;
        let mut __pr = ::acc::Reader::new(__payload);
        #(#local_decls)*
        #(#decode_fixed)*
        let mut __flexible = false;
        {
            #(#has_variable_terms)*
        }
        if __flexible {
            let __flags = __pr.get_u8()?;
            if __flags != 0b0000_0010 {
                return ::core::result::Result::Err(::acc::Error::Value(
                    ::std::format!("document: unexpected flags byte {__flags:#04x}"),
                ));
            }
            #(#decode_variable)*
        }
        __pr.finish()?;
        #(
            let #locals = match #locals {
                ::core::option::Option::Some(__v) => __v,
                ::core::option::Option::None => {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        "missing field".to_string(),
                    ));
                }
            };
        )*
    };
    let _ = pattern;
    Ok(EnumPayloadCode {
        spec,
        encode,
        decode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_str;

    #[test]
    fn profile_attribute_is_refused_with_options_hint() {
        let input: DeriveInput =
            parse_str("#[acc(profile = \"fixed\")] struct Row { a: u32 }").unwrap();
        let err = derive_typed(&input).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Options"), "{msg}");
    }
}
