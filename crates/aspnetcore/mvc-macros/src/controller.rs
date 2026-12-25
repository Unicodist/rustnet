//! What `#[api_controller]` writes.

use crate::template;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::parse::{Parse, ParseStream, Parser};
use syn::spanned::Spanned;
use syn::{
    Attribute, Error, Expr, FnArg, Ident, ImplItem, ImplItemFn, ItemImpl, LitInt, LitStr, Meta, Pat, Path, Result,
    ReturnType, Token, Type,
};

pub fn expand(arguments: TokenStream, item: TokenStream) -> TokenStream {
    let mut item: ItemImpl = match syn::parse2(item.clone()) {
        Ok(item) => item,
        Err(_) => {
            let message = "#[api_controller] goes on the `impl` block of the controller, not on its struct";
            let error = Error::new(Span::call_site(), message).into_compile_error();
            return quote!(#item #error);
        }
    };
    // The block stays also if something is wrong, so that there are no
    // errors about missing methods on top.
    let generated = generate(arguments, &mut item).unwrap_or_else(Error::into_compile_error);
    quote!(#item #generated)
}

/// Collects errors, to report them together.
#[derive(Default)]
struct Errors(Option<Error>);

impl Errors {
    fn add(&mut self, error: Error) {
        match &mut self.0 {
            Some(errors) => errors.combine(error),
            None => self.0 = Some(error),
        }
    }

    fn check<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|error| self.add(error)).ok()
    }
}

/// `[Route]` or `[HttpGet]` and the like.
struct RouteAttribute {
    /// `None` for `[Route]`, which leaves the methods alone.
    methods: Option<Vec<String>>,
    template: Option<LitStr>,
    name: Option<LitStr>,
    order: Option<LitInt>,
    span: Span,
}

/// The attributes that controllers and actions share.
#[derive(Default)]
struct Common {
    routes: Vec<RouteAttribute>,
    metadata: Vec<TokenStream>,
    /// Expressions of the type `Filter`.
    filters: Vec<TokenStream>,
    action_name: Option<LitStr>,
}

/// `"template"`, `name = value` and so on.
struct Arguments {
    positional: Vec<LitStr>,
    named: Vec<(Ident, Expr)>,
}

