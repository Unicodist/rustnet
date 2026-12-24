//! `#[derive(DbContext)]`

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{DeriveInput, GenericArgument, Ident, PathArguments, Type};

use crate::{crate_path, last_segment, named_fields};

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let krate = crate_path(&input, "db_context")?;
    let fields = named_fields(&input, "DbContext")?;

    let mut base: Option<&Ident> = None;
    let mut sets = Vec::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("fields are named");
        let segment = last_segment(&field.ty);
        match segment.map(|s| s.ident.to_string()).as_deref() {
            Some("DbContext") => {
                if base.replace(ident).is_some() {
                    return Err(syn::Error::new_spanned(field, "a context has only one field of type `DbContext`"));
                }
            }
            Some("DbSet") => sets.push((ident, entity_of(&field.ty)?)),
            _ => {
                return Err(syn::Error::new_spanned(
                    field,
                    "a context has one field of type `DbContext`, and `DbSet<T>` fields",
                ));
            }
        }
    }
    let Some(base) = base else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "a context needs a field of type `DbContext`, its base class: `context: DbContext`",
        ));
    };

    let name = &input.ident;
    let vis = &input.vis;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let set_ident: Vec<_> = sets.iter().map(|(ident, _)| ident).collect();
    let set_name = sets.iter().map(|(ident, _)| ident.unraw().to_string());
    let set_entity = sets.iter().map(|(_, entity)| entity);

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #name #ty_generics #where_clause {
            /// Creates a context with options from a `DbContextOptionsBuilder`.
            #[allow(dead_code)]
            #vis fn new(options: #krate::DbContextOptions<Self>) -> #krate::__private::Result<Self> {
                <Self as #krate::IDbContext>::from_options(options)
            }
        }

        #[automatically_derived]
        impl #impl_generics #krate::IDbContext for #name #ty_generics #where_clause {
            fn from_options(options: #krate::DbContextOptions<Self>) -> #krate::__private::Result<Self> {
                // Functions of the struct win over the ones of this trait.
                #[allow(unused_imports)]
                use #krate::__private::DbContextDefaults as _;
                let context = #krate::DbContext::__new::<Self>(options, Self::on_configuring, |model| {
                    #(#krate::__private::__add_set::<#set_entity>(model, #set_name);)*
                    Self::on_model_creating(model)
                })?;
                ::core::result::Result::Ok(Self {
                    #(#set_ident: context.set()?,)*
                    #base: context,
                })
            }

            fn context(&self) -> &#krate::DbContext {
                &self.#base
            }
        }

        #[automatically_derived]
        impl #impl_generics ::core::ops::Deref for #name #ty_generics #where_clause {
            type Target = #krate::DbContext;

            fn deref(&self) -> &Self::Target {
                &self.#base
            }
        }
    })
}

/// `T` of `DbSet<T>`.
fn entity_of(ty: &Type) -> syn::Result<&Type> {
    if let Some(PathArguments::AngleBracketed(args)) = last_segment(ty).map(|s| &s.arguments) {
        if let (1, Some(GenericArgument::Type(entity))) = (args.args.len(), args.args.first()) {
            return Ok(entity);
        }
    }
    Err(syn::Error::new_spanned(ty, "expected `DbSet<T>`"))
}
