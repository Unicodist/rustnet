//! `#[derive(Entity)]`

use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, DeriveInput, Field, Ident, LitBool, LitInt, LitStr, Path, Token, Type, Visibility};

use crate::{crate_path, last_segment, named_fields};

pub(crate) struct Property<'a> {
    pub(crate) ident: &'a Ident,
    pub(crate) vis: &'a Visibility,
    pub(crate) ty: &'a Type,
    pub(crate) name: String,
    /// Calls on `PropertyDefinition`.
    config: TokenStream,
}

impl Property<'_> {
    /// Spanned to the type, so that a type that isn't a `PropertyValue` is
    /// reported at the field.
    pub(crate) fn definition(&self, krate: &Path) -> TokenStream {
        let Self { ty, name, config, .. } = self;
        quote_spanned!(ty.span()=> #krate::metadata::PropertyDefinition::new::<#ty>(#name) #config)
    }
}

/// The fields with `#[complex_property]`. Their properties come after the others
/// that the struct has.
pub(crate) struct ComplexProperties<'a> {
    pub(crate) ident: Vec<&'a Ident>,
    pub(crate) vis: Vec<&'a Visibility>,
    pub(crate) ty: Vec<&'a Type>,
    name: Vec<String>,
}

impl<'a> ComplexProperties<'a> {
    pub(crate) fn new() -> Self {
        Self { ident: Vec::new(), vis: Vec::new(), ty: Vec::new(), name: Vec::new() }
    }

