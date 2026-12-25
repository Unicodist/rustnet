//! `JsonNamingPolicy`.

use std::fmt;
use std::sync::Arc;

/// `JsonNamingPolicy`: turns the name of a property into the one in the JSON
/// text.
#[derive(Clone)]
#[non_exhaustive]
pub enum JsonNamingPolicy {
    /// `CamelCase`: `unitCount`
    CamelCase,
    /// `SnakeCaseLower`: `unit_count`
    SnakeCaseLower,
    /// `SnakeCaseUpper`: `UNIT_COUNT`
    SnakeCaseUpper,
    /// `KebabCaseLower`: `unit-count`
    KebabCaseLower,
    /// `KebabCaseUpper`: `UNIT-COUNT`
    KebabCaseUpper,
    /// A policy of your own: what a class derived from `JsonNamingPolicy`
    /// does in `ConvertName`. Gets the name as serde has it. Made with
    /// [`custom`](Self::custom).
    Custom(Arc<dyn Fn(&str) -> String + Send + Sync>),
}

impl fmt::Debug for JsonNamingPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CamelCase => "CamelCase",
            Self::SnakeCaseLower => "SnakeCaseLower",
            Self::SnakeCaseUpper => "SnakeCaseUpper",
            Self::KebabCaseLower => "KebabCaseLower",
            Self::KebabCaseUpper => "KebabCaseUpper",
            Self::Custom(_) => "Custom(..)",
        })
    }
}

impl JsonNamingPolicy {
    /// A policy that calls `convert_name`.
    pub fn custom(convert_name: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        Self::Custom(Arc::new(convert_name))
    }

    /// `ConvertName(name)`, with the results of .NET. How the serializer
    /// treats the `snake_case` name of a Rust field is described in the
    /// [crate documentation](crate#property-names).
    ///
    /// ```
    /// use rustnet_text_json::JsonNamingPolicy;
    ///
    /// assert_eq!(JsonNamingPolicy::CamelCase.convert_name("URLValue"), "urlValue");
    /// assert_eq!(JsonNamingPolicy::SnakeCaseLower.convert_name("URLValue"), "url_value");
    /// ```
    pub fn convert_name(&self, name: &str) -> String {
        let mut out = String::with_capacity(name.len() + 4);
        self.append(name, false, &mut out);
        out
    }

    /// Appends the JSON name of a struct field.
    pub(crate) fn append_member_name(&self, name: &str, out: &mut String) {
        let is_snake_case = name.contains('_') && !name.contains(|c: char| c.is_uppercase());
        self.append(name, is_snake_case, out);
    }

    /// `words`: whether an underscore inside of the name separates words,
    /// which it doesn't in .NET.
    fn append(&self, name: &str, words: bool, out: &mut String) {
        match self {
            Self::CamelCase if words => join_words(name, out),
            Self::CamelCase => camel_case(name, out),
            Self::SnakeCaseLower => separate(name, words, '_', false, out),
            Self::SnakeCaseUpper => separate(name, words, '_', true, out),
            Self::KebabCaseLower => separate(name, words, '-', false, out),
            Self::KebabCaseUpper => separate(name, words, '-', true, out),
            Self::Custom(convert) => out.push_str(&convert(name)),
        }
    }
}

/// `char.ToLowerInvariant`, which never makes more than one character.
fn lower(c: char) -> char {
    let mut mapped = c.to_lowercase();
    match (mapped.next(), mapped.next()) {
        (Some(only), None) => only,
        _ => c,
    }
}

/// `char.ToUpperInvariant`
pub(crate) fn upper(c: char) -> char {
    let mut mapped = c.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(only), None) => only,
        _ => c,
    }
}

/// `JsonCamelCaseNamingPolicy`: lowers the first capital, or all but the last
/// one of several.
fn camel_case(name: &str, out: &mut String) {
    let mut chars = name.chars().peekable();
    let mut first = true;
    while let Some(&c) = chars.peek() {
        if !c.is_uppercase() {
            break;
        }
        chars.next();
        match chars.peek() {
            Some(next) if !first && !next.is_uppercase() => {
                out.push(if *next == ' ' { lower(c) } else { c });
                break;
            }
            _ => out.push(lower(c)),
        }
        first = false;
    }
    out.extend(chars);
}

/// `unit_count` to `unitCount`.
fn join_words(name: &str, out: &mut String) {
    let words = name.trim_start_matches('_');
    out.push_str(&name[..name.len() - words.len()]);
    let mut chars = words.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&next) if c == '_' && next.is_alphanumeric() => {
                out.push(upper(next));
                chars.next();
            }
            _ => out.push(c),
        }
    }
}

/// `JsonSeparatorNamingPolicy.ConvertNameCore`
fn separate(name: &str, words: bool, separator: char, to_upper: bool, out: &mut String) {
    #[derive(PartialEq)]
    enum State {
        NotStarted,
        Uppercase,
        LowercaseOrDigit,
        Space,
    }
    let mut state = State::NotStarted;
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_uppercase() {
            let is_new_word = match state {
                State::NotStarted => false,
                State::LowercaseOrDigit | State::Space => true,
                State::Uppercase => chars.peek().is_some_and(|next| next.is_lowercase()),
            };
            if is_new_word {
                out.push(separator);
            }
            out.push(if to_upper { c } else { lower(c) });
            state = State::Uppercase;
        } else if c.is_lowercase() || c.is_numeric() {
            if state == State::Space {
                out.push(separator);
            }
            out.push(if to_upper { upper(c) } else { c });
            state = State::LowercaseOrDigit;
        } else if c == ' ' || (words && c == '_' && chars.peek().is_some_and(|next| next.is_alphanumeric())) {
            if state != State::NotStarted {
                state = State::Space;
            } else if c == '_' {
                out.push(c);
            }
        } else {
            out.push(c);
            state = State::NotStarted;
        }
    }
}