impl Parse for Arguments {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut arguments = Self { positional: Vec::new(), named: Vec::new() };
        while !input.is_empty() {
            if input.peek(LitStr) {
                arguments.positional.push(input.parse()?);
            } else {
                let name: Ident = input.parse()?;
                input.parse::<Token![=]>()?;
                arguments.named.push((name, input.parse()?));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(arguments)
    }
}

/// `filter` or `filter, order = value`.
fn filter<T: Parse + ToTokens>(attribute: &Attribute, krate: &TokenStream) -> Result<TokenStream> {
    let make = attribute.path();
    attribute.parse_args_with(|input: ParseStream<'_>| {
        let filter: T = input.parse()?;
        let mut arguments = Arguments { positional: Vec::new(), named: Vec::new() };
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
            arguments = input.parse()?;
        }
        let order = arguments.take::<Expr>("order")?;
        arguments.finish("a filter and `order`")?;
        let order = order.map(|order| quote!(, order = #order));
        // For the error if it isn't a filter.
        let span = Span::call_site().located_at(attribute.span());
        Ok(quote_spanned!(span=> #krate::#make!(#filter #order)))
    })
}

impl Arguments {
    fn of(attribute: &Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::Path(_) => Ok(Self { positional: Vec::new(), named: Vec::new() }),
            Meta::List(list) => list.parse_args(),
            Meta::NameValue(_) => Err(Error::new_spanned(attribute, "expected `(...)`")),
        }
    }

    fn take<T: Parse>(&mut self, name: &str) -> Result<Option<T>> {
        match self.named.iter().position(|(ident, _)| ident == name) {
            Some(index) => {
                let value = self.named.remove(index).1;
                syn::parse2(quote!(#value)).map(Some)
            }
            None => Ok(None),
        }
    }

    /// The only positional argument.
    fn take_text(&mut self) -> Option<LitStr> {
        if self.positional.is_empty() { None } else { Some(self.positional.remove(0)) }
    }

    fn finish(self, expected: &str) -> Result<()> {
        let extra = match (self.positional.first(), self.named.first()) {
            (Some(text), _) => text.span(),
            (None, Some((name, _))) => name.span(),
            (None, None) => return Ok(()),
        };
        Err(Error::new(extra, format!("unexpected argument; expected {expected}")))
    }
}

fn no_arguments(attribute: &Attribute) -> Result<()> {
    attribute.meta.require_path_only().map(|_| ())
}

impl Common {
    /// Takes this macro's attributes out of `attributes`.
    fn take(attributes: &mut Vec<Attribute>, krate: &TokenStream, errors: &mut Errors) -> Self {
        let mut common = Self::default();
        attributes.retain(|attribute| match common.add(attribute, krate) {
            Ok(known) => !known,
            Err(error) => {
                errors.add(error);
                false
            }
        });
        common
    }

    /// Whether the attribute is one of this macro's.
    fn add(&mut self, attribute: &Attribute, krate: &TokenStream) -> Result<bool> {
        let Some(name) = attribute.path().get_ident().map(Ident::to_string) else { return Ok(false) };
        let method = match name.as_str() {
            "http_get" => "GET",
            "http_post" => "POST",
            "http_put" => "PUT",
            "http_delete" => "DELETE",
            "http_patch" => "PATCH",
            "http_head" => "HEAD",
            "http_options" => "OPTIONS",
            "route" => {
                let mut arguments = Arguments::of(attribute)?;
                let template = arguments.take_text().ok_or_else(|| {
                    Error::new_spanned(attribute, "#[route] needs a template, such as #[route(\"api/[controller]\")]")
                })?;
                self.add_route(attribute, None, Some(template), arguments)?;
                return Ok(true);
            }
            "accept_verbs" => {
                let mut arguments = Arguments::of(attribute)?;
                let verbs: Vec<_> = std::mem::take(&mut arguments.positional);
                if verbs.is_empty() {
                    return Err(Error::new_spanned(attribute, "#[accept_verbs] needs methods, such as \"GET\""));
                }
                let verbs = verbs.iter().map(|verb| verb.value().to_ascii_uppercase()).collect();
                let template = arguments.take("route")?;
                self.add_route(attribute, Some(verbs), template, arguments)?;
                return Ok(true);
            }
            "action_name" => {
                self.action_name = Some(attribute.parse_args()?);
                return Ok(true);
            }
            "authorize" => {
                let mut arguments = Arguments::of(attribute)?;
                let mut policy = arguments.take::<Expr>("policy")?;
                if policy.is_none() {
                    policy = arguments.take_text().map(|policy| syn::parse_quote!(#policy));
                }
                let (roles, schemes) =
                    (arguments.take::<Expr>("roles")?, arguments.take::<Expr>("authentication_schemes")?);
                arguments.finish("a policy, `policy`, `roles` or `authentication_schemes`")?;
                let set = [("policy", policy), ("roles", roles), ("authentication_schemes", schemes)]
                    .into_iter()
                    .filter_map(|(field, value)| {
                        let field = Ident::new(field, Span::call_site());
                        value.map(|value| {
                            quote!(authorize.#field = ::core::option::Option::Some(::std::string::String::from(#value));)
                        })
                    });
                self.metadata.push(quote!({
                    #[allow(unused_mut)]
                    let mut authorize = #krate::http::AuthorizeAttribute::new();
                    #(#set)*
                    authorize
                }));
                return Ok(true);
            }
            "allow_anonymous" => {
                no_arguments(attribute)?;
                self.metadata.push(quote!(#krate::http::AllowAnonymousAttribute));
                return Ok(true);
            }
            "enable_cors" => {
                let mut arguments = Arguments::of(attribute)?;
                let mut policy = arguments.take::<Expr>("policy_name")?;
                if policy.is_none() {
                    policy = arguments.take_text().map(|policy| syn::parse_quote!(#policy));
                }
                arguments.finish("a policy or `policy_name`")?;
                self.metadata.push(match policy {
                    Some(policy) => quote!(#krate::http::EnableCorsAttribute::with_policy(#policy)),
                    None => quote!(#krate::http::EnableCorsAttribute::new()),
                });
                return Ok(true);
            }
            "disable_cors" => {
                no_arguments(attribute)?;
                self.metadata.push(quote!(#krate::http::DisableCorsAttribute));
                return Ok(true);
            }
            "tags" => {
                let mut arguments = Arguments::of(attribute)?;
                let tags = std::mem::take(&mut arguments.positional);
                arguments.finish("text")?;
                self.metadata.push(quote!(#krate::TagsMetadata(::std::vec![#(::std::string::String::from(#tags)),*])));
                return Ok(true);
            }
            "filter" => {
                self.filters.push(filter::<Expr>(attribute, krate)?);
                return Ok(true);
            }
            "type_filter" | "service_filter" => {
                self.filters.push(filter::<Type>(attribute, krate)?);
                return Ok(true);
            }
            "metadata" => {
                let value: Expr = attribute.parse_args()?;
                self.metadata.push(quote!(#value));
                return Ok(true);
            }
            _ => return Ok(false),
        };
        let mut arguments = Arguments::of(attribute)?;
        let template = arguments.take_text();
        self.add_route(attribute, Some(vec![method.to_owned()]), template, arguments)?;
        Ok(true)
    }

    fn add_route(
        &mut self,
        attribute: &Attribute,
        methods: Option<Vec<String>>,
        template: Option<LitStr>,
        mut arguments: Arguments,
    ) -> Result<()> {
        let (name, order) = (arguments.take("name")?, arguments.take("order")?);
        arguments.finish("a template, `name` or `order`")?;
        self.routes.push(RouteAttribute { methods, template, name, order, span: attribute.span() });
        Ok(())
    }
}

/// A route as `[HttpGet]` and `[Route]` on an action define it.
struct Selector<'a> {
    methods: Option<Vec<String>>,
    route: Option<&'a RouteAttribute>,
}

impl RouteAttribute {
    /// `IsSilentRouteAttribute`: whether it only gives methods.
    fn is_silent(&self) -> bool {
        self.template.is_none() && self.name.is_none() && self.order.is_none()
    }
}

/// `DefaultApplicationModelProvider.CreateSelectors`: every attribute with a
/// template, name or order is a route of its own. The methods of the others
/// apply to the `[Route]`s, or together make a route without a template.
fn selectors(routes: &[RouteAttribute]) -> Vec<Selector<'_>> {
    let mut silent_methods: Option<Vec<String>> = None;
    for route in routes.iter().filter(|route| route.is_silent()) {
        let methods = silent_methods.get_or_insert_default();
        for method in route.methods.iter().flatten() {
            if !methods.contains(method) {
                methods.push(method.clone());
            }
        }
    }
    let mut silent_is_used = silent_methods.is_none();
    let mut selectors = Vec::new();
    for route in routes.iter().filter(|route| !route.is_silent()) {
        let methods = match &route.methods {
            Some(methods) => Some(methods.clone()),
            None => {
                silent_is_used = true;
                silent_methods.clone()
            }
        };
        selectors.push(Selector { methods, route: Some(route) });
    }
    if !silent_is_used {
        selectors.push(Selector { methods: silent_methods, route: routes.iter().find(|route| route.is_silent()) });
    }
    selectors
}

fn crate_path() -> Result<Path> {
    for (package, suffix) in
        [("rustnet-aspnetcore-mvc", ""), ("rustnet-aspnetcore", ""), ("rustnet", "::microsoft::asp_net_core::mvc")]
    {
        match crate_name(package) {
            Ok(FoundCrate::Itself) => return syn::parse_str(&format!("::{}{suffix}", package.replace('-', "_"))),
            Ok(FoundCrate::Name(name)) => return syn::parse_str(&format!("::{name}{suffix}")),
            Err(_) => continue,
        }
    }
    Err(Error::new(
        Span::call_site(),
        "#[api_controller] needs a dependency on rustnet with the feature `aspnetcore`, rustnet-aspnetcore or \
         rustnet-aspnetcore-mvc (or set #[api_controller(crate = path)])",
    ))
}

fn controller_name(ty: &Type) -> Result<String> {
    let segment = match ty {
        Type::Path(path) => path.path.segments.last(),
        _ => None,
    };
    let segment = segment.ok_or_else(|| Error::new_spanned(ty, "a controller is a struct"))?;
    let name = unraw(&segment.ident);
    Ok(match name.strip_suffix("Controller") {
        Some(short) if !short.is_empty() => short.to_owned(),
        _ => name,
    })
}

fn unraw(ident: &Ident) -> String {
    let name = ident.to_string();
    name.strip_prefix("r#").map(str::to_owned).unwrap_or(name)
}

fn generate(arguments: TokenStream, item: &mut ItemImpl) -> Result<TokenStream> {
    let mut errors = Errors::default();
    let krate = (|input: ParseStream<'_>| {
        if input.is_empty() {
            return Ok(None);
        }
        input.parse::<Token![crate]>()?;
        input.parse::<Token![=]>()?;
        input.parse::<Path>().map(Some)
    })
    .parse2(arguments)
    .and_then(|path| path.map_or_else(crate_path, Ok));
    let krate = errors.check(krate).map_or_else(TokenStream::new, |path| quote!(#path::__mvc));

    let controller = Common::take(&mut item.attrs, &krate, &mut errors);
    if let Some((_, path, _)) = &item.trait_ {
        errors.add(Error::new_spanned(path, "#[api_controller] goes on an `impl` block of the type itself"));
    }
    if let Some(route) = controller.routes.iter().find(|route| route.methods.is_some()) {
        errors.add(Error::new(route.span, "this attribute goes on an action; a controller takes #[route(\"...\")]"));
    }
    if let Some(name) = &controller.action_name {
        errors.add(Error::new(name.span(), "#[action_name] goes on an action"));
    }
    let name = errors.check(controller_name(&item.self_ty)).unwrap_or_default();
    let actions: Vec<_> = item
        .items
        .iter_mut()
        .filter_map(|item| match item {
            ImplItem::Fn(function) => action(function, &controller, &name, &krate, &mut errors),
            _ => None,
        })
        .collect();
    if let Some(errors) = errors.0 {
        return Err(errors);
    }

    let ty = &item.self_ty;
    let filters = &controller.filters;
    let (generics, _, where_clause) = item.generics.split_for_impl();
    // Which types to use a generic controller with, only the program knows.
    let registration = item
        .generics
        .params
        .is_empty()
        .then(|| quote!(#krate::inventory::submit! { #krate::ControllerRegistration::of::<#ty>() }));
    let cfgs = item.attrs.iter().filter(|attribute| attribute.path().is_ident("cfg"));
    let cfgs: TokenStream = cfgs.map(|cfg| quote!(#cfg)).collect();
    let registration = registration.map(|registration| quote!(#cfgs #registration));
    Ok(quote! {
        #cfgs
        #[allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
        impl #generics #krate::IController for #ty #where_clause {
            const CONTROLLER_NAME: &'static str = #name;

            #[allow(unused_variables)]
            fn map_actions(routes: &#krate::ControllerRoutes<'_>) {
                #[allow(unused_imports)]
                use #krate::{
                    EndpointConventionBuilderExtensions as _, ReturnsOption as _, ReturnsResult as _,
                    ReturnsTryOption as _, ReturnsTryResult as _, ReturnsTryValue as _, ReturnsValue as _, ViaBindable as _, ViaValue as _,
                };
                // One instance for all actions, as in .NET.
                let controller_filters: ::std::vec::Vec<#krate::Filter> = ::std::vec![#(#filters),*];
                #(#actions)*
            }
        }
        #registration
    })
}

/// Takes the attributes off a method and, if it is an action, writes its
/// registration.
fn action(
    function: &mut ImplItemFn,
    controller: &Common,
    controller_name: &str,
    krate: &TokenStream,
    errors: &mut Errors,
) -> Option<TokenStream> {
    let common = Common::take(&mut function.attrs, krate, errors);
    let has_errors = errors.0.is_some();
    let parameters: Vec<_> = function.sig.inputs.iter_mut().filter_map(|input| parameter(input, errors)).collect();
    let signature = &function.sig;
    if common.routes.is_empty() {
        let is_annotated = common.action_name.is_some()
            || !common.metadata.is_empty()
            || !common.filters.is_empty()
            || parameters.iter().any(|parameter| parameter.is_annotated());
        if is_annotated && !has_errors {
            errors.add(Error::new_spanned(
                &signature.ident,
                "this method has attributes of an action but no route: add #[http_get], #[http_post], ... or #[route]",
            ));
        }
        return None;
    }

    if signature.receiver().is_none_or(|receiver| receiver.reference.is_none() || receiver.mutability.is_some()) {
        errors.add(Error::new_spanned(&signature.ident, "an action takes `&self`"));
    }
    if signature.generics.type_params().next().is_some() || signature.generics.const_params().next().is_some() {
        errors.add(Error::new_spanned(&signature.generics, "an action cannot be generic"));
    }

    let method = unraw(&signature.ident);
    let action_name = common.action_name.as_ref().map(LitStr::value).unwrap_or_else(|| template::action_name(&method));
    let mut templates = Vec::new();
    let mut routes = Vec::new();
    let prefixes: Vec<_> = match controller.routes.as_slice() {
        [] => vec![None],
        routes => routes.iter().map(Some).collect(),
    };
    for (index, &prefix) in prefixes.iter().enumerate() {
        for selector in selectors(&common.routes) {
            let own = selector.route;
            let is_rooted = own
                .and_then(|own| own.template.as_ref())
                .is_some_and(|template| template::is_rooted(&template.value()));
            // Such a route has nothing of the controller's, so it is one route
            // however many the controller has.
            let prefix = prefix.filter(|_| !is_rooted);
            if is_rooted && index > 0 {
                continue;
            }
            let texts = [prefix, own].map(|route| route.and_then(|route| route.template.as_ref()));
            if texts.iter().all(Option::is_none) {
                errors.add(Error::new(
                    own.map_or_else(|| signature.ident.span(), |route| route.span),
                    "this action has no route template: add one here, or #[route(\"api/[controller]\")] to the controller",
                ));
                continue;
            }
            let [prefix_text, own_text] = texts.map(|text| {
                text.and_then(|text| {
                    let replaced = template::replace_tokens(&text.value(), controller_name, &action_name);
                    errors.check(replaced.map_err(|message| Error::new(text.span(), message)))
                })
            });
            let template = template::combine(prefix_text.as_deref(), own_text.as_deref());
            let methods = option(selector.methods.map(|methods| quote!(&[#(#methods),*])));
            // The action's own name and order win.
            let either = |get: fn(&RouteAttribute) -> Option<TokenStream>| {
                option(own.and_then(get).or_else(|| prefix.and_then(get)))
            };
            let name = either(|route| route.name.as_ref().map(|name| quote!(#name)));
            let order = either(|route| route.order.as_ref().map(|order| quote!(#order)));
            routes.push(quote!(#krate::ActionRoute {
                template: #template, methods: #methods, name: #name, order: #order,
            }));
            templates.push(template);
        }
    }

    let route_parameters: Vec<_> =
        templates.iter().flat_map(|template| template::parameters(template)).map(str::to_lowercase).collect();
    let mut describe = Vec::new();
    let mut bind = Vec::new();
    let mut names = Vec::new();
    let mut types = Vec::new();
    for (index, parameter) in parameters.iter().enumerate() {
        let ty = &parameter.ty;
        if matches!(ty, Type::Reference(_) | Type::ImplTrait(_)) {
            errors.add(Error::new_spanned(ty, "an action takes owned values of a named type, such as `String`"));
            continue;
        }
        let in_route = route_parameters.contains(&parameter.name.to_lowercase());
        // Whether a struct takes the whole route, only its type says.
        if parameter.renamed && parameter.source == Some("Path") && !in_route {
            errors.add(Error::new(
                parameter.span,
                format!("the route of this action has no parameter `{}`", parameter.name),
            ));
        }
        let source = parameter.source.or(in_route.then_some("Path"));
        let source = option(source.map(|source| {
            let source = Ident::new(source, Span::call_site());
            quote!(#krate::BindingSource::#source)
        }));
        let via = match parameter.via() {
            Via::Value => quote!(#krate::Value),
            Via::Service => quote!(#krate::Service),
            Via::Type => quote!((&#krate::Parameter::<#ty>::NEW).via()),
        };
        let name = &parameter.name;
        let own_name = &parameter.own_name;
        let default = option(parameter.default.as_ref().map(|default| quote!(|| -> #ty { #default })));
        let variable = format_ident!("argument_{index}");
        describe.push(quote!(#via.describe::<#ty>(#name, #own_name, #source)));
        bind.push(quote!(let #variable = #via.bind::<#ty>(&mut binding, #index, #default).await?;));
        names.push(variable);
        types.push(ty);
    }
    // `(first, (second, ()))`
    let arguments = names.iter().rev().fold(quote!(()), |rest, name| quote!((#name, #rest)));
    let argument_types = types.iter().rev().fold(quote!(()), |rest, ty| quote!((#ty, #rest)));

    let filters = &common.filters;
    let metadata = controller.metadata.iter().chain(&common.metadata);
    let cfgs = function.attrs.iter().filter(|attribute| attribute.path().is_ident("cfg"));
    let function_name = &signature.ident;
    let awaited = signature.asyncness.map(|_| quote!(.await));
    // Else the compiler has a type to infer for `!`.
    let result = match &signature.output {
        ReturnType::Type(_, ty) if matches!(**ty, Type::Never(_)) => {
            errors.add(Error::new_spanned(ty, "an action returns something"));
            return None;
        }
        _ => quote!(let result = controller.#function_name(#(#names),*) #awaited;),
    };
    // Errors about what the action returns point at its type.
    let output = Span::call_site().located_at(match &signature.output {
        ReturnType::Type(_, ty) => ty.span(),
        ReturnType::Default => signature.ident.span(),
    });
    let into_result = quote_spanned!(output=> (&&&&&&#krate::Returned::by(&result)).via().into_result(result));
    Some(quote! {
        #(#cfgs)*
        routes.map_action(
            #krate::ActionDescriptor::new::<Self>(#action_name, #method, ::std::vec![#(#describe),*]),
            &[#(#routes),*],
            {
                #[allow(unused_mut)]
                let mut filters = ::core::clone::Clone::clone(&controller_filters);
                #(filters.push(#filters);)*
                filters
            },
            |endpoint| {
                #(endpoint.with_metadata(#metadata);)*
            },
            |request| async move {
                #[allow(unused_mut)]
                let mut binding = request.binding();
                #(#bind)*
                ::core::result::Result::Ok(match (#(#names,)*) {
                    (#(::core::option::Option::Some(#names),)*) => #krate::Bound::Arguments(#arguments),
                    #[allow(unreachable_patterns)]
                    _ => #krate::Bound::Refused(binding.refuse()?),
                })
            },
            |context, #arguments: #argument_types| async move {
                let controller = <Self as #krate::Injectable>::create(context.request_services())?;
                #result
                #into_result
            },
        );
    })
}

fn option(value: Option<TokenStream>) -> TokenStream {
    match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    }
}

/// A parameter of an action.
struct Parameter {
    /// Its name in the request.
    name: String,
    own_name: String,
    /// Whether an attribute gives the name.
    renamed: bool,
    ty: Type,
    /// The `BindingSource` that an attribute gives.
    source: Option<&'static str>,
    default: Option<Expr>,
    span: Span,
}

/// How a parameter binds.
enum Via {
    Value,
    Service,
    /// As its type says.
    Type,
}

impl Parameter {
    fn is_annotated(&self) -> bool {
        self.source.is_some() || self.default.is_some()
    }

    fn via(&self) -> Via {
        match self.source {
            Some("Services") => Via::Service,
            _ if self.is_annotated() => Via::Value,
            _ => Via::Type,
        }
    }
}

/// Takes the attributes off a parameter. `self` isn't one.
fn parameter(input: &mut FnArg, errors: &mut Errors) -> Option<Parameter> {
    let FnArg::Typed(input) = input else { return None };
    let span = input.pat.span();
    let own_name = match &*input.pat {
        Pat::Ident(pattern) => Some(unraw(&pattern.ident)),
        _ => None,
    };
    let mut parameter = Parameter {
        name: own_name.clone().unwrap_or_default(),
        own_name: own_name.clone().unwrap_or_default(),
        renamed: false,
        ty: (*input.ty).clone(),
        source: None,
        default: None,
        span,
    };
    input.attrs.retain(|attribute| match parameter.add(attribute) {
        Ok(known) => !known,
        Err(error) => {
            errors.add(error);
            false
        }
    });
    if own_name.is_none() && parameter.is_annotated() && !parameter.renamed && parameter.source != Some("Services") {
        errors.add(Error::new(span, "a parameter that binds by name needs a name"));
    }
    Some(parameter)
}

impl Parameter {
    fn add(&mut self, attribute: &Attribute) -> Result<bool> {
        let Some(name) = attribute.path().get_ident().map(Ident::to_string) else { return Ok(false) };
        let source = match name.as_str() {
            "from_route" => "Path",
            "from_query" => "Query",
            "from_header" => "Header",
            "from_body" => "Body",
            "from_services" => "Services",
            "default_value" => {
                self.default = Some(attribute.parse_args()?);
                return Ok(true);
            }
            _ => return Ok(false),
        };
        if self.source.is_some() {
            return Err(Error::new_spanned(attribute, "a parameter comes from one place"));
        }
        self.source = Some(source);
        if matches!(source, "Body" | "Services") {
            no_arguments(attribute)?;
        } else if let Meta::List(list) = &attribute.meta {
            let mut arguments = list.parse_args::<Arguments>()?;
            if let Some(name) = arguments.take::<LitStr>("name")? {
                self.name = name.value();
                self.renamed = true;
            }
            arguments.finish("`name`")?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(item: TokenStream) -> String {
        expand(quote!(crate = krate), item).to_string()
    }

    #[track_caller]
    fn fails(item: TokenStream, message: &str) {
        let output = output(item);
        assert!(output.contains("compile_error") && output.contains(message), "{output}");
    }

    #[test]
    fn mistakes() {
        fails(
            quote!(
                struct TodosController;
            ),
            "not on its struct",
        );
        fails(quote!(impl Trait for X { #[http_get("a")] fn a(&self) {} }), "of the type itself");
        fails(
            quote!(
                #[http_get]
                impl X {}
            ),
            "goes on an action",
        );
        fails(quote!(impl X { #[http_get] fn a(&self) {} }), "no route template");
        fails(quote!(impl X { #[http_get("a")] #[enable_cors("a", "b")] fn a(&self) {} }), "expected a policy");
        fails(quote!(impl X { #[http_get("a")] #[disable_cors("a")] fn a(&self) {} }), "unexpected token");
        fails(quote!(impl X { #[http_get("[area]")] fn a(&self) {} }), "unknown token");
        fails(quote!(impl X { #[http_get("a")] fn a() {} }), "takes `&self`");
        fails(quote!(impl X { #[http_get("a")] fn a(self) {} }), "takes `&self`");
        fails(quote!(impl X { #[http_get("a")] fn a<T>(&self) {} }), "cannot be generic");
        fails(quote!(impl X { #[http_get("a")] fn a(&self, b: &str) {} }), "owned values");
        fails(quote!(impl X { #[authorize] fn a(&self) {} }), "no route: add");
        fails(quote!(impl X { fn a(&self, #[from_body] b: B) {} }), "no route: add");
        fails(quote!(impl X { #[filter(F)] fn a(&self) {} }), "no route: add");
        fails(quote!(impl X { #[http_get("a")] #[filter(F, ordr = 1)] fn a(&self) {} }), "a filter and `order`");
        fails(quote!(impl X { #[http_get("a")] #[type_filter(1)] fn a(&self) {} }), "expected");
        fails(quote!(impl X { #[http_get("a", nme = "x")] fn a(&self) {} }), "unexpected argument");
        fails(
            quote!(impl X { #[http_get("a")] fn a(&self, #[from_route(name = "id")] x: u32) {} }),
            "no parameter `id`",
        );
        fails(quote!(impl X { #[http_get("a")] fn a(&self, #[from_query] #[from_body] x: u32) {} }), "one place");
        fails(quote!(impl X { #[http_get("a")] fn a(&self, #[from_query] (a, b): (u32, u32)) {} }), "needs a name");
    }

    #[test]
    fn plain_methods_stay() {
        let output = output(quote!(impl X { #[inline] fn a(&self) {} #[http_get("a")] #[inline] fn b(&self) {} }));
        assert!(!output.contains("compile_error") && !output.contains("http_get"), "{output}");
        assert_eq!(output.matches("map_action (").count(), 1);
        assert_eq!(output.matches("# [inline]").count(), 2);
    }

    #[test]
    fn selectors_are_those_of_dotnet() {
        let of = |item: TokenStream| {
            let mut function: ImplItemFn = syn::parse2(item).unwrap();
            let mut errors = Errors::default();
            let common = Common::take(&mut function.attrs, &TokenStream::new(), &mut errors);
            assert!(errors.0.is_none());
            let selectors = selectors(&common.routes).into_iter().map(|selector| {
                let template = selector.route.and_then(|route| route.template.as_ref()).map(LitStr::value);
                format!("{:?} {}", selector.methods.unwrap_or_default(), template.unwrap_or_default())
            });
            selectors.collect::<Vec<_>>()
        };
        assert_eq!(
            of(quote!(
                #[http_get]
                #[http_post]
                fn a(&self) {}
            )),
            [r#"["GET", "POST"] "#]
        );
        assert_eq!(
            of(quote!(
                #[http_get]
                #[route("x")]
                fn a(&self) {}
            )),
            [r#"["GET"] x"#]
        );
        assert_eq!(
            of(quote!(
                #[route("x")]
                fn a(&self) {}
            )),
            ["[] x"]
        );
        assert_eq!(
            of(quote!(
                #[http_get("a")]
                #[route("b")]
                #[http_post]
                fn a(&self) {}
            )),
            [r#"["GET"] a"#, r#"["POST"] b"#]
        );
        assert_eq!(
            of(quote!(
                #[http_get("a")]
                #[http_post]
                fn a(&self) {}
            )),
            [r#"["GET"] a"#, r#"["POST"] "#]
        );
        assert_eq!(
            of(quote!(
                #[accept_verbs("get", "head", route = "v")]
                fn a(&self) {}
            )),
            [r#"["GET", "HEAD"] v"#]
        );
    }
}