    /// Adds the field if it has the attribute.
    pub(crate) fn add(&mut self, field: &'a Field, ident: &'a Ident) -> syn::Result<bool> {
        let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("complex_property")) else { return Ok(false) };
        attr.meta.require_path_only()?;
        let names = PROPERTY_ATTRIBUTES.iter().chain(&NAVIGATION_ATTRIBUTES).chain(&["not_mapped", "base"]);
        if let Some(other) = field.attrs.iter().find(|a| names.clone().any(|name| a.path().is_ident(name))) {
            return Err(syn::Error::new_spanned(
                other,
                "a `#[complex_property]` has no mapping of its own: use this attribute on the fields of its type, or \
                 `complex_property` in `on_model_creating`",
            ));
        }
        self.ident.push(ident);
        self.vis.push(&field.vis);
        self.ty.push(&field.ty);
        self.name.push(ident.unraw().to_string());
        Ok(true)
    }

    /// How many properties they have.
    pub(crate) fn count(&self, krate: &Path) -> TokenStream {
        let types = &self.ty;
        quote!(0 #(+ <<#types as #krate::ComplexField>::Type as #krate::ComplexType>::COUNT)*)
    }

    /// The first property of each, if those of all start at `start`.
    pub(crate) fn first(&self, start: &TokenStream, krate: &Path) -> Vec<TokenStream> {
        (0..self.ty.len())
            .map(|position| {
                let before = &self.ty[..position];
                quote!((#start #(+ <<#before as #krate::ComplexField>::Type as #krate::ComplexType>::COUNT)*))
            })
            .collect()
    }

    /// Calls on `EntityDefinition` or `ComplexTypeDefinition`.
    pub(crate) fn definitions(&self) -> TokenStream {
        let calls = self
            .ty
            .iter()
            .zip(&self.name)
            .map(|(ty, name)| quote_spanned!(ty.span()=> .complex_property::<#ty>(#name)));
        quote!(#(#calls)*)
    }
}

/// A field that refers to other entities. The fields are those of a property.
struct Navigation<'a>(Property<'a>);

pub(crate) const PROPERTY_ATTRIBUTES: [&str; 8] =
    ["key", "column", "required", "max_length", "precision", "database_generated", "concurrency_check", "timestamp"];
pub(crate) const NAVIGATION_ATTRIBUTES: [&str; 4] = ["foreign_key", "inverse_property", "delete_behavior", "required"];

/// Whether the type is `Reference<T>` or `Collection<T>`.
pub(crate) fn is_navigation(ty: &Type) -> bool {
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
    let mut complex = ComplexProperties::new();
    let mut not_mapped = Vec::new();
    let mut base = None;
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("fields are named");
        if complex.add(field, ident)? {
            // It is done.
        } else if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("base")) {
            attr.meta.require_path_only()?;
            let names = PROPERTY_ATTRIBUTES.iter().chain(&NAVIGATION_ATTRIBUTES).chain(&["not_mapped"]);
            if let Some(other) = field.attrs.iter().find(|a| names.clone().any(|name| a.path().is_ident(name))) {
                return Err(syn::Error::new_spanned(other, "the `#[base]` field can't have a mapping of its own"));
            }
            if base.replace((ident, &field.vis, &field.ty)).is_some() {
                return Err(syn::Error::new_spanned(attr, "an entity type has only one `#[base]`"));
            }
        } else if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("not_mapped")) {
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

    let derived = derived(&input.attrs)?;
    if base.is_some() {
        check_derived_type(&input, fields)?;
    }
    let is_abstract = is_abstract(&input.attrs)?;
    if let (Some(attr), true) = (is_abstract, derived.is_empty()) {
        // CoreStrings.AbstractLeafEntityType
        return Err(syn::Error::new_spanned(
            attr,
            "no type derives from this one, so there would be no entities: add `#[derived(...)]`, or remove `abstract`",
        ));
    }
    let owned = input.attrs.iter().find(|a| a.path().is_ident("owned"));
    if let Some(attr) = owned {
        attr.meta.require_path_only()?;
        if !derived.is_empty() {
            return Err(syn::Error::new_spanned(attr, "no type can derive from an `#[owned]` type"));
        }
        if let Some(keyless) = input.attrs.iter().find(|a| a.path().is_ident("keyless")) {
            return Err(syn::Error::new_spanned(
                keyless,
                "an `#[owned]` type can't be keyless: its key has the key of the owner",
            ));
        }
    }
    let table = table(&input.attrs)?;
    let indexes = indexes(&input.attrs, &properties, &complex, base.is_some(), &krate)?;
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
    let property_count = {
        let (scalar, complex) = (properties.len(), complex.count(&krate));
        quote!(#scalar + #complex)
    };
    let entity = quote!(<Self as #krate::Entity>);
    let base_ident = base.map(|(ident, ..)| ident);
    let base_type = base.map(|(.., ty)| ty);
    let base_member =
        base.map(|(ident, vis, ty)| quote!(#vis #ident: <#ty as #krate::query::QueryElement>::Expressions<__Scope>,));
    let Hierarchy { items: hierarchy, impls: hierarchy_impls } =
        hierarchy(&input, base_ident, base_type, &derived, &property_count, navigations.len(), &krate);
    let definition_calls = {
        let is_abstract = is_abstract.map(|_| quote!(.is_abstract()));
        // Spanned to the type, which may not have the right `#[base]`.
        let derived = derived.iter().map(|ty| quote_spanned!(ty.span()=> .derived::<Self, #ty>()));
        quote!(#is_abstract #(#derived)*)
    };
    // `TypeId`s and downcasts need nothing of the other types.
    let type_tests = (!derived.is_empty()).then(|| {
        let scoped_members = scoped(quote!(__Scope));
        let methods = type_tests(name, &ty_generics.to_token_stream(), &krate);
        quote! {
            #[allow(dead_code)]
            impl #member_impl_generics #scoped_members #where_clause {
                #methods
            }
        }
    });
    let deref = base.map(|(ident, _, ty)| {
        quote! {
            impl #member_impl_generics ::core::ops::Deref for #members #member_ty_generics #where_clause {
                type Target = <#ty as #krate::query::QueryElement>::Expressions<__Scope>;

                fn deref(&self) -> &Self::Target {
                    &self.#ident
                }
            }

            impl #impl_generics ::core::ops::Deref for #name #ty_generics #where_clause {
                type Target = #ty;

                fn deref(&self) -> &#ty {
                    &self.#ident
                }
            }

            impl #impl_generics ::core::ops::DerefMut for #name #ty_generics #where_clause {
                fn deref_mut(&mut self) -> &mut #ty {
                    &mut self.#ident
                }
            }
        }
    });
    let base_expressions = base.map(
        |(ident, _, ty)| quote!(#ident: <#ty as #krate::query::QueryElement>::expressions::<__S>(&mut { first }),),
    );
    // What the type doesn't have itself is in its base, or another type of the
    // hierarchy has it.
    let (other_value, set_other_value, other_navigation, other_navigation_mut) = match base_ident {
        Some(base) => (
            quote!(#krate::Entity::get_value(&self.#base, index)),
            quote!(return #krate::Entity::set_value(&mut self.#base, index, value)),
            quote!(#krate::Entity::navigation(&self.#base, index)),
            quote!(#krate::Entity::navigation_mut(&mut self.#base, index)),
        ),
        None => (
            quote!(#krate::__private::no_property::<Self>(index)),
            quote!({ #krate::__private::no_property::<Self>(index); }),
            quote!(#krate::__private::no_navigation::<Self>(index)),
            quote!(#krate::__private::no_navigation_mut::<Self>(index)),
        ),
    };
    let detect_base = base_ident.map(|base| quote!(#krate::Entity::detect_changes(&self.#base, original, changed);));
    let read_base = base_ident.map(|base| quote!(#base: #krate::Entity::from_values(values)?,));
    let index: Vec<usize> = (0..properties.len()).collect();
    let ident: Vec<_> = properties.iter().map(|p| p.ident).collect();
    let vis: Vec<_> = properties.iter().map(|p| p.vis).collect();
    let ty: Vec<_> = properties.iter().map(|p| p.ty).collect();
    let property_name: Vec<_> = properties.iter().map(|p| &p.name).collect();
    let definitions = properties.iter().map(|p| p.definition(&krate));
    let complex_definitions = complex.definitions();
    let complex_first = {
        let count = properties.len();
        complex.first(&quote!(#entity::START.properties + #count), &krate)
    };
    let ComplexProperties { ident: complex_ident, vis: complex_vis, ty: complex_ty, .. } = &complex;
    let complex_access = (!complex_ty.is_empty() || base.is_some()).then(|| {
        let (other_range, set_other) = match base_ident {
            Some(base) => (
                quote!(<#base_type as #krate::Entity>::complex_property(index)),
                quote!(#krate::Entity::set_complex_property(&mut self.#base, first, values)),
            ),
            None => {
                (quote!(::core::option::Option::None), quote!(#krate::__private::no_complex_property::<Self>(first)))
            }
        };
        quote! {
            fn complex_property(index: usize) -> ::core::option::Option<::core::ops::Range<usize>> {
                #(
                    if let ::core::option::Option::Some(position) =
                        #krate::__private::position_in::<#complex_ty>(index, #complex_first)
                    {
                        let count = <<#complex_ty as #krate::ComplexField>::Type as #krate::ComplexType>::COUNT;
                        return ::core::option::Option::Some(index - position..index - position + count);
                    }
                )*
                #other_range
            }

            fn set_complex_property(
                &mut self,
                first: usize,
                values: &[#krate::DbValue],
            ) -> #krate::__private::Result<()> {
                #(
                    if first == #complex_first {
                        return #krate::ComplexField::set_values(&mut self.#complex_ident, values);
                    }
                )*
                #set_other
            }
        }
    });
    let navigation_definitions = navigations.iter().map(|Navigation(n)| {
        let Property { ty, name, config, .. } = n;
        quote_spanned!(ty.span()=> #krate::metadata::NavigationDefinition::new::<#ty>(#name) #config)
    });
    let navigation_index: Vec<usize> = (0..navigations.len()).collect();
    let navigation_ident: Vec<_> = navigations.iter().map(|n| n.0.ident).collect();
    let navigation_vis: Vec<_> = navigations.iter().map(|n| n.0.vis).collect();
    let navigation_ty: Vec<_> = navigations.iter().map(|n| n.0.ty).collect();
    let navigation_name: Vec<_> = navigations.iter().map(|n| &n.0.name).collect();
    // The defaults are right for a type without navigations.
    let navigation_access = (!navigations.is_empty() || base.is_some()).then(|| {
        quote! {
            fn navigation(&self, index: usize) -> &dyn #krate::__private::NavigationValue {
                match index.wrapping_sub(#entity::START.navigations) {
                    #(#navigation_index => &self.#navigation_ident,)*
                    _ => #other_navigation,
                }
            }

            fn navigation_mut(&mut self, index: usize) -> &mut dyn #krate::__private::NavigationValue {
                match index.wrapping_sub(#entity::START.navigations) {
                    #(#navigation_index => &mut self.#navigation_ident,)*
                    _ => #other_navigation_mut,
                }
            }
        }
    });
    let is_owned = owned.map(|_| {
        quote!(
            const IS_OWNED: bool = true;
        )
    });
    let owned_impl = owned.map(|_| {
        quote! {
            impl #impl_generics #krate::__private::OwnedEntity for #name #ty_generics #where_clause {}
        }
    });
    let members_doc = format!("The properties of [`{name_text}`].");

    Ok(quote! {
        const _: () = {
            #[doc = #members_doc]
            #[allow(dead_code, missing_docs)]
            #struct_vis struct #members #member_impl_generics #where_clause {
                #base_member
                #(#vis #ident: #krate::MemberExpression<__Scope, #ty>,)*
                #(#complex_vis #complex_ident: <#complex_ty as #krate::ComplexField>::Expressions<__Scope>,)*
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
                    let count = <#name #ty_generics as #krate::Entity>::TOTAL.properties;
                    nodes.extend((0..count).map(|i| {
                        #krate::query::ExpressionNode::Property(self.__offset + i)
                    }));
                }
            }

            #hierarchy_impls
            #owned_impl
            #type_tests
            #deref

            impl #impl_generics #krate::query::QueryElement for #name #ty_generics #where_clause {
                type Expressions<__S> = #other_members;

                fn expressions<__S>(offset: &mut usize) -> Self::Expressions<__S> {
                    let first = *offset;
                    *offset += #entity::TOTAL.properties;
                    #members {
                        #base_expressions
                        #(#ident: #krate::MemberExpression::new(
                            first + #entity::START.properties + #index, #property_name),)*
                        #(#complex_ident:
                            <#complex_ty as #krate::ComplexField>::expressions(first + #complex_first),)*
                        #(#navigation_ident: #krate::NavigationExpression::new(
                            #entity::START.navigations + #navigation_index, #navigation_name),)*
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
                #hierarchy
                #is_owned

                fn properties() -> Self::Properties {
                    <Self as #krate::query::QueryElement>::expressions(&mut 0)
                }

                fn definition() -> #krate::metadata::EntityDefinition {
                    #krate::metadata::EntityDefinition::new(#name_text, ::std::vec![#(#definitions),*])
                        #complex_definitions
                        .navigations(::std::vec![#(#navigation_definitions),*])
                        .indexes(::std::vec![#(#indexes),*])
                        #table
                        #definition_calls
                }

                #navigation_access
                #complex_access

                fn get_value(&self, index: usize) -> #krate::DbValue {
                    match index.wrapping_sub(#entity::START.properties) {
                        #(#index => <#ty as #krate::PropertyValue>::to_db_value(&self.#ident),)*
                        _ => {
                            #(
                                if let ::core::option::Option::Some(index) =
                                    #krate::__private::position_in::<#complex_ty>(index, #complex_first)
                                {
                                    return #krate::ComplexField::get_value(&self.#complex_ident, index);
                                }
                            )*
                            #other_value
                        }
                    }
                }

                #[allow(unused_variables)]
                fn set_value(&mut self, index: usize, value: &#krate::DbValue) -> #krate::__private::Result<()> {
                    match index.wrapping_sub(#entity::START.properties) {
                        #(#index => {
                            self.#ident = #krate::__private::convert_property(value, #name_text, #property_name)?;
                        })*
                        _ => {
                            #(
                                if let ::core::option::Option::Some(index) =
                                    #krate::__private::position_in::<#complex_ty>(index, #complex_first)
                                {
                                    return #krate::__private::set_complex_value(
                                        &mut self.#complex_ident, index, value);
                                }
                            )*
                            #set_other_value
                        }
                    }
                    #[allow(unreachable_code)]
                    ::core::result::Result::Ok(())
                }

                #[allow(unused_variables)]
                fn detect_changes(&self, original: &[#krate::DbValue], changed: &mut #krate::PropertySet) {
                    #detect_base
                    #(
                        let index = #entity::START.properties + #index;
                        if !<#ty as #krate::PropertyValue>::equals_db_value(&self.#ident, &original[index]) {
                            changed.insert(index);
                        }
                    )*
                    #(#krate::ComplexField::detect_changes(
                        &self.#complex_ident, original, #complex_first, changed);)*
                }

                #[allow(unused_variables)]
                fn from_values(values: &[#krate::DbValue]) -> #krate::__private::Result<Self> {
                    ::core::result::Result::Ok(Self {
                        #read_base
                        #(#ident: #krate::__private::read_property(
                            values, #entity::START.properties + #index, #name_text, #property_name)?,)*
                        #(#complex_ident: #krate::__private::read_complex(values, #complex_first)?,)*
                        #(#navigation_ident: ::core::default::Default::default(),)*
                        #(#not_mapped: ::core::default::Default::default(),)*
                    })
                }
            }
        };
    })
}

/// `#[derived(Cat, Dog)]`
fn derived(attrs: &[Attribute]) -> syn::Result<Vec<Type>> {
    let mut types: Vec<Type> = Vec::new();
    for attr in attrs.iter().filter(|a| a.path().is_ident("derived")) {
        let list = attr.parse_args_with(Punctuated::<Type, Token![,]>::parse_terminated)?;
        if list.is_empty() {
            return Err(syn::Error::new_spanned(attr, "expected the types that derive from this one"));
        }
        for ty in list {
            if types.contains(&ty) {
                return Err(syn::Error::new_spanned(ty, "this type is in the list already"));
            }
            types.push(ty);
        }
    }
    Ok(types)
}

/// `abstract` of `#[entity(abstract)]`
fn is_abstract(attrs: &[Attribute]) -> syn::Result<Option<&Attribute>> {
    let mut found = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident("entity")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("abstract") {
                found = Some(attr);
            } else {
                // `crate = path`, which is checked where it is used.
                meta.value()?.parse::<proc_macro2::TokenTree>()?;
                while !meta.input.is_empty() && !meta.input.peek(Token![,]) {
                    meta.input.parse::<proc_macro2::TokenTree>()?;
                }
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// What only the type at the top of a hierarchy can say.
fn check_derived_type(input: &DeriveInput, fields: &syn::FieldsNamed) -> syn::Result<()> {
    let find = |attrs: &[Attribute], name: &str| attrs.iter().find(|a| a.path().is_ident(name)).cloned();
    if let Some(attr) = find(&input.attrs, "keyless") {
        return Err(syn::Error::new_spanned(attr, "`#[keyless]` belongs on the type at the top of the hierarchy"));
    }
    if let Some(attr) = find(&input.attrs, "owned") {
        // CoreStrings.OwnedDerivedType
        return Err(syn::Error::new_spanned(attr, "an `#[owned]` type can't have a base type"));
    }
    if let Some(attr) = find(&input.attrs, "table") {
        return Err(syn::Error::new_spanned(
            attr,
            "all types of a hierarchy are in one table, so `#[table]` belongs on the type at the top; tables for \
             derived types (TPT and TPC) are not supported yet",
        ));
    }
    if let Some(attr) = fields.named.iter().find_map(|f| find(&f.attrs, "key")) {
        // CoreStrings.KeyAttributeOnDerivedEntity
        return Err(syn::Error::new_spanned(
            attr,
            "a derived type has the key of the type at the top of the hierarchy, so `#[key]` belongs there",
        ));
    }
    Ok(())
}

/// The place of the type in its hierarchy: items of the `Entity` trait. The
/// other traits are implemented next to it.
fn hierarchy(
    input: &DeriveInput,
    base: Option<&Ident>,
    base_type: Option<&Type>,
    derived: &[Type],
    properties: &TokenStream,
    navigations: usize,
    krate: &Path,
) -> Hierarchy {
    let shape = quote!(#krate::__private::Shape);
    let entity = quote!(<Self as #krate::Entity>);
    let root = match base_type {
        Some(base) => quote!(<#base as #krate::Entity>::Root),
        None => quote!(Self),
    };
    let subtree = (!derived.is_empty()).then(|| {
        let derived = derived.iter().map(|ty| quote_spanned!(ty.span()=> <#ty as #krate::Entity>::SUBTREE));
        quote!(const SUBTREE: #shape = #entity::OWN #(.plus(#derived))*;)
    });
    let as_base = base.zip(base_type).map(|(base, base_type)| {
        quote! {
            const START: #shape = <#base_type as #krate::__private::HasDerived<Self>>::START;

            fn derives_from(type_id: ::core::any::TypeId) -> bool {
                type_id == ::core::any::TypeId::of::<Self>() || <#base_type as #krate::Entity>::derives_from(type_id)
            }

            fn as_type(&self, type_id: ::core::any::TypeId) -> ::core::option::Option<&dyn ::core::any::Any> {
                if type_id == ::core::any::TypeId::of::<Self>() {
                    return ::core::option::Option::Some(self);
                }
                #krate::Entity::as_type(&self.#base, type_id)
            }

            fn as_type_mut(
                &mut self,
                type_id: ::core::any::TypeId,
            ) -> ::core::option::Option<&mut dyn ::core::any::Any> {
                if type_id == ::core::any::TypeId::of::<Self>() {
                    return ::core::option::Option::Some(self);
                }
                #krate::Entity::as_type_mut(&mut self.#base, type_id)
            }
        }
    });
    let items = quote! {
        type Root = #root;
        const OWN: #shape = #shape::new(#properties, #navigations);
        #subtree
        #as_base
    };

    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let base_impl = base_type.map(|base| {
        quote! {
            impl #impl_generics #krate::__private::DerivedEntity for #name #ty_generics #where_clause {
                type Base = #base;
            }
        }
    });
    let derived_impls = derived.iter().enumerate().map(|(position, ty)| {
        let before = derived[..position].iter().map(|ty| quote!(<#ty as #krate::Entity>::SUBTREE));
        quote! {
            impl #impl_generics #krate::__private::HasDerived<#ty> for #name #ty_generics #where_clause {
                const START: #shape = #entity::START.plus(#entity::OWN) #(.plus(#before))*;
            }
        }
    });
    let impls = quote!(#base_impl #(#derived_impls)*);
    Hierarchy { items, impls }
}

struct Hierarchy {
    items: TokenStream,
    impls: TokenStream,
}

/// Methods of the members of a type that others derive from.
fn type_tests(name: &Ident, generics: &TokenStream, krate: &Path) -> TokenStream {
    let entity = quote!(<#name #generics as #krate::Entity>);
    // The names of the parameters must not hide an entity type of the user.
    quote! {
        /// `a is Cat`: whether the entity is of type `__Derived`, or of one that
        /// derives from it.
        pub fn is<__Derived: #krate::Entity<Root = #entity::Root>>(self) -> #krate::Expression<__Scope, bool> {
            #krate::__private::is_type::<__Scope, __Derived>(self.__offset)
        }

        /// `(Cat)a`: the members of the type `__Derived`. They are the columns of the
        /// row, which are null for an entity that isn't one, unless another
        /// type shares the column or it has a default value.
        pub fn cast<__Derived: #krate::Entity<Root = #entity::Root>>(
            self,
        ) -> <__Derived as #krate::query::QueryElement>::Expressions<__Scope> {
            <__Derived as #krate::query::QueryElement>::expressions::<__Scope>(&mut { self.__offset })
        }

        /// `a as Cat`: the entity as the type `__Derived`, or null if it isn't one.
        pub fn as_type<__Derived: #krate::Entity<Root = #entity::Root>>(
            self,
        ) -> #krate::query::OptionalExpressions<__Scope, __Derived> {
            #krate::__private::as_type::<__Scope, __Derived>(self.__offset)
        }
    }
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
        } else if attr.path().is_ident("base") {
            return Err(syn::Error::new_spanned(attr, "`#[base]` belongs on the field that has the base type"));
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
fn indexes(
    attrs: &[Attribute],
    properties: &[Property<'_>],
    complex: &ComplexProperties<'_>,
    is_derived: bool,
    krate: &Path,
) -> syn::Result<Vec<TokenStream>> {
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
                    // The base type can have it, too. Then the compiler checks it.
                    if complex.name.contains(&name) {
                        return Err(syn::Error::new_spanned(
                            ident,
                            "an index can't have a complex property. For one of its properties, call `has_index` in \
                             `on_model_creating`",
                        ));
                    }
                    if !is_derived && !properties.iter().any(|p| p.name == name) {
                        return Err(syn::Error::new_spanned(ident, format!("there is no property `{name}`")));
                    }
                    if columns.contains(&ident) {
                        return Err(syn::Error::new_spanned(ident, "the index has this property already"));
                    }
                    columns.push(ident);
                }
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
            }
            if columns.is_empty() {
                return Err(input.error("expected the name of a property"));
            }
            let columns = columns.iter().map(|ident| {
                // `type` stands for the field `r#type`.
                let ident = match syn::parse_str::<Ident>(&ident.to_string()) {
                    Ok(_) => ident.clone(),
                    Err(_) => Ident::new_raw(&ident.to_string(), ident.span()),
                };
                quote_spanned!(ident.span()=>
                    #krate::__private::property_index::<Self, _>(<Self as #krate::Entity>::properties().#ident))
            });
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

pub(crate) fn property<'a>(field: &'a Field, ident: &'a Ident, krate: &Path) -> syn::Result<Property<'a>> {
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
        } else if path.is_ident("complex_type") {
            return Err(syn::Error::new_spanned(attr, "use `#[complex_property]` on the field"));
        } else if path.is_ident("owned") {
            return Err(syn::Error::new_spanned(attr, "`#[owned]` belongs on the struct of the owned type"));
        } else if path.is_ident("derived") {
            return Err(syn::Error::new_spanned(attr, "`#[derived(...)]` belongs on the struct"));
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
        } else if path.is_ident("owned") {
            return Err(syn::Error::new_spanned(attr, "`#[owned]` belongs on the struct of the owned type"));
        } else if let Some(name) = PROPERTY_ATTRIBUTES.iter().find(|name| path.is_ident(name)) {
            return Err(syn::Error::new_spanned(attr, format!("`#[{name}]` can't be used on a navigation")));
        }
    }
    let name = ident.unraw().to_string();
    Ok(Navigation(Property { ident, vis: &field.vis, ty: &field.ty, name, config }))
}
