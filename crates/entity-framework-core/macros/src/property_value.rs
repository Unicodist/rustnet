//! `#[derive(PropertyValue)]`

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::{Data, DeriveInput, Fields, Ident};

use crate::crate_path;

/// How the enum is stored.
enum Storage {
    Text,
    Integer(Ident),
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let krate = crate_path(&input, "property_value")?;
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(PropertyValue)] supports enums only; for a struct, implement the trait",
        ));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "an enum in a column can't have generic parameters"));
    }
    if data.variants.is_empty() {
        return Err(syn::Error::new_spanned(&input.ident, "an enum in a column needs at least one variant"));
    }
    if let Some(variant) = data.variants.iter().find(|v| !matches!(v.fields, Fields::Unit)) {
        return Err(syn::Error::new_spanned(
            variant,
            "a variant with fields can't be stored as a number or a name; implement `PropertyValue` for the enum",
        ));
    }

    let repr = underlying_type(&input)?;
    let storage = match conversion(&input)? {
        Some(storage) => storage,
        None => Storage::Integer(repr.clone()),
    };
    let name = &input.ident;
    let idents: Vec<_> = data.variants.iter().map(|v| &v.ident).collect();
    let names: Vec<_> = idents.iter().map(|i| i.unraw().to_string()).collect();

    let (db_type, to_db_value, text_methods, target) = match &storage {
        Storage::Text => (
            quote!(String),
            quote! {
                #krate::DbValue::String(::std::string::String::from(#krate::value_conversion::EnumValue::name(self)))
            },
            // The variant 0 is the default, and not an empty text.
            Some(quote! {
                fn sentinel() -> ::core::option::Option<#krate::DbValue> {
                    <Self as #krate::value_conversion::EnumValue>::from_number(0)
                        .map(|value| #krate::PropertyValue::to_db_value(&value))
                }

                // Other texts, such as `red`, are read as the same variant.
                fn equals_db_value(&self, value: &#krate::DbValue) -> bool {
                    let #krate::DbValue::String(text) = value else { return false };
                    text == #krate::value_conversion::EnumValue::name(self)
                        || <Self as #krate::value_conversion::EnumValue>::parse(text).is_ok_and(|other| {
                            #krate::value_conversion::EnumValue::number(&other)
                                == #krate::value_conversion::EnumValue::number(self)
                        })
                }
            }),
            None,
        ),
        Storage::Integer(ident) => {
            let variant = db_variant(ident);
            let value = quote! {
                #krate::DbValue::#variant(match self {
                    #(Self::#idents => Self::#idents as #ident,)*
                })
            };
            (quote!(#variant), value, None, Some(ident))
        }
    };
    // Rust gives the numbers an `isize`, so one that doesn't fit isn't an error
    // yet.
    let checks = target.map(|target| {
        let checks = data.variants.iter().map(|v| {
            let ident = &v.ident;
            let message = format!(
                "the number of this variant doesn't fit into `{target}`; use another type, for example `#[repr(i64)]`"
            );
            quote_spanned! {ident.span()=>
                const _: () = ::core::assert!(#name::#ident as #target as i128 == #name::#ident as i128, #message);
            }
        });
        quote!(#(#checks)*)
    });

    Ok(quote! {
        #[allow(deprecated)]
        const _: () = {
            #checks

            impl #krate::PropertyValue for #name {
                const DB_TYPE: #krate::DbType = #krate::DbType::#db_type;
                const IS_ENUM: bool = true;

                fn to_db_value(&self) -> #krate::DbValue {
                    #to_db_value
                }

                fn from_db_value(value: &#krate::DbValue) -> #krate::__private::Result<Self> {
                    #krate::__private::enum_from_db_value(value)
                }

                #text_methods
            }

            impl #krate::query::NonNullable for #name {}

            impl #krate::query::OrderedValue for #name {}

            impl #krate::value_conversion::EnumValue for #name {
                const NAMES: &'static [&'static str] = &[#(#names),*];

                fn name(&self) -> &'static str {
                    match self {
                        #(Self::#idents => #names,)*
                    }
                }

                fn number(&self) -> i128 {
                    match self {
                        #(Self::#idents => Self::#idents as i128,)*
                    }
                }

                fn from_name(name: &str) -> ::core::option::Option<Self> {
                    match name {
                        #(#names => ::core::option::Option::Some(Self::#idents),)*
                        _ => ::core::option::Option::None,
                    }
                }

                fn from_number(number: i128) -> ::core::option::Option<Self> {
                    #(
                        if number == Self::#idents as i128 {
                            return ::core::option::Option::Some(Self::#idents);
                        }
                    )*
                    ::core::option::Option::None
                }
            }
        };
    })
}

/// `Enum.GetUnderlyingType`: from `#[repr(...)]`, or `i32` as in C#.
fn underlying_type(input: &DeriveInput) -> syn::Result<Ident> {
    let mut result = Ident::new("i32", Span::call_site());
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("repr")) {
        attr.parse_nested_meta(|meta| {
            let Some(ident) = meta.path.get_ident() else { return Ok(()) };
            match ident.to_string().as_str() {
                "isize" => result = format_ident!("i64"),
                "usize" => result = format_ident!("u64"),
                "i128" | "u128" => return Err(meta.error("a database has no integers of this size")),
                "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" => result = ident.clone(),
                // `C`, `align(...)`: the compiler checks them.
                _ => {
                    if meta.input.peek(syn::token::Paren) {
                        let content;
                        syn::parenthesized!(content in meta.input);
                        content.parse::<TokenStream>()?;
                    }
                }
            }
            Ok(())
        })?;
    }
    Ok(result)
}

/// `#[has_conversion(String)]`, or an integer type.
fn conversion(input: &DeriveInput) -> syn::Result<Option<Storage>> {
    let mut storage = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("has_conversion")) {
        let ident: Ident = attr
            .parse_args()
            .map_err(|e| syn::Error::new(e.span(), "expected `has_conversion(String)` or an integer type"))?;
        if storage.is_some() {
            return Err(syn::Error::new_spanned(attr, "the enum has a conversion already"));
        }
        storage = Some(match ident.to_string().as_str() {
            "String" => Storage::Text,
            "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" => Storage::Integer(ident),
            _ => return Err(syn::Error::new_spanned(ident, "an enum can be stored as a `String` or an integer type")),
        });
    }
    Ok(storage)
}

/// The variant of `DbType` and `DbValue` for an integer type.
fn db_variant(ty: &Ident) -> Ident {
    let name = match ty.to_string().as_str() {
        "i8" => "SByte",
        "u8" => "Byte",
        "i16" => "Int16",
        "u16" => "UInt16",
        "u32" => "UInt32",
        "i64" => "Int64",
        "u64" => "UInt64",
        _ => "Int32",
    };
    Ident::new(name, Span::call_site())
}
