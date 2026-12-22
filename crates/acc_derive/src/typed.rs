use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, LitStr, PathArguments, Token, Type};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileInts {
    Fixed,
    Vint,
}

struct ProfileDef {
    name: String,
    ints: ProfileInts,
}

impl Parse for ProfileDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut name: Option<String> = None;
        let mut ints: Option<ProfileInts> = None;
        while !input.is_empty() {
            let key: syn::Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let value: LitStr = input.parse()?;
            match key.to_string().as_str() {
                "profile" => {
                    let raw = value.value();
                    syn::parse_str::<syn::Ident>(&raw).map_err(|_| {
                        syn::Error::new(value.span(), "profile name must be a Rust identifier")
                    })?;
                    name = Some(raw);
                }
                "ints" => {
                    let mode = match value.value().as_str() {
                        "fixed" => ProfileInts::Fixed,
                        "vint" => ProfileInts::Vint,
                        other => {
                            return Err(syn::Error::new(
                                value.span(),
                                format!("unknown ints mode `{other}` (expected `fixed` or `vint`)"),
                            ));
                        }
                    };
                    ints = Some(mode);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown AccTyped attribute `{other}`"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            } else if !input.is_empty() {
                return Err(input.error("expected `,`"));
            }
        }
        let name =
            name.ok_or_else(|| input.error("profile attribute needs `profile = \"name\"`"))?;
        let ints =
            ints.ok_or_else(|| input.error("profile attribute needs `ints = \"fixed\"|\"vint\"`"))?;
        Ok(ProfileDef { name, ints })
    }
}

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
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "AccTyped supports structs only",
        ));
    };
    let ident = &input.ident;
    let mut profiles: Vec<ProfileDef> = Vec::new();
    for attr in &input.attrs {
        if attr.path().is_ident("acc") {
            let profile: ProfileDef = attr.parse_args()?;
            if profiles.iter().any(|p| p.name == profile.name) {
                return Err(syn::Error::new(
                    attr.span(),
                    format!("duplicate AccTyped profile `{}`", profile.name),
                ));
            }
            profiles.push(profile);
        }
    }
    let fields = collect_fields(&data.fields)?;
    let optional_count = fields.iter().filter(|f| f.optional).count();
    if optional_count > 64 {
        return Err(syn::Error::new(
            data.fields.span(),
            "AccTyped supports at most 64 optional fields",
        ));
    }
    let profile_methods: Vec<TokenStream2> = profiles
        .iter()
        .map(|p| {
            let encode = format_ident!("encode_{}", p.name);
            let decode = format_ident!("decode_{}", p.name);
            let spec = format_ident!("typed_spec_{}", p.name);
            let marker = match p.ints {
                ProfileInts::Fixed => quote! { ::acc::FixedProfile },
                ProfileInts::Vint => quote! { ::acc::VintProfile },
            };
            quote! {
                pub fn #encode(&self) -> ::core::result::Result<::std::vec::Vec<u8>, ::acc::Error> {
                    ::acc::encode_typed_bytes_as::<Self, #marker>(self)
                }
                pub fn #decode(bytes: &[u8]) -> ::core::result::Result<Self, ::acc::Error> {
                    ::acc::decode_typed_bytes_as::<Self, #marker>(bytes)
                }
                pub fn #spec() -> ::acc::Spec {
                    <Self as ::acc::TypedDocumentFor<#marker>>::typed_spec()
                }
            }
        })
        .collect();

    let spec_fields: Vec<TokenStream2> = fields
        .iter()
        .map(|f| {
            let name = &f.name;
            let ty = &f.cell_ty;
            let optional = f.optional;
            quote! {
                ::acc::Field {
                    name: ::std::string::String::from(#name),
                    ty: <#ty as ::acc::TypedCellFor<__P>>::typed_spec(),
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
            quote! { || <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none() }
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
                        __has_variable |= <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none();
                    }
                }
            } else {
                quote! {
                    __has_variable |= <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none();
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
                if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_some() {
                    <#ty as ::acc::TypedCellFor<__P>>::encode_typed_cell(
                        &self.#member,
                        __w,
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
                    if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_some() {
                        <#ty as ::acc::TypedCellFor<__P>>::encode_typed_cell(
                            __v,
                            __w,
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
                        if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none() {
                            <#ty as ::acc::TypedCellFor<__P>>::encode_typed_cell(
                                __v,
                                __w,
                                __depth + 1,
                            )?;
                        }
                    }
                }
            } else {
                quote! {
                    if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none() {
                        <#ty as ::acc::TypedCellFor<__P>>::encode_typed_cell(
                            &self.#member,
                            __w,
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
                if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_some() {
                    #local = ::core::option::Option::Some(
                        <#ty as ::acc::TypedCellFor<__P>>::decode_typed_cell(
                            __r,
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
                    && <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_some()
                {
                    #local = ::core::option::Option::Some(
                        <#ty as ::acc::TypedCellFor<__P>>::decode_typed_cell(
                            __r,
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
                        && <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none()
                    {
                        __expected_variable = true;
                        #local = ::core::option::Option::Some(
                            <#ty as ::acc::TypedCellFor<__P>>::decode_typed_cell(
                                __r,
                                __depth + 1,
                            )?,
                        );
                    }
                }
            } else {
                quote! {
                    if <#ty as ::acc::TypedCellFor<__P>>::FIXED_WIDTH.is_none() {
                        __expected_variable = true;
                        #local = ::core::option::Option::Some(
                            <#ty as ::acc::TypedCellFor<__P>>::decode_typed_cell(
                                __r,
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

    Ok(quote! {
        impl<__P: ::acc::TypedProfile> ::acc::TypedDocumentFor<__P> for #ident {
            fn typed_spec() -> ::acc::Spec {
                ::acc::Spec::Struct {
                    fields: ::std::vec![ #(#spec_fields),* ],
                    open: false,
                }
            }

            fn encode_typed_document(
                &self,
                __w: &mut ::acc::Writer,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                if __depth > ::acc::MAX_DEPTH {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!(
                            "document: nesting exceeds {}",
                            ::acc::MAX_DEPTH
                        )
                    ));
                }
                let mut __has_optional_present = false;
                #(#optional_present)*
                let __flexible = #optional_count > 0 #(#flexible_terms)*;
                let mut __has_variable = false;
                #(#has_variable)*
                #(#required_fixed)*
                if __flexible {
                    let __flags = (__has_optional_present as u8)
                        | ((__has_variable as u8) << 1);
                    __w.put_u8(__flags);
                    if __has_optional_present {
                        let mut __bits: u64 = 0;
                        #(#optional_bits)*
                        ::acc::write_bits(__w, __bits, #optional_count);
                    }
                    #(#optional_fixed)*
                    #(#encode_variable)*
                }
                ::core::result::Result::Ok(())
            }

            fn decode_typed_document(
                __r: &mut ::acc::Reader<'_>,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                if __depth > ::acc::MAX_DEPTH {
                    return ::core::result::Result::Err(::acc::Error::Value(
                        ::std::format!(
                            "document: nesting exceeds {}",
                            ::acc::MAX_DEPTH
                        )
                    ));
                }
                let __optional_count: usize = #optional_count;
                let __flexible = __optional_count > 0 #(#flexible_terms)*;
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
                    if __bit2 {
                        return ::core::result::Result::Err(::acc::Error::Value(
                            "document: root variant segment present but the schema has no open half"
                                .into(),
                        ));
                    }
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
                    let mut __expected_variable = false;
                    #(#decode_variable)*
                    if __bit1 != __expected_variable {
                        return ::core::result::Result::Err(::acc::Error::Value(
                            "document: flags bit 1 disagrees with the present variable fields"
                                .into(),
                        ));
                    }
                }
                ::core::result::Result::Ok(Self {
                    #(#construct_fields),*
                })
            }
        }

        impl<__P: ::acc::TypedProfile> ::acc::TypedCellFor<__P> for #ident {
            const FIXED_WIDTH: ::core::option::Option<usize> = ::core::option::Option::None;
            fn typed_spec() -> ::acc::Spec {
                <Self as ::acc::TypedDocumentFor<__P>>::typed_spec()
            }
            fn encode_typed_cell(
                &self,
                __w: &mut ::acc::Writer,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                ::acc::encode_typed_document_cell_as::<Self, __P>(self, __w, __depth)
            }
            fn decode_typed_cell(
                __r: &mut ::acc::Reader<'_>,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                ::acc::decode_typed_document_cell_as::<Self, __P>(__r, __depth)
            }
        }

        impl ::acc::TypedDocument for #ident {
            fn typed_spec() -> ::acc::Spec {
                <Self as ::acc::TypedDocumentFor<::acc::FixedProfile>>::typed_spec()
            }
            fn encode_typed_document(
                &self,
                __w: &mut ::acc::Writer,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                <Self as ::acc::TypedDocumentFor<::acc::FixedProfile>>::encode_typed_document(
                    self, __w, __depth,
                )
            }
            fn decode_typed_document(
                __r: &mut ::acc::Reader<'_>,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                <Self as ::acc::TypedDocumentFor<::acc::FixedProfile>>::decode_typed_document(
                    __r, __depth,
                )
            }
        }

        impl ::acc::TypedCell for #ident {
            const FIXED_WIDTH: ::core::option::Option<usize> =
                <Self as ::acc::TypedCellFor<::acc::FixedProfile>>::FIXED_WIDTH;
            fn typed_spec() -> ::acc::Spec {
                <Self as ::acc::TypedCellFor<::acc::FixedProfile>>::typed_spec()
            }
            fn encode_typed_cell(
                &self,
                __w: &mut ::acc::Writer,
                __depth: usize,
            ) -> ::core::result::Result<(), ::acc::Error> {
                <Self as ::acc::TypedCellFor<::acc::FixedProfile>>::encode_typed_cell(
                    self, __w, __depth,
                )
            }
            fn decode_typed_cell(
                __r: &mut ::acc::Reader<'_>,
                __depth: usize,
            ) -> ::core::result::Result<Self, ::acc::Error> {
                <Self as ::acc::TypedCellFor<::acc::FixedProfile>>::decode_typed_cell(
                    __r, __depth,
                )
            }
        }

        impl #ident {
            #(#profile_methods)*
        }
    })
}
