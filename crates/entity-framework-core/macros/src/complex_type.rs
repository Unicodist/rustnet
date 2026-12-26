//! `#[derive(ComplexType)]`

use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote};
use syn::ext::IdentExt;
use syn::{DeriveInput, GenericParam};

use crate::entity::{ComplexProperties, NAVIGATION_ATTRIBUTES, PROPERTY_ATTRIBUTES, is_navigation, property};
use crate::{crate_path, named_fields};

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let krate = crate_path(&input, "complex_type")?;
    let fields = named_fields(&input, "ComplexType")?;
    if let Some(param) = input.generics.params.iter().find(|p| matches!(p, GenericParam::Lifetime(_))) {
        return Err(syn::Error::new_spanned(param, "an entity owns its data, so it can't have lifetime parameters"));
    }

    let mut properties = Vec::new();
    let mut complex = ComplexProperties::new();
    let mut not_mapped = Vec::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("fields are named");
        if complex.add(field, ident)? {
            continue;
        }
        if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("not_mapped")) {
            attr.meta.require_path_only()?;
            let names = PROPERTY_ATTRIBUTES.iter().chain(&NAVIGATION_ATTRIBUTES);
            if let Some(other) = field.attrs.iter().find(|a| names.clone().any(|name| a.path().is_ident(name))) {
                return Err(syn::Error::new_spanned(other, "a `#[not_mapped]` field can't have a mapping"));
            }
            not_mapped.push(ident);
            continue;
        }
        if is_navigation(&field.ty) {
            // CoreStrings.NavigationNotAddedComplexType
            return Err(syn::Error::new_spanned(
                &field.ty,
                "a complex type can't have navigations: put it into the entity, or ignore the field with \
                 `#[not_mapped]`",
            ));
        }
        if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("key")) {
            return Err(syn::Error::new_spanned(
                attr,
                "a complex type has no key: it is a part of the entity that has it",
            ));
        }
        properties.push(property(field, ident, &krate)?);
    }
    if properties.is_empty() && complex.ty.is_empty() {
        // CoreStrings.EmptyComplexType
        return Err(syn::Error::new_spanned(&input.ident, "a complex type needs at least one field that is mapped"));
    }

    let (name, struct_vis) = (&input.ident, &input.vis);
    let name_text = name.unraw().to_string();
    let members = format_ident!("{}Properties", name.unraw());
    let members_doc = format!("The properties of [`{name_text}`].");
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    // The members also name the element of the query that they are used in.
    let mut member_generics = input.generics.clone();
    member_generics.params.push(syn::parse_quote!(__Scope));
    let (member_impl_generics, member_ty_generics, _) = member_generics.split_for_impl();
    let scoped = |scope: TokenStream| {
        let arguments = input.generics.params.iter().map(|p| match p {
            GenericParam::Type(p) => p.ident.to_token_stream(),
            GenericParam::Const(p) => p.ident.to_token_stream(),
            GenericParam::Lifetime(p) => p.lifetime.to_token_stream(),
        });
        quote!(#members<#(#arguments,)* #scope>)
    };
    let element_members = scoped(quote!(__S));
    let ty = quote!(#name #ty_generics);

    let count = properties.len();
    let complex_count = complex.count(&krate);
    let complex_first = complex.first(&quote!(#count), &krate);
    let complex_definitions = complex.definitions();
    let ComplexProperties { ident: complex_ident, vis: complex_vis, ty: complex_ty, .. } = &complex;
    let index: Vec<usize> = (0..count).collect();
    let property_ident: Vec<_> = properties.iter().map(|p| p.ident).collect();
    let property_vis: Vec<_> = properties.iter().map(|p| p.vis).collect();
    let property_ty: Vec<_> = properties.iter().map(|p| p.ty).collect();
    let property_name: Vec<_> = properties.iter().map(|p| &p.name).collect();
    let definitions = properties.iter().map(|p| p.definition(&krate));

    Ok(quote! {
        const _: () = {
            #[doc = #members_doc]
            #[allow(dead_code, missing_docs)]
            #struct_vis struct #members #member_impl_generics #where_clause {
                #(#property_vis #property_ident: #krate::MemberExpression<__Scope, #property_ty>,)*
                #(#complex_vis #complex_ident: <#complex_ty as #krate::ComplexField>::Expressions<__Scope>,)*
                __offset: usize,
                __types: ::core::marker::PhantomData<fn(&__Scope) -> #ty>,
            }

            impl #member_impl_generics ::core::clone::Clone for #members #member_ty_generics #where_clause {
                fn clone(&self) -> Self {
                    *self
                }
            }

            impl #member_impl_generics ::core::marker::Copy for #members #member_ty_generics #where_clause {}

            #[allow(dead_code)]
            impl #member_impl_generics #members #member_ty_generics #where_clause {
                /// `a == b`: whether all values are equal. If the other one can
                /// be null, write `b.eq(a)`.
                pub fn eq(
                    self,
                    other: impl #krate::query::ComplexOperand<__Scope, #ty>,
                ) -> #krate::Expression<__Scope, bool> {
                    #krate::__private::complex_equal::<__Scope, #ty>(self.__offset, other)
                }

                /// `a != b`: the opposite of `eq`.
                pub fn ne(
                    self,
                    other: impl #krate::query::ComplexOperand<__Scope, #ty>,
                ) -> #krate::Expression<__Scope, bool> {
                    !self.eq(other)
                }
            }

            impl #member_impl_generics #krate::query::ComplexPropertyExpression<__Scope>
                for #members #member_ty_generics
            #where_clause
            {
                type Value = #ty;

                fn first_column(&self) -> usize {
                    self.__offset
                }
            }

            impl #member_impl_generics #krate::query::ComplexOperand<__Scope, #ty> for #members #member_ty_generics
            #where_clause
            {
                fn into_nodes(self) -> ::core::option::Option<::std::vec::Vec<#krate::query::ExpressionNode>> {
                    ::core::option::Option::Some(#krate::__private::columns::<#ty>(self.__offset))
                }
            }

            impl #member_impl_generics #krate::query::ComplexOperand<__Scope, ::core::option::Option<#ty>>
                for #members #member_ty_generics
            #where_clause
            {
                fn into_nodes(self) -> ::core::option::Option<::std::vec::Vec<#krate::query::ExpressionNode>> {
                    ::core::option::Option::Some(#krate::__private::columns::<#ty>(self.__offset))
                }
            }

            impl #member_impl_generics #krate::query::Projection<__Scope> for #members #member_ty_generics
            #where_clause
            {
                type Element = #ty;

                fn append_nodes(self, nodes: &mut ::std::vec::Vec<#krate::query::ExpressionNode>) {
                    nodes.extend(#krate::__private::columns::<#ty>(self.__offset));
                }
            }

            impl #impl_generics #krate::query::QueryElement for #ty #where_clause {
                type Expressions<__S> = #element_members;

                fn expressions<__S>(offset: &mut usize) -> Self::Expressions<__S> {
                    let first = *offset;
                    *offset += <Self as #krate::ComplexType>::COUNT;
                    #members {
                        #(#property_ident: #krate::MemberExpression::new(first + #index, #property_name),)*
                        #(#complex_ident:
                            <#complex_ty as #krate::ComplexField>::expressions(first + #complex_first),)*
                        __offset: first,
                        __types: ::core::marker::PhantomData,
                    }
                }
            }

            impl #impl_generics #krate::query::QueryResult for #ty #where_clause {
                type TrackedResult = Self;
                type UntrackedResult = Self;

                fn layout(_: &#krate::metadata::Model) -> #krate::__private::Result<#krate::__private::Layout> {
                    ::core::result::Result::Ok(#krate::__private::complex_layout::<Self>())
                }

                fn read_tracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<Self>> {
                    rows.complex_values()
                }

                fn read_untracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<Self>> {
                    rows.complex_values()
                }
            }

            impl #impl_generics #krate::ComplexType for #ty #where_clause {
                const COUNT: usize = #count + #complex_count;
                const MARKER: ::core::option::Option<usize> = #krate::__private::first_required(
                    &[#(<#property_ty as #krate::PropertyValue>::IS_NULLABLE),*]);

                fn definition() -> #krate::metadata::ComplexTypeDefinition {
                    #krate::metadata::ComplexTypeDefinition::new(::std::vec![#(#definitions),*])
                        #complex_definitions
                }

                fn get_value(&self, index: usize) -> #krate::DbValue {
                    match index {
                        #(#index => <#property_ty as #krate::PropertyValue>::to_db_value(&self.#property_ident),)*
                        _ => {
                            #(
                                if let ::core::option::Option::Some(index) =
                                    #krate::__private::position_in::<#complex_ty>(index, #complex_first)
                                {
                                    return #krate::ComplexField::get_value(&self.#complex_ident, index);
                                }
                            )*
                            ::core::panic!("'{}' has no property with index {index}", #name_text)
                        }
                    }
                }

                fn set_values(&mut self, values: &[#krate::DbValue]) -> #krate::__private::Result<()> {
                    #(self.#property_ident =
                        #krate::__private::read_property(values, #index, #name_text, #property_name)?;)*
                    #(#krate::ComplexField::set_values(
                        &mut self.#complex_ident,
                        &values[#complex_first
                            ..#complex_first + <<#complex_ty as #krate::ComplexField>::Type as #krate::ComplexType>::COUNT],
                    )?;)*
                    ::core::result::Result::Ok(())
                }

                fn from_values(values: &[#krate::DbValue]) -> #krate::__private::Result<Self> {
                    ::core::result::Result::Ok(Self {
                        #(#property_ident:
                            #krate::__private::read_property(values, #index, #name_text, #property_name)?,)*
                        #(#complex_ident: #krate::__private::read_complex(values, #complex_first)?,)*
                        #(#not_mapped: ::core::default::Default::default(),)*
                    })
                }

                fn detect_changes(
                    &self,
                    original: &[#krate::DbValue],
                    first: usize,
                    changed: &mut #krate::PropertySet,
                ) {
                    #(
                        if !<#property_ty as #krate::PropertyValue>::equals_db_value(
                            &self.#property_ident,
                            &original[first + #index],
                        ) {
                            changed.insert(first + #index);
                        }
                    )*
                    #(#krate::ComplexField::detect_changes(
                        &self.#complex_ident, original, first + #complex_first, changed);)*
                }

                fn append_constants(
                    value: ::core::option::Option<&Self>,
                    nodes: &mut ::std::vec::Vec<#krate::query::ExpressionNode>,
                ) {
                    #(nodes.push(#krate::query::ExpressionNode::Constant(
                        value.map_or(#krate::DbValue::Null, |value| {
                            <#property_ty as #krate::PropertyValue>::to_db_value(&value.#property_ident)
                        }),
                        <#property_ty as #krate::PropertyValue>::DB_TYPE,
                    ));)*
                    #(<#complex_ty as #krate::ComplexField>::append_constants(
                        value.map(|value| &value.#complex_ident), nodes);)*
                }
            }
        };
    })
}
