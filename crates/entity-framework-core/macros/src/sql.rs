//! `sql!`

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, LitStr, Token};

use crate::find_crate;

/// `"text", value, ...`
pub struct Input {
    text: LitStr,
    values: Punctuated<Expr, Token![,]>,
}

impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let text = input.parse()?;
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
        Ok(Self { text, values: Punctuated::parse_terminated(input)? })
    }
}

pub fn expand(input: Input) -> syn::Result<TokenStream> {
    let krate = find_crate().ok_or_else(|| {
        syn::Error::new(Span::call_site(), "`sql!` needs a dependency on rustnet-entity-framework-core or rustnet")
    })?;
    let Input { text, values } = input;
    let error = |message: &str| syn::Error::new(text.span(), message);
    let sql = text.value();
    let mut arguments: Vec<Expr> = Vec::new();
    // The places of the values after the text among the arguments.
    let values: Vec<Expr> = values.into_iter().collect();
    let mut places: Vec<Option<usize>> = vec![None; values.len()];
    let mut next_value = 0;
    let mut format = String::new();
    let mut rest = sql.as_str();
    while let Some(index) = rest.find(['{', '}']) {
        format.push_str(&rest[..index]);
        let brace = &rest[index..=index];
        rest = &rest[index + 1..];
        if let Some(after) = rest.strip_prefix(brace) {
            format.push_str(brace);
            format.push_str(brace);
            rest = after;
            continue;
        }
        if brace == "}" {
            return Err(error("a `}` without a `{` before it. Write `}}` for a brace that is part of the SQL"));
        }
        let end = closing_brace(rest)
            .ok_or_else(|| error("a `{` without a `}` after it. Write `{{` for a brace that is part of the SQL"))?;
        let content = rest[..end].trim();
        rest = &rest[end + 1..];
        if format.ends_with('\'') && rest.starts_with('\'') {
            return Err(error(&format!(
                "`'{{{content}}}'` would be a text and not a parameter. Remove the quotes: the value is sent \
                 separately, and needs none"
            )));
        }
        let position = match content.parse::<usize>() {
            Ok(position) => Some(position),
            Err(_) if content.is_empty() => {
                next_value += 1;
                Some(next_value - 1)
            }
            Err(_) => None,
        };
        let argument = match position {
            Some(position) => {
                let value = values.get(position).ok_or_else(|| {
                    error(&format!("there is no value for `{{{content}}}`: {} follow the text", values.len()))
                })?;
                *places[position].get_or_insert_with(|| {
                    arguments.push(value.clone());
                    arguments.len() - 1
                })
            }
            None => {
                let expression = LitStr::new(content, text.span()).parse::<Expr>().map_err(|e| {
                    error(&format!(
                        "`{content}` isn't an expression: {e}. A format such as `:?` isn't possible, because the value \
                         is sent as it is"
                    ))
                })?;
                match arguments.iter().position(|a| *a == expression && matches!(a, Expr::Path(_))) {
                    Some(position) => position,
                    None => {
                        arguments.push(expression);
                        arguments.len() - 1
                    }
                }
            }
        };
        format.push_str(&format!("{{{argument}}}"));
    }
    format.push_str(rest);
    if let Some(unused) = places.iter().position(Option::is_none) {
        return Err(syn::Error::new_spanned(&values[unused], "the SQL has no `{}` for this value"));
    }
    let format = LitStr::new(&format, text.span());
    Ok(quote! {
        #krate::FormattableSql::__new(
            #format,
            ::std::vec![#(#krate::__private::SqlArgument::to_sql_argument(&(#arguments))),*],
        )
    })
}

/// The end of the expression at the start of `text`, which can have braces and
/// texts of its own.
fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut is_text = false;
    let mut characters = text.char_indices();
    while let Some((index, c)) = characters.next() {
        match c {
            '\\' if is_text => drop(characters.next()),
            '"' => is_text = !is_text,
            '{' if !is_text => depth += 1,
            '}' if !is_text && depth == 0 => return Some(index),
            '}' if !is_text => depth -= 1,
            _ => {}
        }
    }
    None
}
