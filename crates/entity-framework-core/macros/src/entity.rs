//! `#[derive(Entity)]`

use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, DeriveInput, Field, Ident, LitBool, LitInt, LitStr, Path, Token, Type, Visibility};

use crate::{crate_path, last_segment, named_fields};

struct Property<'a> {
    ident: &'a Ident,
    vis: &'a Visibility,
    ty: &'a Type,
    name: String,
    /// Calls on `PropertyDefinition`.
    config: TokenStream,
}

/// A field that refers to other entities. The fields are those of a property.
struct Navigation<'a>(Property<'a>);

const PROPERTY_ATTRIBUTES: [&str; 8] =
    ["key", "column", "required", "max_length", "precision", "database_generated", "concurrency_check", "timestamp"];
const NAVIGATION_ATTRIBUTES: [&str; 4] = ["foreign_key", "inverse_property", "delete_behavior", "required"];

/// Whether the type is `Reference<T>` or `Collection<T>`.
fn is_navigation(ty: &Type) -> bool {
    last_segment(ty).is_some_and(|s| (s.ident == "Reference" || s.ident == "Collection") && !s.arguments.is_empty())
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let krate = crate_path(&input, "entity")?;
    let fields = named_fields(&input, "Entity")?;
    if let Some(param) = input.generics.params.iter().find(|p| matches!(p, syn::GenericParam::Lifetime(_))) {
        return Err(syn::Error::new_spanned(param, "an entity owns its data, so it can't have lifetime parameters"));
    }

    let mut properties = Vec::new();
    let mut navigations = Vec::new();
    let mut not_mapped = Vec::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("fields are named");
        if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("not_mapped")) {
            attr.meta.require_path_only()?;
            let names = PROPERTY_ATTRIBUTES.iter().chain(&NAVIGATION_ATTRIBUTES);
            if let Some(other) = field.attrs.iter().find(|a| names.clone().any(|name| a.path().is_ident(name))) {
                return Err(syn::Error::new_spanned(other, "a `#[not_mapped]` field can't have a mapping"));
            }
            not_mapped.push(ident);
        } else if is_navigation(&field.ty) {
            navigations.push(navigation(field, ident, &krate)?);
        } else {
            properties.push(property(field, ident, &krate)?);
        }
    }

    let table = table(&input.attrs)?;
    let indexes = indexes(&input.attrs, &properties, &krate)?;
    if input.attrs.iter().any(|a| a.path().is_ident("keyless")) {
        let mut attributes = fields.named.iter().flat_map(|f| &f.attrs);
        if let Some(key) = attributes.find(|a| a.path().is_ident("key")) {
            return Err(syn::Error::new_spanned(key, "a `#[keyless]` entity can't have a key"));
        }
    }
    let (name, struct_vis) = (&input.ident, &input.vis);
    let name_text = name.unraw().to_string();
    let members = format_ident!("{}Properties", name.unraw());
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    // The members also name the element of the query that they are used in.
    let mut member_generics = input.generics.clone();
    member_generics.params.push(syn::parse_quote!(__Scope));
    let (member_impl_generics, member_ty_generics, _) = member_generics.split_for_impl();
    let scoped = |scope: TokenStream| {
        let arguments = input.generics.params.iter().map(|p| match p {
            syn::GenericParam::Type(p) => p.ident.to_token_stream(),
            syn::GenericParam::Const(p) => p.ident.to_token_stream(),
            syn::GenericParam::Lifetime(p) => p.lifetime.to_token_stream(),
        });
        quote!(#members<#(#arguments,)* #scope>)
    };
    let own_members = scoped(quote!(Self));
    let other_members = scoped(quote!(__S));
    let property_count = properties.len();
    let index: Vec<usize> = (0..properties.len()).collect();
    let ident: Vec<_> = properties.iter().map(|p| p.ident).collect();
    let vis: Vec<_> = properties.iter().map(|p| p.vis).collect();
    let ty: Vec<_> = properties.iter().map(|p| p.ty).collect();
    let property_name: Vec<_> = properties.iter().map(|p| &p.name).collect();
    // Spanned to the type, so that a type that isn't a `PropertyValue` is
    // reported at the field.
    let definitions = properties.iter().map(|p| {
        let Property { ty, name, config, .. } = p;
        quote_spanned!(ty.span()=> #krate::metadata::PropertyDefinition::new::<#ty>(#name) #config)
    });
    let navigation_definitions = navigations.iter().map(|Navigation(n)| {
        let Property { ty, name, config, .. } = n;
        quote_spanned!(ty.span()=> #krate::metadata::NavigationDefinition::new::<#ty>(#name) #config)
    });
    let navigation_count = navigations.len();
    let navigation_index: Vec<usize> = (0..navigations.len()).collect();
    let navigation_ident: Vec<_> = navigations.iter().map(|n| n.0.ident).collect();
    let navigation_vis: Vec<_> = navigations.iter().map(|n| n.0.vis).collect();
    let navigation_ty: Vec<_> = navigations.iter().map(|n| n.0.ty).collect();
    let navigation_name: Vec<_> = navigations.iter().map(|n| &n.0.name).collect();
    // The defaults are right for a type without navigations.
    let navigation_access = (!navigations.is_empty()).then(|| {
        quote! {
            const NAVIGATIONS: usize = #navigation_count;

            fn navigation(&self, index: usize) -> &dyn #krate::__private::NavigationValue {
                match index {
                    #(#navigation_index => &self.#navigation_ident,)*
                    _ => ::core::panic!("'{}' has no navigation with index {}", #name_text, index),
                }
            }

            fn navigation_mut(&mut self, index: usize) -> &mut dyn #krate::__private::NavigationValue {
                match index {
                    #(#navigation_index => &mut self.#navigation_ident,)*
                    _ => ::core::panic!("'{}' has no navigation with index {}", #name_text, index),
                }
            }
        }
    });
    let members_doc = format!("The properties of [`{name_text}`].");

    Ok(quote! {
        const _: () = {
            #[doc = #members_doc]
            #[allow(dead_code, missing_docs)]
            #struct_vis struct #members #member_impl_generics #where_clause {
                #(#vis #ident: #krate::MemberExpression<__Scope, #ty>,)*
                #(#navigation_vis #navigation_ident: #krate::NavigationExpression<__Scope, #navigation_ty>,)*
                __offset: usize,
                __types: ::core::marker::PhantomData<fn(&__Scope) -> #name #ty_generics>,
            }

            impl #member_impl_generics ::core::clone::Clone for #members #member_ty_generics #where_clause {
                fn clone(&self) -> Self {
                    *self
                }
            }

            impl #member_impl_generics ::core::marker::Copy for #members #member_ty_generics #where_clause {}

            impl #member_impl_generics #krate::query::Projection<__Scope> for #members #member_ty_generics
            #where_clause
            {
                type Element = #name #ty_generics;

                fn append_nodes(self, nodes: &mut ::std::vec::Vec<#krate::query::ExpressionNode>) {
                    nodes.extend((0..#property_count).map(|i| {
                        #krate::query::ExpressionNode::Property(self.__offset + i)
                    }));
                }
            }

            impl #impl_generics #krate::query::QueryElement for #name #ty_generics #where_clause {
                type Expressions<__S> = #other_members;

                fn expressions<__S>(offset: &mut usize) -> Self::Expressions<__S> {
                    let first = *offset;
                    *offset += #property_count;
                    #members {
                        #(#ident: #krate::MemberExpression::new(first + #index, #property_name),)*
                        #(#navigation_ident:
                            #krate::NavigationExpression::new(#navigation_index, #navigation_name),)*
                        __offset: first,
                        __types: ::core::marker::PhantomData,
                    }
                }
            }

            impl #impl_generics #krate::query::QueryResult for #name #ty_generics #where_clause {
                type TrackedResult = #krate::Tracked<Self>;
                type UntrackedResult = Self;

                fn layout(
                    model: &#krate::metadata::Model,
                ) -> #krate::__private::Result<#krate::__private::Layout> {
                    #krate::__private::entity_layout::<Self>(model)
                }

                fn read_tracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<#krate::Tracked<Self>>> {
                    rows.tracked_entities()
                }

                fn read_untracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<Self>> {
                    rows.entities()
                }
            }

            impl #impl_generics #krate::Entity for #name #ty_generics #where_clause {
                type Properties = #own_members;

                fn properties() -> Self::Properties {
                    <Self as #krate::query::QueryElement>::expressions(&mut 0)
                }

                fn definition() -> #krate::metadata::EntityDefinition {
                    #krate::metadata::EntityDefinition::new(#name_text, ::std::vec![#(#definitions),*])
                        .navigations(::std::vec![#(#navigation_definitions),*])
                        .indexes(::std::vec![#(#indexes),*])
                        #table
                }

                #navigation_access

                fn get_value(&self, index: usize) -> #krate::DbValue {
                    match index {
                        #(#index => <#ty as #krate::PropertyValue>::to_db_value(&self.#ident),)*
                        _ => ::core::panic!("'{}' has no property with index {}", #name_text, index),
                    }
                }

                #[allow(unused_variables)]
                fn set_value(&mut self, index: usize, value: &#krate::DbValue) -> #krate::__private::Result<()> {
                    match index {
                        #(#index => {
                            self.#ident = #krate::__private::convert_property(value, #name_text, #property_name)?;
                        })*
                        _ => ::core::panic!("'{}' has no property with index {}", #name_text, index),
                    }
                    #[allow(unreachable_code)]
                    ::core::result::Result::Ok(())
                }

                #[allow(unused_variables)]
                fn detect_changes(&self, original: &[#krate::DbValue], changed: &mut #krate::PropertySet) {
                    #(
                        if !<#ty as #krate::PropertyValue>::equals_db_value(&self.#ident, &original[#index]) {
                            changed.insert(#index);
                        }
                    )*
                }

                #[allow(unused_variables)]
                fn from_values(values: &[#krate::DbValue]) -> #krate::__private::Result<Self> {
                    ::core::result::Result::Ok(Self {
                        #(#ident: #krate::__private::read_property(values, #index, #name_text, #property_name)?,)*
                        #(#navigation_ident: ::core::default::Default::default(),)*
                        #(#not_mapped: ::core::default::Default::default(),)*
                    })
                }
            }
        };
    })
}

