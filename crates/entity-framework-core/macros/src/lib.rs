//! `#[derive(Entity)]`, `#[derive(ComplexType)]`, `#[derive(PropertyValue)]`, `#[derive(Projection)]`,
//! `#[derive(DbContext)]` and `sql!`.
//!
//! Use them through `rustnet-entity-framework-core` or `rustnet`, which
//! re-export them.

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::Span;
use syn::{Data, DeriveInput, Fields, FieldsNamed, Path, Type, parse_macro_input};

mod complex_type;
mod context;
mod entity;
mod projection;
mod property_value;
mod sql;

/// Implements `Entity` for a struct, which maps it to a table. The attributes
/// are those of `System.ComponentModel.DataAnnotations`; the `Entity` trait
/// describes them.
///
/// `#[entity(crate = path)]` sets the path to `rustnet-entity-framework-core`
/// when it isn't a direct dependency.
#[proc_macro_derive(
    Entity,
    attributes(
        entity,
        table,
        keyless,
        index,
        key,
        column,
        required,
        max_length,
        precision,
        not_mapped,
        database_generated,
        concurrency_check,
        timestamp,
        foreign_key,
        inverse_property,
        delete_behavior,
        base,
        derived,
        owned,
        complex_property
    )
)]
pub fn derive_entity(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    entity::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Implements `ComplexType` for a struct, so that entities can have it in a
/// field with `#[complex_property]`. The fields can have the attributes that
/// those of an entity have, except for `#[key]`. The `ComplexType` trait
/// describes it.
///
/// `#[complex_type(crate = path)]` sets the path to
/// `rustnet-entity-framework-core` when it isn't a direct dependency.
#[proc_macro_derive(
    ComplexType,
    attributes(
        complex_type,
        key,
        column,
        required,
        max_length,
        precision,
        not_mapped,
        database_generated,
        concurrency_check,
        timestamp,
        complex_property
    )
)]
pub fn derive_complex_type(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    complex_type::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Makes a struct the result of a `select`: `BlogSummary` gets a struct
/// `BlogSummaryProjection` with the same fields, which says how each one is
/// computed. The fields have the types that a property of an entity can have.
///
/// `#[projection(crate = path)]` sets the path to
/// `rustnet-entity-framework-core` when it isn't a direct dependency.
#[proc_macro_derive(Projection, attributes(projection))]
pub fn derive_projection(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    projection::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Implements `PropertyValue` for an enum without fields, so that properties of
/// entities can have the type. The number of the variant is stored, or its name
/// with `#[has_conversion(String)]`. The `PropertyValue` trait describes it.
///
/// `#[property_value(crate = path)]` sets the path to
/// `rustnet-entity-framework-core` when it isn't a direct dependency.
#[proc_macro_derive(PropertyValue, attributes(property_value, has_conversion))]
pub fn derive_property_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    property_value::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Makes a struct a database context, like a class that derives from
/// `DbContext` in .NET. The struct has one field of type `DbContext` and a
/// `DbSet<T>` field for every table, and can have `ContextProperty<T>` fields;
/// the `IDbContext` trait describes the rest.
///
/// `#[db_context(crate = path)]` sets the path to
/// `rustnet-entity-framework-core` when it isn't a direct dependency.
#[proc_macro_derive(DbContext, attributes(db_context))]
pub fn derive_db_context(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    context::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// SQL with values that are sent as parameters. The main crate describes it.
#[proc_macro]
pub fn sql(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as sql::Input);
    sql::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// The path to the main crate: from `#[name(crate = path)]`, or by looking at
/// the dependencies.
fn crate_path(input: &DeriveInput, attribute: &str) -> syn::Result<Path> {
    let mut path: Option<Path> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident(attribute)) {
        attr.parse_nested_meta(|meta| {
            if attribute == "entity" && meta.path.is_ident("abstract") {
                return Ok(());
            }
            if !meta.path.is_ident("crate") {
                return Err(meta.error("expected `crate = path`"));
            }
            let value = meta.value()?;
            path =
                Some(if value.peek(syn::LitStr) { value.parse::<syn::LitStr>()?.parse()? } else { value.parse()? });
            Ok(())
        })?;
    }
    if let Some(path) = path {
        return Ok(path);
    }
    if let Some(path) = find_crate() {
        return Ok(path);
    }
    Err(syn::Error::new(
        Span::call_site(),
        format!(
            "this derive needs a dependency on rustnet-entity-framework-core or rustnet \
             (or set #[{attribute}(crate = path)])"
        ),
    ))
}

/// The path to the main crate, as the dependencies say.
fn find_crate() -> Option<Path> {
    let packages = [("rustnet-entity-framework-core", ""), ("rustnet", "::microsoft::entity_framework_core")];
    packages.into_iter().find_map(|(package, suffix)| {
        let name = match crate_name(package).ok()? {
            FoundCrate::Itself => package.replace('-', "_"),
            FoundCrate::Name(name) => name,
        };
        syn::parse_str(&format!("::{name}{suffix}")).ok()
    })
}

fn named_fields<'a>(input: &'a DeriveInput, derive: &str) -> syn::Result<&'a FieldsNamed> {
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => Ok(fields),
            _ => Err(syn::Error::new_spanned(
                &input.ident,
                format!("#[derive({derive})] needs a struct with named fields"),
            )),
        },
        _ => Err(syn::Error::new_spanned(&input.ident, format!("#[derive({derive})] supports structs only"))),
    }
}

/// The last segment of a path type: `DbSet<Blog>` of `ef::DbSet<Blog>`.
fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last(),
        Type::Group(group) => last_segment(&group.elem),
        Type::Paren(paren) => last_segment(&paren.elem),
        _ => None,
    }
}
