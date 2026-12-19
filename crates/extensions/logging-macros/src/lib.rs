//! Compile-time message templates for rustnet logging.
//!
//! Use the macros through `rustnet-extensions-logging-abstractions` (or
//! `rustnet`), which wrap them: `log_information!`, `log!`, `begin_scope!`
//! and `#[logger_message]`.

mod template;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, FnArg, Ident, LitStr, Pat, Path, Token, Type, parse_macro_input};

/// The leading `$crate, level,` the wrapper macros pass.
struct Header {
    krate: TokenStream2,
    level: Expr,
}

impl Header {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        // `$crate` arrives as an identifier-like token; take tokens up to the comma.
        let mut krate = TokenStream2::new();
        while !input.peek(Token![,]) {
            let tt: proc_macro2::TokenTree = input.parse()?;
            krate.extend([tt]);
        }
        input.parse::<Token![,]>()?;
        let level: Expr = input.parse()?;
        input.parse::<Token![,]>()?;
        Ok(Self { krate, level })
    }
}

/// `logger, [event_id = e,] [exception = e,] "template", args...`
struct LogCall {
    header: Header,
    logger: Expr,
    event_id: Option<Expr>,
    exception: Option<Expr>,
    template: LitStr,
    args: Vec<Expr>,
}

fn parse_options(input: ParseStream<'_>, event_id: &mut Option<Expr>, exception: &mut Option<Expr>) -> syn::Result<()> {
    while input.peek(Ident) && input.peek2(Token![=]) && !input.peek2(Token![==]) {
        let name: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        let value: Expr = input.parse()?;
        input.parse::<Token![,]>()?;
        let slot = match name.to_string().as_str() {
            "event_id" => &mut *event_id,
            "exception" => &mut *exception,
            _ => return Err(syn::Error::new(name.span(), "expected `event_id = ...` or `exception = ...`")),
        };
        if slot.is_some() {
            return Err(syn::Error::new(name.span(), format!("`{name}` is given twice")));
        }
        *slot = Some(value);
    }
    Ok(())
}

fn parse_template_and_args(input: ParseStream<'_>) -> syn::Result<(LitStr, Vec<Expr>)> {
    let template: LitStr = input.parse().map_err(|e| {
        syn::Error::new(e.span(), "expected a string literal message template, like \"Order {OrderId} placed\"")
    })?;
    let mut args = Vec::new();
    while !input.is_empty() {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        args.push(input.parse()?);
    }
    Ok((template, args))
}

impl Parse for LogCall {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let header = Header::parse(input)?;
        let logger: Expr = input.parse()?;
        input.parse::<Token![,]>()?;
        let (mut event_id, mut exception) = (None, None);
        parse_options(input, &mut event_id, &mut exception)?;
        let (template, args) = parse_template_and_args(input)?;
        Ok(Self { header, logger, event_id, exception, template, args })
    }
}

/// The compiled template: a static plus the argument expressions in hole order.
struct CompiledTemplate {
    definition: TokenStream2,
    args: Vec<Expr>,
}

