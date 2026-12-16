//! `#[derive(Injectable)]`: constructor injection for rustnet dependency injection.
//!
//! Use it through `rustnet-extensions-dependency-injection-abstractions`,
//! `rustnet-extensions-dependency-injection` or `rustnet`, which re-export it.

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Data, DeriveInput, Expr, ExprLit, Fields, GenericArgument, Lit, Path, PathArguments, Token, Type, parse_macro_input,
};

/// Derives `Injectable`, the equivalent of a .NET class constructor whose
/// parameters are resolved from the container.
///
/// Every field is a dependency:
///
/// | Field type | Resolved with | .NET equivalent |
/// |---|---|---|
/// | `Arc<T>` | `get_required_service::<T>()` | `T` constructor parameter |
/// | `Option<Arc<T>>` | `get_service::<T>()` | `T? t = null` |
/// | `Vec<Arc<T>>` | `get_services::<T>()` | `IEnumerable<T>` |
/// | any other `T: FromServiceProvider`, e.g. `Logger<Self>` | `T::from_service_provider(services)` | open generic such as `ILogger<T>` |
/// | any, with `#[inject(default)]` | `Default::default()` | not injected |
///
/// `#[inject(key = "name")]` (or an integer) resolves a keyed service, like
/// `[FromKeyedServices("name")]`.
///
/// On the struct, `#[injectable(implements(dyn IGreeter, dyn IOther))]`
/// declares the interfaces the type can be registered as, and
/// `#[injectable(crate = path)]` overrides the path to the abstractions crate.
#[proc_macro_derive(Injectable, attributes(inject, injectable))]
pub fn derive_injectable(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(input) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

enum Shape {
    Required(Type),
    Optional(Type),
    All(Type),
}

enum DependencyPlan {
    None,
    /// One `Dependency` expression.
    One(TokenStream2),
    /// The dependencies a `FromServiceProvider` field type reports.
    Extend(Type),
}

struct FieldPlan {
    member: TokenStream2,
    resolve: TokenStream2,
    dependency: DependencyPlan,
}

fn default_crate_path() -> syn::Result<Path> {
    let candidates: [(&str, &str); 3] = [
        ("rustnet-extensions-dependency-injection-abstractions", ""),
        ("rustnet-extensions-dependency-injection", "::abstractions"),
        ("rustnet", "::microsoft::extensions::dependency_injection::abstractions"),
    ];
    for (package, suffix) in candidates {
        match crate_name(package) {
            Ok(FoundCrate::Itself) => {
                let ident = package.replace('-', "_");
                return syn::parse_str(&format!("::{ident}{suffix}"));
            }
            Ok(FoundCrate::Name(name)) => return syn::parse_str(&format!("::{name}{suffix}")),
            Err(_) => continue,
        }
    }
    Err(syn::Error::new(
        Span::call_site(),
        "#[derive(Injectable)] needs a dependency on rustnet-extensions-dependency-injection-abstractions, \
         rustnet-extensions-dependency-injection or rustnet (or set #[injectable(crate = path)])",
    ))
}

fn single_generic<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(tp) = ty else { return None };
    if tp.qself.is_some() {
        return None;
    }
    let seg = tp.path.segments.last()?;
    if seg.ident != wrapper {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &seg.arguments else { return None };
    if args.args.len() != 1 {
        return None;
    }
    match args.args.first()? {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    }
}

fn classify(ty: &Type) -> Option<Shape> {
    if let Some(inner) = single_generic(ty, "Arc") {
        return Some(Shape::Required(inner.clone()));
    }
    if let Some(arc) = single_generic(ty, "Option") {
        return single_generic(arc, "Arc").map(|t| Shape::Optional(t.clone()));
    }
    if let Some(arc) = single_generic(ty, "Vec") {
        return single_generic(arc, "Arc").map(|t| Shape::All(t.clone()));
    }
    None
}

fn lit_to_key(expr: &Expr) -> syn::Result<TokenStream2> {
    match expr {
        Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => Ok(quote!(#s)),
        Expr::Lit(ExprLit { lit: Lit::Int(i), .. }) => {
            let v: i128 = i.base10_parse()?;
            Ok(quote!(#v))
        }
        other => Err(syn::Error::new(other.span(), "service keys must be string or integer literals")),
    }
}

fn plan_field(index: usize, field: &syn::Field, krate: &Path) -> syn::Result<FieldPlan> {
    let member = match &field.ident {
        Some(ident) => quote!(#ident),
        None => {
            let idx = syn::Index::from(index);
            quote!(#idx)
        }
    };
    let mut key: Option<TokenStream2> = None;
    let mut use_default = false;
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("inject")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                use_default = true;
                Ok(())
            } else if meta.path.is_ident("key") {
                let expr: Expr = meta.value()?.parse()?;
                key = Some(lit_to_key(&expr)?);
                Ok(())
            } else {
                Err(meta.error("expected `default` or `key = ...`"))
            }
        })?;
    }
    if use_default {
        if key.is_some() {
            return Err(syn::Error::new(field.span(), "`default` and `key` cannot be combined"));
        }
        return Ok(FieldPlan {
            member,
            resolve: quote!(::core::default::Default::default()),
            dependency: DependencyPlan::None,
        });
    }
    let Some(shape) = classify(&field.ty) else {
        if key.is_some() {
            return Err(syn::Error::new(
                field.ty.span(),
                "`key` needs an Arc<T>, Option<Arc<T>> or Vec<Arc<T>> field; \
                 FromServiceProvider fields resolve their own services",
            ));
        }
        let ty = &field.ty;
        return Ok(FieldPlan {
            member,
            resolve: quote!(<#ty as #krate::FromServiceProvider>::from_service_provider(services)?),
            dependency: DependencyPlan::Extend(ty.clone()),
        });
    };
    let key_opt = match &key {
        Some(k) => quote!(::core::option::Option::Some(#krate::ServiceKey::from(#k))),
        None => quote!(::core::option::Option::None),
    };
    let (resolve, kind, svc) = match (&shape, &key) {
        (Shape::Required(t), None) => (quote!(services.get_required_service::<#t>()?), quote!(Required), t),
        (Shape::Optional(t), None) => (quote!(services.get_service::<#t>()?), quote!(Optional), t),
        (Shape::All(t), None) => (quote!(services.get_services::<#t>()?), quote!(All), t),
        (Shape::Required(t), Some(k)) => (quote!(services.get_required_keyed_service::<#t>(#k)?), quote!(Required), t),
        (Shape::Optional(t), Some(k)) => (quote!(services.get_keyed_service::<#t>(#k)?), quote!(Optional), t),
        (Shape::All(t), Some(k)) => (quote!(services.get_keyed_services::<#t>(#k)?), quote!(All), t),
    };
    let dependency = quote!(#krate::Dependency::of::<#svc>(#krate::DependencyKind::#kind, #key_opt));
    Ok(FieldPlan { member, resolve, dependency: DependencyPlan::One(dependency) })
}

fn expand(input: DeriveInput) -> syn::Result<TokenStream2> {
    let mut krate: Option<Path> = None;
    let mut implements: Vec<Type> = Vec::new();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("injectable")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                let value = meta.value()?;
                krate = Some(if value.peek(syn::LitStr) {
                    value.parse::<syn::LitStr>()?.parse()?
                } else {
                    value.parse()?
                });
                Ok(())
            } else if meta.path.is_ident("implements") {
                let content;
                syn::parenthesized!(content in meta.input);
                let types = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;
                implements.extend(types);
                Ok(())
            } else {
                Err(meta.error("expected `implements(...)` or `crate = ...`"))
            }
        })?;
    }
    let krate = match krate {
        Some(k) => k,
        None => default_crate_path()?,
    };

    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(input.span(), "#[derive(Injectable)] supports structs only"));
    };
    let plans: Vec<FieldPlan> =
        data.fields.iter().enumerate().map(|(i, f)| plan_field(i, f, &krate)).collect::<syn::Result<_>>()?;

    let construct = match &data.fields {
        Fields::Named(_) => {
            let members = plans.iter().map(|p| &p.member);
            let values = plans.iter().map(|p| &p.resolve);
            quote!(Self { #(#members: #values),* })
        }
        Fields::Unnamed(_) => {
            let values = plans.iter().map(|p| &p.resolve);
            quote!(Self(#(#values),*))
        }
        Fields::Unit => quote!(Self),
    };
    let direct: Vec<&TokenStream2> =
        plans.iter().filter_map(|p| if let DependencyPlan::One(d) = &p.dependency { Some(d) } else { None }).collect();
    let extended: Vec<&Type> = plans
        .iter()
        .filter_map(|p| if let DependencyPlan::Extend(t) = &p.dependency { Some(t) } else { None })
        .collect();
    let dependencies = if extended.is_empty() {
        quote!(::std::vec![#(#direct),*])
    } else {
        quote!({
            let mut dependencies = ::std::vec![#(#direct),*];
            #(dependencies.extend(<#extended as #krate::FromServiceProvider>::dependencies());)*
            dependencies
        })
    };

    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let mut predicates = where_clause.map(|w| w.predicates.clone()).unwrap_or_default();
    predicates.push(syn::parse_quote!(Self: ::core::marker::Send + ::core::marker::Sync + 'static));

    let services_ident = format_ident!("services");
    let casts = implements.iter().map(|svc| {
        quote! {
            impl #impl_generics #krate::ServiceCast<#svc> for #name #ty_generics where #predicates {
                fn cast(self: ::std::sync::Arc<Self>) -> ::std::sync::Arc<#svc> {
                    self
                }
            }
        }
    });

    // Unit structs and `#[inject(default)]`-only structs do not touch `services`.
    let allow_unused = quote!(#[allow(unused_variables)]);
    Ok(quote! {
        impl #impl_generics #krate::Injectable for #name #ty_generics where #predicates {
            #allow_unused
            fn create(#services_ident: &dyn #krate::IServiceProvider) -> #krate::__private::Result<Self> {
                #[allow(unused_imports)]
                use #krate::ServiceProviderExt as _;
                ::core::result::Result::Ok(#construct)
            }

            fn dependencies() -> ::std::vec::Vec<#krate::Dependency> {
                #dependencies
            }
        }
        #(#casts)*
    })
}
