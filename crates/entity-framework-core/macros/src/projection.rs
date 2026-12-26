//! `#[derive(Projection)]`

use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::DeriveInput;
use syn::ext::IdentExt;
use syn::spanned::Spanned;

use crate::{crate_path, named_fields};

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let krate = crate_path(&input, "projection")?;
    let fields = &named_fields(&input, "Projection")?.named;
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "a projection can't have generic parameters"));
    }
    if fields.is_empty() {
        return Err(syn::Error::new_spanned(&input.ident, "a projection needs at least one field"));
    }
    let (name, struct_vis) = (&input.ident, &input.vis);
    let name_text = name.unraw().to_string();
    let selection = format_ident!("{}Projection", name.unraw());
    let members = format_ident!("{}Members", name.unraw());
    let index: Vec<usize> = (0..fields.len()).collect();
    let count = fields.len();
    let ident: Vec<_> = fields.iter().map(|f| f.ident.as_ref().expect("fields are named")).collect();
    let ty: Vec<_> = fields.iter().map(|f| &f.ty).collect();
    let vis: Vec<_> = fields.iter().map(|f| &f.vis).collect();
    let field_name: Vec<_> = ident.iter().map(|i| i.unraw().to_string()).collect();
    let parameter: Vec<_> = index.iter().map(|i| format_ident!("T{i}")).collect();
    let values: Vec<_> = index.iter().map(|i| format_ident!("values{i}")).collect();
    let selection_doc = format!("What `select` returns for a [`{name_text}`]: how each field is computed.");
    let members_doc = format!("The fields of [`{name_text}`].");
    // Spanned to the type, so that one that isn't a `PropertyValue` is reported
    // at the field. The variable isn't, because the type can come from a macro.
    let parts = Ident::new("parts", Span::call_site());
    let read_fields = ty.iter().zip(&field_name).map(|(ty, field)| {
        quote_spanned! {ty.span()=>
            #parts.next().expect("there is a part for each field").field_values::<#ty>(#name_text, #field)?
        }
    });

    Ok(quote! {
        #[doc = #selection_doc]
        #[allow(missing_docs)]
        #struct_vis struct #selection<#(#parameter),*> {
            #(#vis #ident: #parameter,)*
        }

        const _: () = {
            #[doc = #members_doc]
            #[allow(dead_code, missing_docs)]
            #struct_vis struct #members<__Scope> {
                #(#vis #ident: #krate::MemberExpression<__Scope, #ty>,)*
                __offset: usize,
            }

            impl<__Scope> ::core::clone::Clone for #members<__Scope> {
                fn clone(&self) -> Self {
                    *self
                }
            }

            impl<__Scope> ::core::marker::Copy for #members<__Scope> {}

            impl<__Scope> #krate::query::Projection<__Scope> for #members<__Scope> {
                type Element = #name;

                fn append_nodes(self, nodes: &mut ::std::vec::Vec<#krate::query::ExpressionNode>) {
                    nodes.extend((0..#count).map(|i| #krate::query::ExpressionNode::Property(self.__offset + i)));
                }
            }

            impl<__Scope, #(#parameter: #krate::__private::Operand<__Scope, #ty>),*> #krate::query::Projection<__Scope>
                for #selection<#(#parameter),*>
            {
                type Element = #name;

                fn append_nodes(self, nodes: &mut ::std::vec::Vec<#krate::query::ExpressionNode>) {
                    #(nodes.push(#krate::__private::Operand::<__Scope, #ty>::into_node(self.#ident));)*
                }
            }

            impl #krate::query::QueryElement for #name {
                type Expressions<__S> = #members<__S>;

                fn expressions<__S>(offset: &mut usize) -> #members<__S> {
                    let first = *offset;
                    *offset += #count;
                    #members {
                        #(#ident: #krate::MemberExpression::new(first + #index, #field_name),)*
                        __offset: first,
                    }
                }
            }

            impl #krate::__private::SqlQueryResult for #name {
                fn sql_columns() -> ::std::vec::Vec<#krate::__private::SqlColumn> {
                    ::std::vec![#(#krate::__private::SqlColumn::new::<#ty>(#field_name)),*]
                }
            }

            impl #krate::query::QueryResult for #name {
                type TrackedResult = Self;
                type UntrackedResult = Self;

                fn layout(_: &#krate::metadata::Model) -> #krate::__private::Result<#krate::__private::Layout> {
                    let fields = (0..#count).map(|_| #krate::__private::Layout::Value);
                    ::core::result::Result::Ok(#krate::__private::Layout::Group(fields.collect()))
                }

                fn read_tracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<Self>> {
                    <Self as #krate::query::QueryResult>::read_untracked(rows)
                }

                fn read_untracked(
                    rows: #krate::__private::Rows<'_>,
                ) -> #krate::__private::Result<::std::vec::Vec<Self>> {
                    let mut #parts = rows.into_parts();
                    #(let mut #values = #read_fields;)*
                    ::core::result::Result::Ok(
                        ::core::iter::from_fn(|| {
                            ::core::option::Option::Some(Self { #(#ident: #values.next()?,)* })
                        })
                        .collect(),
                    )
                }
            }
        };
    })
}