fn compile_template(krate: &TokenStream2, lit: &LitStr, args: Vec<Expr>) -> syn::Result<CompiledTemplate> {
    let text = lit.value();
    let parsed =
        template::parse(&text).map_err(|e| syn::Error::new(lit.span(), format!("invalid message template: {e}")))?;
    let args = if args.is_empty() && !parsed.holes.is_empty() {
        // Like `format!`, capture variables named by the holes.
        parsed
            .holes
            .iter()
            .map(|h| match syn::parse_str::<Ident>(&h.name_text) {
                Ok(_) => {
                    let ident = Ident::new(&h.name_text, lit.span());
                    Ok(syn::parse_quote!(#ident))
                }
                Err(_) => Err(syn::Error::new(
                    lit.span(),
                    format!(
                        "hole `{{{}}}` has no argument; pass arguments by position, or name a variable in scope",
                        h.name_text
                    ),
                )),
            })
            .collect::<syn::Result<Vec<Expr>>>()?
    } else {
        if args.len() != parsed.holes.len() {
            return Err(syn::Error::new(
                lit.span(),
                format!(
                    "the template has {} hole(s) but {} argument(s) were given; holes take arguments by position",
                    parsed.holes.len(),
                    args.len()
                ),
            ));
        }
        args
    };
    let span = |(s, e): (u32, u32)| quote!(#krate::__private::TextSpan::new(#s, #e));
    let holes = parsed.holes.iter().map(|h| {
        let name = span(h.name);
        let alignment = h.alignment;
        let format = match h.format {
            Some(f) => {
                let f = span(f);
                quote!(::core::option::Option::Some(#f))
            }
            None => quote!(::core::option::Option::None),
        };
        quote!(#krate::__private::TemplateHole::new(#name, #alignment, #format))
    });
    let segments = parsed.segments.iter().map(|s| match *s {
        template::Segment::Literal(a, b) => {
            let sp = span((a, b));
            quote!(#krate::__private::TemplateSegment::Literal(#sp))
        }
        template::Segment::Hole(i) => quote!(#krate::__private::TemplateSegment::Hole(#i)),
    });
    let definition = quote! {
        static __RUSTNET_TEMPLATE: #krate::MessageTemplate<'static> =
            #krate::MessageTemplate::from_parts(#lit, &[#(#holes),*], &[#(#segments),*]);
    };
    Ok(CompiledTemplate { definition, args })
}

/// Binds the arguments by reference in one `match`, so temporaries live
/// for the whole call, then builds the value array.
fn capture_values(krate: &TokenStream2, args: &[Expr], body: TokenStream2) -> TokenStream2 {
    let names: Vec<Ident> = (0..args.len()).map(|i| format_ident!("__rustnet_arg{}", i)).collect();
    let values = names.iter().map(|n| quote_spanned!(n.span()=> (&&&#krate::__private::Wrap(#n)).__log_value()));
    quote! {
        match (#(&(#args),)*) {
            (#(#names,)*) => {
                #[allow(unused_imports)]
                use #krate::__private::{ViaToLogValue as _, ViaDisplay as _, ViaDebug as _};
                let __rustnet_values = [#(#values),*];
                #body
            }
        }
    }
}

fn expand_log(call: LogCall) -> syn::Result<TokenStream2> {
    let krate = &call.header.krate;
    let level = &call.header.level;
    let logger = &call.logger;
    let compiled = compile_template(krate, &call.template, call.args)?;
    let definition = &compiled.definition;
    let event_id = match &call.event_id {
        Some(e) => quote!(#krate::EventId::from(#e)),
        None => quote!(#krate::EventId::from_id(0)),
    };
    let exception = match &call.exception {
        Some(e) => quote!(#krate::__private::AsLogException::as_log_exception(&(#e))),
        None => quote!(::core::option::Option::None),
    };
    let body = quote! {
        #krate::ILogger::log(
            __rustnet_logger,
            __rustnet_level,
            #event_id,
            &#krate::FormattedLogValues::new(__RUSTNET_TEMPLATE, &__rustnet_values),
            #exception,
        );
    };
    let capture = capture_values(krate, &compiled.args, body);
    Ok(quote! {{
        let __rustnet_level: #krate::LogLevel = #level;
        if #krate::__private::level_enabled_statically(__rustnet_level) {
            let __rustnet_logger = &(#logger);
            if #krate::ILogger::is_enabled(__rustnet_logger, __rustnet_level) {
                #definition
                #capture
            }
        }
    }})
}

/// Implementation of `log!` and `log_trace!` ... `log_critical!`.
#[doc(hidden)]
#[proc_macro]
pub fn __log(input: TokenStream) -> TokenStream {
    let call = parse_macro_input!(input as LogCall);
    expand_log(call).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// `$crate, logger, "template", args...`
struct ScopeCall {
    krate: TokenStream2,
    logger: Expr,
    template: LitStr,
    args: Vec<Expr>,
}

impl Parse for ScopeCall {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut krate = TokenStream2::new();
        while !input.peek(Token![,]) {
            let tt: proc_macro2::TokenTree = input.parse()?;
            krate.extend([tt]);
        }
        input.parse::<Token![,]>()?;
        let logger: Expr = input.parse()?;
        input.parse::<Token![,]>()?;
        let (template, args) = parse_template_and_args(input)?;
        Ok(Self { krate, logger, template, args })
    }
}

/// Implementation of `begin_scope!`.
#[doc(hidden)]
#[proc_macro]
pub fn __begin_scope(input: TokenStream) -> TokenStream {
    let call = parse_macro_input!(input as ScopeCall);
    let krate = &call.krate;
    let logger = &call.logger;
    let compiled = match compile_template(krate, &call.template, call.args) {
        Ok(c) => c,
        Err(e) => return e.into_compile_error().into(),
    };
    let definition = &compiled.definition;
    let body = quote! {
        #krate::ILogger::begin_scope(
            &(#logger),
            ::std::sync::Arc::new(#krate::OwnedFormattedLogValues::from_static(&__RUSTNET_TEMPLATE, &__rustnet_values)),
        )
    };
    let capture = capture_values(krate, &compiled.args, body);
    quote!({
        #definition
        #capture
    })
    .into()
}

/// `#[logger_message(...)]` arguments.
struct LoggerMessageArgs {
    krate: Option<Path>,
    event_id: Option<Expr>,
    event_name: Option<LitStr>,
    level: Option<Expr>,
    message: Option<LitStr>,
    skip_enabled_check: bool,
}

impl Parse for LoggerMessageArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut args = LoggerMessageArgs {
            krate: None,
            event_id: None,
            event_name: None,
            level: None,
            message: None,
            skip_enabled_check: false,
        };
        // `crate = path` overrides the path to the logging abstractions.
        if input.peek(Token![crate]) {
            input.parse::<Token![crate]>()?;
            input.parse::<Token![=]>()?;
            args.krate = Some(input.parse()?);
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        let items = Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated(input)?;
        for item in items {
            let key = item.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            let value = item.value;
            match key.as_str() {
                "event_id" => args.event_id = Some(value),
                "event_name" => args.event_name = Some(lit_str(&value)?),
                "level" => args.level = Some(value),
                "message" => args.message = Some(lit_str(&value)?),
                "skip_enabled_check" => {
                    args.skip_enabled_check = match &value {
                        Expr::Lit(syn::ExprLit { lit: syn::Lit::Bool(b), .. }) => b.value,
                        _ => return Err(syn::Error::new(value.span(), "expected `true` or `false`")),
                    }
                }
                _ => {
                    return Err(syn::Error::new(
                        item.path.span(),
                        "expected `event_id`, `event_name`, `level`, `message` or `skip_enabled_check`",
                    ));
                }
            }
        }
        Ok(args)
    }
}

fn lit_str(expr: &Expr) -> syn::Result<LitStr> {
    match expr {
        Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Ok(s.clone()),
        _ => Err(syn::Error::new(expr.span(), "expected a string literal")),
    }
}

fn normalize(name: &str) -> String {
    name.chars().filter(|c| *c != '_').flat_map(char::to_lowercase).collect()
}

fn is_named(ty: &Type, name: &str) -> bool {
    let ty = match ty {
        Type::Reference(r) => &*r.elem,
        other => other,
    };
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == name))
}

fn default_crate_path() -> syn::Result<TokenStream2> {
    use proc_macro_crate::{FoundCrate, crate_name};
    let candidates: [(&str, &str); 3] = [
        ("rustnet-extensions-logging-abstractions", ""),
        ("rustnet-extensions-logging", "::abstractions"),
        ("rustnet", "::microsoft::extensions::logging"),
    ];
    for (package, suffix) in candidates {
        let base = match crate_name(package) {
            Ok(FoundCrate::Itself) => package.replace('-', "_"),
            Ok(FoundCrate::Name(name)) => name,
            Err(_) => continue,
        };
        return syn::parse_str::<Path>(&format!("::{base}{suffix}")).map(|p| quote!(#p));
    }
    Err(syn::Error::new(
        Span::call_site(),
        "#[logger_message] needs a dependency on rustnet-extensions-logging-abstractions, \
         rustnet-extensions-logging or rustnet (or set `crate = path`)",
    ))
}

/// `[LoggerMessage]`: generates a logging method from a signature, with the
/// template checked and parsed at compile time. See the abstractions crate
/// for the full description.
#[proc_macro_attribute]
pub fn logger_message(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as LoggerMessageArgs);
    let func = parse_macro_input!(item as syn::ForeignItemFn);
    expand_logger_message(args, func).unwrap_or_else(syn::Error::into_compile_error).into()
}

fn expand_logger_message(args: LoggerMessageArgs, func: syn::ForeignItemFn) -> syn::Result<TokenStream2> {
    let krate = match &args.krate {
        Some(p) => quote!(#p),
        None => default_crate_path()?,
    };
    let message = args
        .message
        .clone()
        .ok_or_else(|| syn::Error::new(func.sig.ident.span(), "#[logger_message] needs `message = \"...\"`"))?;
    let mut params = func.sig.inputs.iter().map(|arg| match arg {
        FnArg::Typed(pt) => match &*pt.pat {
            Pat::Ident(pi) => Ok((pi.ident.clone(), (*pt.ty).clone())),
            other => Err(syn::Error::new(other.span(), "parameters must be plain names")),
        },
        FnArg::Receiver(r) => Err(syn::Error::new(
            r.span(),
            "#[logger_message] functions take the logger as their first parameter, not self",
        )),
    });
    let (logger, _) =
        params.next().ok_or_else(|| syn::Error::new(func.sig.span(), "the first parameter must be the logger"))??;
    let mut level = args.level.clone();
    let mut exception: Option<Ident> = None;
    let mut template_params: Vec<Ident> = Vec::new();
    for p in params {
        let (name, ty) = p?;
        if is_named(&ty, "LogLevel") && level.is_none() {
            level = Some(syn::parse_quote!(#name));
        } else if is_named(&ty, "Exception") && exception.is_none() {
            exception = Some(name);
        } else {
            template_params.push(name);
        }
    }
    let level = level
        .ok_or_else(|| syn::Error::new(func.sig.span(), "give `level = LogLevel::...` or a `LogLevel` parameter"))?;
    let parsed = template::parse(&message.value())
        .map_err(|e| syn::Error::new(message.span(), format!("invalid message template: {e}")))?;
    // .NET matches holes to parameters by name, ignoring case.
    let mut ordered: Vec<Expr> = Vec::new();
    for hole in &parsed.holes {
        let wanted = normalize(&hole.name_text);
        let found = template_params.iter().find(|p| normalize(&p.to_string()) == wanted).ok_or_else(|| {
            syn::Error::new(
                message.span(),
                format!(
                    "hole `{{{}}}` matches no parameter (names match ignoring case and underscores)",
                    hole.name_text
                ),
            )
        })?;
        ordered.push(syn::parse_quote!(#found));
    }
    for p in &template_params {
        let n = normalize(&p.to_string());
        if !parsed.holes.iter().any(|h| normalize(&h.name_text) == n) {
            return Err(syn::Error::new(p.span(), format!("parameter `{p}` is not used by the message template")));
        }
    }
    let compiled = compile_template(&krate, &message, ordered)?;
    let definition = &compiled.definition;
    let event_id = match (&args.event_id, &args.event_name) {
        (Some(id), Some(name)) => quote!(#krate::EventId::new(#id, #name)),
        (Some(id), None) => quote!(#krate::EventId::from_id(#id)),
        (None, Some(name)) => quote!(#krate::EventId::new(0, #name)),
        (None, None) => quote!(#krate::EventId::from_id(0)),
    };
    let exception = match &exception {
        Some(e) => quote!(#krate::__private::AsLogException::as_log_exception(&#e)),
        None => quote!(::core::option::Option::None),
    };
    let body = quote! {
        #krate::ILogger::log(
            &#logger,
            __rustnet_level,
            #event_id,
            &#krate::FormattedLogValues::new(__RUSTNET_TEMPLATE, &__rustnet_values),
            #exception,
        );
    };
    let capture = capture_values(&krate, &compiled.args, body);
    let enabled = if args.skip_enabled_check {
        quote!(true)
    } else {
        quote!(#krate::ILogger::is_enabled(&#logger, __rustnet_level))
    };
    let attrs = &func.attrs;
    let vis = &func.vis;
    let sig = &func.sig;
    Ok(quote! {
        #(#attrs)*
        #[inline]
        #vis #sig {
            let __rustnet_level: #krate::LogLevel = #level;
            if #krate::__private::level_enabled_statically(__rustnet_level) && #enabled {
                #definition
                #capture
            }
        }
    })
}
