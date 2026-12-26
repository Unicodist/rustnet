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
        match open_quote(&format) {
            Some('\'') => {
                return Err(error(&format!(
                    "`{{{content}}}` is inside of `'...'`, where it would be a part of the text and not a parameter. \
                     Remove the quotes: the value is sent separately, and needs none. For a pattern, put the whole \
                     text into the value, such as `LIKE {{format!(\"%{{term}}%\")}}`"
                )));
            }
            Some(_) => {
                return Err(error(&format!(
                    "`{{{content}}}` is inside of `\"...\"`, but the name of a table or column can't be a parameter"
                )));
            }
            None => {}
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

/// The quote of the text or name in which this start of SQL ends. Knows
/// comments, and texts such as `E'\''` and `$$...$$`.
fn open_quote(sql: &str) -> Option<char> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut rest = sql;
    // The word right before, which can be the `E` of a text.
    let mut word = "";
    while let Some(first) = rest.chars().next() {
        let after = &rest[first.len_utf8()..];
        let last_word = std::mem::take(&mut word);
        rest = match first {
            '\'' if last_word.eq_ignore_ascii_case("e") => {
                let mut is_escaped = false;
                let end = after.find(|c| {
                    let is_end = c == '\'' && !is_escaped;
                    is_escaped = c == '\\' && !is_escaped;
                    is_end
                });
                let Some(end) = end.map(|end| &after[end + 1..]) else { return Some(first) };
                // `''` doesn't end it.
                if end.starts_with('\'') {
                    word = "e";
                }
                end
            }
            '\'' | '"' => match after.find(first) {
                Some(end) => &after[end + 1..],
                None => return Some(first),
            },
            '-' if after.starts_with('-') => &after[after.find('\n').unwrap_or(after.len())..],
            '/' if after.starts_with('*') => after[1..].find("*/").map_or("", |end| &after[end + 3..]),
            '$' => {
                let tag = after.find(|c| !is_word(c)).unwrap_or(after.len());
                match after[tag..].strip_prefix('$') {
                    Some(text) => text.split_once(&rest[..tag + 2]).map_or("", |(_, end)| end),
                    None => after,
                }
            }
            c if is_word(c) => {
                let (this, end) = rest.split_at(rest.find(|c| !is_word(c) && c != '$').unwrap_or(rest.len()));
                word = this;
                end
            }
            _ => after,
        };
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_quotes_that_are_open() {
        let texts = ["'", "a = '%", "'a''", "''''a'b", r"E'\'", r"e'a''\' ", "/* ' */ '", "-- '\n'", "$a$ ' $a$ '"];
        for sql in texts {
            assert_eq!(open_quote(sql), Some('\''), "{sql}");
        }
        for sql in ["\"", "SELECT 'a' AS \"a'"] {
            assert_eq!(open_quote(sql), Some('"'), "{sql}");
        }
        for sql in [
            "",
            "a = ",
            "'a''b' ",
            r"'\' ",
            r"E'\'' ",
            r"E'a''\'' ",
            r"E'\\' ",
            "-- it's",
            "/* it's */ a - b / c",
            "$$ it's $$ $1 ",
            "$tag$ it's $$ $tag$",
            "$$ it's",
            "\"it's\" + ",
            "é'x' ",
        ] {
            assert_eq!(open_quote(sql), None, "{sql}");
        }
    }
}