/// `#[table("name", schema = "name")]` as calls on `EntityDefinition`.
fn table(attrs: &[Attribute]) -> syn::Result<TokenStream> {
    let mut calls = TokenStream::new();
    for attr in attrs {
        if attr.path().is_ident("keyless") {
            attr.meta.require_path_only()?;
            calls.extend(quote!(.keyless()));
        } else if attr.path().is_ident("table") {
            attr.parse_args_with(|input: syn::parse::ParseStream| {
                let name: LitStr = input.parse()?;
                calls.extend(quote!(.table(#name)));
                if input.is_empty() {
                    return Ok(());
                }
                input.parse::<Token![,]>()?;
                let key: Ident = input.parse()?;
                if key != "schema" {
                    return Err(syn::Error::new_spanned(key, "expected `schema = \"...\"`"));
                }
                input.parse::<Token![=]>()?;
                let schema: LitStr = input.parse()?;
                calls.extend(quote!(.schema(#schema)));
                Ok(())
            })?;
        } else if let Some(name) =
            PROPERTY_ATTRIBUTES.iter().chain(&NAVIGATION_ATTRIBUTES).find(|name| attr.path().is_ident(name))
        {
            return Err(syn::Error::new_spanned(attr, format!("`#[{name}]` belongs on a field")));
        }
    }
    Ok(calls)
}

/// `#[index(a, b, is_unique = true, name = "...", is_descending(true, false))]`,
/// or `all_descending = true`, as `IndexDefinition`s.
fn indexes(attrs: &[Attribute], properties: &[Property<'_>], krate: &Path) -> syn::Result<Vec<TokenStream>> {
    let mut indexes = Vec::new();
    for attr in attrs.iter().filter(|a| a.path().is_ident("index")) {
        attr.parse_args_with(|input: syn::parse::ParseStream| {
            let mut columns = Vec::new();
            let mut calls = TokenStream::new();
            let mut is_sorted = false;
            while !input.is_empty() {
                let ident = input.call(Ident::parse_any)?;
                if input.peek(Token![=]) {
                    input.parse::<Token![=]>()?;
                    if ident == "name" {
                        let name: LitStr = input.parse()?;
                        calls.extend(quote!(.name(#name)));
                    } else if ident == "is_unique" {
                        let is_unique: LitBool = input.parse()?;
                        calls.extend(quote!(.is_unique(#is_unique)));
                    } else if ident == "all_descending" {
                        if input.parse::<LitBool>()?.value {
                            if std::mem::replace(&mut is_sorted, true) {
                                return Err(both_orders(&ident));
                            }
                            calls.extend(quote!(.descending(::std::vec![])));
                        }
                    } else {
                        return Err(syn::Error::new_spanned(
                            ident,
                            "expected `is_unique`, `name`, `is_descending(...)` or `all_descending`",
                        ));
                    }
                } else if ident == "is_descending" && input.peek(syn::token::Paren) {
                    let content;
                    syn::parenthesized!(content in input);
                    let values = Punctuated::<LitBool, Token![,]>::parse_terminated(&content)?;
                    if std::mem::replace(&mut is_sorted, true) {
                        return Err(both_orders(&ident));
                    }
                    if values.len() != columns.len() {
                        return Err(syn::Error::new_spanned(ident, "expected one value for each column before it"));
                    }
                    let values = values.iter();
                    calls.extend(quote!(.descending(::std::vec![#(#values),*])));
                } else {
                    let name = ident.unraw().to_string();
                    let Some(index) = properties.iter().position(|p| p.name == name) else {
                        return Err(syn::Error::new_spanned(ident, format!("there is no property `{name}`")));
                    };
                    if columns.contains(&index) {
                        return Err(syn::Error::new_spanned(ident, "the index has this property already"));
                    }
                    columns.push(index);
                }
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
            }
            if columns.is_empty() {
                return Err(input.error("expected the name of a property"));
            }
            indexes.push(quote!(#krate::metadata::IndexDefinition::new(::std::vec![#(#columns),*]) #calls));
            Ok(())
        })?;
    }
    Ok(indexes)
}

fn both_orders(ident: &Ident) -> syn::Error {
    syn::Error::new_spanned(ident, "the order of the index is set already")
}

/// `"name"`, `"name", type_name = "type"` or `type_name = "type"`.
fn column(input: syn::parse::ParseStream) -> syn::Result<(Option<LitStr>, Option<LitStr>)> {
    let name: Option<LitStr> = if input.peek(LitStr) { Some(input.parse()?) } else { None };
    if name.is_some() {
        if input.is_empty() {
            return Ok((name, None));
        }
        input.parse::<Token![,]>()?;
    }
    let key: Ident = input.parse()?;
    if key != "type_name" {
        return Err(syn::Error::new_spanned(key, "expected `type_name = \"...\"`"));
    }
    input.parse::<Token![=]>()?;
    let type_name = input.parse()?;
    Ok((name, Some(type_name)))
}

fn property<'a>(field: &'a Field, ident: &'a Ident, krate: &Path) -> syn::Result<Property<'a>> {
    let mut config = TokenStream::new();
    for attr in &field.attrs {
        let path = attr.path();
        if path.is_ident("key") {
            attr.meta.require_path_only()?;
            config.extend(quote!(.key()));
        } else if path.is_ident("required") {
            attr.meta.require_path_only()?;
            config.extend(quote!(.required()));
        } else if path.is_ident("concurrency_check") {
            attr.meta.require_path_only()?;
            config.extend(quote!(.concurrency_check()));
        } else if path.is_ident("timestamp") {
            attr.meta.require_path_only()?;
            config.extend(quote!(.timestamp()));
        } else if path.is_ident("max_length") {
            let length: LitInt = attr.parse_args()?;
            let length: usize = length.base10_parse()?;
            config.extend(quote!(.max_length(#length)));
        } else if path.is_ident("precision") {
            let numbers = attr.parse_args_with(Punctuated::<LitInt, Token![,]>::parse_terminated)?;
            let numbers = numbers.iter().map(LitInt::base10_parse).collect::<syn::Result<Vec<u32>>>()?;
            config.extend(match numbers[..] {
                [precision] => quote!(.precision(#precision)),
                [precision, scale] => quote!(.precision_and_scale(#precision, #scale)),
                _ => return Err(syn::Error::new_spanned(attr, "expected `precision(18)` or `precision(18, 2)`")),
            });
        } else if path.is_ident("database_generated") {
            let option: Ident = attr.parse_args_with(Ident::parse_any)?;
            let value = match option.to_string().as_str() {
                "none" => quote!(Never),
                "identity" => quote!(OnAdd),
                "computed" => quote!(OnAddOrUpdate),
                _ => return Err(syn::Error::new_spanned(option, "expected `none`, `identity` or `computed`")),
            };
            config.extend(quote!(.value_generated(#krate::metadata::ValueGenerated::#value)));
        } else if path.is_ident("column") {
            let (name, type_name) = attr.parse_args_with(column)?;
            if let Some(name) = name {
                config.extend(quote!(.column(#name)));
            }
            if let Some(type_name) = type_name {
                config.extend(quote!(.column_type(#type_name)));
            }
        } else if let Some(name) = NAVIGATION_ATTRIBUTES.iter().find(|name| path.is_ident(name)) {
            return Err(syn::Error::new_spanned(
                attr,
                format!("`#[{name}]` belongs on a navigation: a field of type `Reference<T>` or `Collection<T>`"),
            ));
        } else if path.is_ident("keyless") {
            return Err(syn::Error::new_spanned(attr, "`#[keyless]` belongs on the struct"));
        } else if path.is_ident("table") {
            return Err(syn::Error::new_spanned(attr, "`#[table]` belongs on the struct"));
        } else if path.is_ident("index") {
            return Err(syn::Error::new_spanned(attr, "`#[index(...)]` belongs on the struct"));
        }
    }
    Ok(Property { ident, vis: &field.vis, ty: &field.ty, name: ident.unraw().to_string(), config })
}

fn navigation<'a>(field: &'a Field, ident: &'a Ident, krate: &Path) -> syn::Result<Navigation<'a>> {
    let mut config = TokenStream::new();
    for attr in &field.attrs {
        let path = attr.path();
        if path.is_ident("foreign_key") {
            let names = attr.parse_args_with(Punctuated::<Ident, Token![,]>::parse_terminated)?;
            if names.is_empty() {
                return Err(syn::Error::new_spanned(attr, "expected the name of a property"));
            }
            let names = names.iter().map(|n| n.unraw().to_string());
            config.extend(quote!(.foreign_key(&[#(#names),*])));
        } else if path.is_ident("inverse_property") {
            let name = attr.parse_args::<Ident>()?.unraw().to_string();
            config.extend(quote!(.inverse_property(#name)));
        } else if path.is_ident("delete_behavior") {
            let behavior: Ident = attr.parse_args()?;
            config.extend(quote!(.delete_behavior(#krate::metadata::DeleteBehavior::#behavior)));
        } else if path.is_ident("required") {
            attr.meta.require_path_only()?;
            config.extend(quote!(.required()));
        } else if let Some(name) = PROPERTY_ATTRIBUTES.iter().find(|name| path.is_ident(name)) {
            return Err(syn::Error::new_spanned(attr, format!("`#[{name}]` can't be used on a navigation")));
        }
    }
    let name = ident.unraw().to_string();
    Ok(Navigation(Property { ident, vis: &field.vis, ty: &field.ty, name, config }))
}
