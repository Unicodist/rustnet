//! Binds strings from the route, query string and headers to `serde` types,
//! the way .NET's `TryParse`-based parameter binding does.

use crate::{StatusCodes, bad_http_request_exception};
use rustnet_system::{Exception, Result};
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::forward_to_deserialize_any;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;

/// Compares names like `StringComparison.OrdinalIgnoreCase`.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() || b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

/// A name that is equal for names [`eq_ignore_case`] says are equal.
fn fold_case(name: &str) -> Cow<'_, str> {
    if !name.is_ascii() {
        // An ASCII name never equals one that isn't.
        let upper: String = name.chars().flat_map(char::to_uppercase).collect();
        return Cow::Owned(if upper.is_ascii() { format!("\u{0}{upper}") } else { upper });
    }
    if name.bytes().any(|byte| byte.is_ascii_lowercase()) {
        Cow::Owned(name.to_ascii_uppercase())
    } else {
        Cow::Borrowed(name)
    }
}

/// Where values come from: names the source in errors and picks the rule
/// for matching a field to a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum ValueSource {
    /// The route values.
    Route,
    /// The query string.
    Query,
    /// The request headers; a field `user_agent` matches `User-Agent`.
    Header,
}

impl ValueSource {
    fn description(self) -> &'static str {
        match self {
            Self::Route => "route",
            Self::Query => "query string",
            Self::Header => "header",
        }
    }

    fn matches(self, field: &str, name: &str) -> bool {
        match self {
            Self::Header => {
                let fold = |b: u8| if b == b'_' { b'-' } else { b.to_ascii_lowercase() };
                field.len() == name.len() && field.bytes().zip(name.bytes()).all(|(a, b)| fold(a) == fold(b))
            }
            _ => eq_ignore_case(field, name),
        }
    }
}

/// A failed binding: the client's fault, or a type that can't bind this way.
///
/// rustnet-system knows this type by its path: `DateTime`, `Decimal` and the
/// like parse with ASP.NET Core's styles if this is the error.
#[derive(Debug)]
struct BindError {
    message: String,
    /// The handler asks for something the source can't provide.
    unsupported: bool,
    problem: Problem,
}

/// What is wrong with a value, for messages like those of MVC.
#[derive(Debug, Default)]
enum Problem {
    #[default]
    Other,
    Missing(String),
    Invalid {
        name: String,
        value: String,
    },
}

/// Why [`from_values`] or [`from_fields`] failed.
#[doc(hidden)]
#[derive(Debug)]
pub enum BindFailure {
    /// There is no value.
    Missing {
        /// The parameter or field.
        name: String,
    },
    /// The value doesn't parse.
    Invalid {
        /// The parameter or field.
        name: String,
        /// What the client sent.
        value: String,
    },
    /// The type refused the value for its own reason.
    Refused(String),
    /// The application's mistake.
    Unsupported(Exception),
}

impl de::Error for BindError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self { message: message.to_string(), unsupported: false, problem: Problem::Other }
    }

    fn missing_field(field: &'static str) -> Self {
        missing(field)
    }
}

impl BindError {
    fn unsupported(message: &str) -> Self {
        Self { message: message.to_owned(), unsupported: true, problem: Problem::Other }
    }

    fn into_failure(self) -> BindFailure {
        if self.unsupported {
            return BindFailure::Unsupported(Exception::invalid_operation(self.message));
        }
        match self.problem {
            Problem::Missing(name) => BindFailure::Missing { name },
            Problem::Invalid { name, value } => BindFailure::Invalid { name, value },
            Problem::Other => BindFailure::Refused(self.message),
        }
    }

    fn into_exception(self, source: ValueSource) -> Exception {
        if self.unsupported {
            return Exception::invalid_operation(self.message);
        }
        let message = if self.message.starts_with("Required parameter") {
            format!("{} from {}.", self.message, source.description())
        } else {
            self.message
        };
        bad_http_request_exception(message, StatusCodes::STATUS_400_BAD_REQUEST)
    }
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BindError {}

/// Binds named values to a struct or map.
#[doc(hidden)]
pub fn from_pairs<T: DeserializeOwned>(source: ValueSource, pairs: Vec<(&str, &str)>) -> Result<T> {
    T::deserialize(Pairs { source, pairs, matched: None }).map_err(|e| e.into_exception(source))
}

/// Binds route values: structs and maps by name; other types take the
/// route's parameters in order, starting at `next`.
#[doc(hidden)]
pub fn from_route<T: DeserializeOwned>(parameters: &[(&str, Option<&str>)], next: &mut usize) -> Result<T> {
    T::deserialize(Route { parameters, next }).map_err(|e| e.into_exception(ValueSource::Route))
}

/// Binds named values to a struct or map as MVC does: a scalar takes the first
/// value of its name. Also tells whether there was a value for any field.
#[doc(hidden)]
pub fn from_fields<T: DeserializeOwned>(
    source: ValueSource,
    pairs: Vec<(&str, &str)>,
) -> (Result<T, BindFailure>, bool) {
    let matched = Cell::new(false);
    let bound = T::deserialize(Pairs { source, pairs, matched: Some(&matched) });
    (bound.map_err(BindError::into_failure), matched.get())
}

/// Binds the values of one parameter as MVC does: a blank value is none, a
/// scalar takes the first value of a query and all of a header, and a list in
/// a header is separated by commas. `is_list` says that `T` is a list, or an
/// `Option` of one.
#[doc(hidden)]
pub fn from_values<T: DeserializeOwned>(
    source: ValueSource,
    name: &str,
    values: &[&str],
    is_list: bool,
) -> Result<T, BindFailure> {
    T::deserialize(Named { source, name, values, is_list }).map_err(BindError::into_failure)
}

struct Named<'v, 'a> {
    source: ValueSource,
    name: &'v str,
    values: &'v [&'a str],
    is_list: bool,
}

impl Named<'_, '_> {
    /// Whether there is nothing to bind.
    fn is_blank(&self) -> bool {
        match self.source {
            _ if self.is_list => self.values.iter().all(|value| value.trim().is_empty()),
            ValueSource::Header => self.values.iter().all(|value| value.trim().is_empty()),
            _ => self.values.first().is_none_or(|value| value.trim().is_empty()),
        }
    }

    fn scalar<R>(self, bind: impl FnOnce(Values<'_, '_>) -> Result<R, BindError>) -> Result<R, BindError> {
        if self.values.is_empty() {
            return Err(missing(self.name));
        }
        bind(Values { name: self.name, values: self.values, first_only: self.source != ValueSource::Header })
    }
}

macro_rules! bind_scalar {
    ($($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
            self.scalar(|values| values.$method(visitor))
        })*
    };
}

macro_rules! bind_text {
    ($($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
            if self.is_blank() {
                return Err(missing(self.name));
            }
            self.scalar(|values| values.$method(visitor))
        })*
    };
}

impl<'de> de::Deserializer<'de> for Named<'_, '_> {
    type Error = BindError;

    bind_scalar! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64 deserialize_bytes deserialize_byte_buf deserialize_unit deserialize_map
        deserialize_identifier deserialize_ignored_any
    }

    bind_text! { deserialize_char deserialize_str deserialize_string }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        if self.is_blank() { visitor.visit_none() } else { visitor.visit_some(self) }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        if self.source != ValueSource::Header {
            return visitor.visit_seq(Elements { name: self.name, values: self.values.iter() });
        }
        let items: Vec<&str> = self.values.iter().flat_map(|value| comma_separated(value)).collect();
        visitor.visit_seq(Elements { name: self.name, values: items.iter() })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, BindError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, BindError> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.scalar(|values| values.deserialize_struct(name, fields, visitor))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.scalar(|values| values.deserialize_enum(name, variants, visitor))
    }
}

/// `GetCommaSeparatedValues`: the items of a header, without the quotes
/// around them. A comma between quotes doesn't separate.
fn comma_separated(value: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    value
        .split(move |c: char| {
            quoted ^= c == '"';
            c == ',' && !quoted
        })
        .map(str::trim)
        .map(|item| item.strip_prefix('"').and_then(|item| item.strip_suffix('"')).unwrap_or(item))
        .filter(|item| !item.is_empty())
}

struct Pairs<'m, 'a> {
    source: ValueSource,
    pairs: Vec<(&'a str, &'a str)>,
    /// Binds as MVC does, and is set if a field has a value.
    matched: Option<&'m Cell<bool>>,
}

impl<'a> Pairs<'_, 'a> {
    /// The distinct names, each with all its values. `fields` renames them
    /// to the struct's fields and drops the others.
    fn group(self, fields: Option<&'static [&'static str]>) -> Grouped<'a> {
        let mut groups: Vec<(&'a str, Vec<&'a str>)> = Vec::new();
        // The client chooses how many names there are: don't search them
        // one by one.
        let mut indexes: HashMap<Cow<'a, str>, usize> = HashMap::with_capacity(self.pairs.len().min(64));
        for (name, value) in self.pairs {
            let name = match fields {
                Some(fields) => match fields.iter().find(|field| self.source.matches(field, name)) {
                    Some(field) => *field,
                    None => continue,
                },
                None => name,
            };
            match indexes.entry(fold_case(name)) {
                Entry::Occupied(index) => groups[*index.get()].1.push(value),
                Entry::Vacant(index) => {
                    index.insert(groups.len());
                    groups.push((name, vec![value]));
                }
            }
        }
        if let Some(matched) = self.matched {
            matched.set(!groups.is_empty());
        }
        let first_only = self.matched.is_some() && self.source != ValueSource::Header;
        Grouped { groups: groups.into_iter(), current: None, first_only }
    }
}

struct Grouped<'a> {
    groups: std::vec::IntoIter<(&'a str, Vec<&'a str>)>,
    current: Option<(&'a str, Vec<&'a str>)>,
    first_only: bool,
}

impl<'de> MapAccess<'de> for Grouped<'_> {
    type Error = BindError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, BindError> {
        self.current = self.groups.next();
        match &self.current {
            Some((name, _)) => seed.deserialize((*name).into_deserializer()).map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, BindError> {
        let (name, values) = self.current.take().ok_or_else(|| de::Error::custom("value requested before key"))?;
        seed.deserialize(Values { name, values: &values, first_only: self.first_only })
    }
}

macro_rules! refuse {
    ($message:expr; $($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, BindError> {
            Err(BindError::unsupported($message))
        })*
    };
}

const PAIRS_NEED_NAMES: &str = "FromQuery and FromHeader bind a struct whose fields name the parameters (or a map), \
     not a single value: declare `#[derive(Deserialize)] struct Query { page: i32 }`.";

impl<'de> de::Deserializer<'de> for Pairs<'_, '_> {
    type Error = BindError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_map(self.group(None))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_map(self.group(Some(fields)))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    refuse! { PAIRS_NEED_NAMES;
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128 deserialize_f32
        deserialize_f64 deserialize_char deserialize_str deserialize_string deserialize_bytes deserialize_byte_buf
        deserialize_seq
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, BindError> {
        Err(BindError::unsupported(PAIRS_NEED_NAMES))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        _visitor: V,
    ) -> Result<V::Value, BindError> {
        Err(BindError::unsupported(PAIRS_NEED_NAMES))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, BindError> {
        Err(BindError::unsupported(PAIRS_NEED_NAMES))
    }

    forward_to_deserialize_any! { map unit_struct identifier ignored_any }
}

/// The values of one name. A scalar sees them joined with commas, like
/// `StringValues.ToString()`, or only the first.
struct Values<'v, 'a> {
    name: &'v str,
    values: &'v [&'a str],
    first_only: bool,
}

impl<'a> Values<'_, 'a> {
    fn text(&self) -> Cow<'a, str> {
        match self.values {
            [one] => Cow::Borrowed(one),
            [first, ..] if self.first_only => Cow::Borrowed(first),
            many => Cow::Owned(many.join(",")),
        }
    }

    fn failed(&self, type_name: &str) -> BindError {
        let value = self.text().into_owned();
        BindError {
            message: format!("Failed to bind parameter \"{type_name} {}\" from \"{value}\".", self.name),
            unsupported: false,
            problem: Problem::Invalid { name: self.name.to_owned(), value },
        }
    }
}

/// The name of `T` if it is one of rustnet's own types (`DateTime`), for
/// the error message. By name, because the visitors' value types
/// aren't `'static`.
fn system_type<T>() -> Option<&'static str> {
    let name = std::any::type_name::<T>();
    let name = name.strip_prefix("rustnet_system::").or_else(|| name.strip_prefix("rustnet_uri::"))?;
    name.rsplit("::").next()
}

macro_rules! parse_values {
    ($($method:ident $visit:ident $t:ty,)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
            match self.text().trim().parse::<$t>() {
                Ok(value) => visitor.$visit(value),
                Err(_) => Err(self.failed(stringify!($t))),
            }
        })*
    };
}

impl<'de> de::Deserializer<'de> for Values<'_, '_> {
    type Error = BindError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        let Some(name) = system_type::<V::Value>() else {
            return visitor.visit_str(&self.text());
        };
        visitor.visit_str(&self.text()).map_err(|_: BindError| self.failed(name))
    }

    parse_values! {
        deserialize_i8 visit_i8 i8,
        deserialize_i16 visit_i16 i16,
        deserialize_i32 visit_i32 i32,
        deserialize_i64 visit_i64 i64,
        deserialize_i128 visit_i128 i128,
        deserialize_u8 visit_u8 u8,
        deserialize_u16 visit_u16 u16,
        deserialize_u32 visit_u32 u32,
        deserialize_u64 visit_u64 u64,
        deserialize_u128 visit_u128 u128,
        deserialize_f32 visit_f32 f32,
        deserialize_f64 visit_f64 f64,
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        let text = self.text();
        match text.trim() {
            t if t.eq_ignore_ascii_case("true") => visitor.visit_bool(true),
            t if t.eq_ignore_ascii_case("false") => visitor.visit_bool(false),
            _ => Err(self.failed("bool")),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_seq(Elements { name: self.name, values: self.values.iter() })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, BindError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.deserialize_seq(visitor)
    }

    /// `Enum.TryParse(value, ignoreCase: true)` for enums without data.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        let text = self.text();
        match variants.iter().find(|variant| eq_ignore_case(variant, text.trim())) {
            Some(variant) => visitor.visit_enum((*variant).into_deserializer()),
            None => Err(self.failed(name)),
        }
    }

    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct map struct identifier ignored_any
    }
}

struct Elements<'v, 'a> {
    name: &'v str,
    values: std::slice::Iter<'v, &'a str>,
}

impl<'de> SeqAccess<'de> for Elements<'_, '_> {
    type Error = BindError;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, BindError> {
        let Some(value) = self.values.next() else { return Ok(None) };
        seed.deserialize(Values { name: self.name, values: std::slice::from_ref(value), first_only: false }).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.values.len())
    }
}

struct Route<'r, 'a> {
    parameters: &'r [(&'a str, Option<&'a str>)],
    next: &'r mut usize,
}

impl<'a> Route<'_, 'a> {
    fn take(&mut self) -> Result<(&'a str, Option<&'a str>), BindError> {
        let parameter = self.parameters.get(*self.next).ok_or_else(|| {
            BindError::unsupported(&format!(
                "The handler takes more FromRoute values than the route has parameters ({}).",
                self.parameters.len()
            ))
        })?;
        *self.next += 1;
        Ok(*parameter)
    }

    fn pairs(self) -> Pairs<'static, 'a> {
        *self.next = self.parameters.len();
        let pairs = self.parameters.iter().filter_map(|(name, value)| Some((*name, (*value)?))).collect();
        Pairs { source: ValueSource::Route, pairs, matched: None }
    }
}

macro_rules! take_one {
    ($($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, BindError> {
            let (name, value) = self.take()?;
            match value {
                Some(value) => Values { name, values: &[value], first_only: false }.$method(visitor),
                None => Err(missing(name)),
            }
        })*
    };
}

fn missing(name: &str) -> BindError {
    BindError {
        message: format!("Required parameter \"{name}\" was not provided"),
        unsupported: false,
        problem: Problem::Missing(name.to_owned()),
    }
}

impl<'de> de::Deserializer<'de> for Route<'_, '_> {
    type Error = BindError;

    take_one! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64 deserialize_char deserialize_str deserialize_string deserialize_bytes
        deserialize_byte_buf deserialize_identifier
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        match self.parameters.get(*self.next) {
            Some((_, None)) => {
                *self.next += 1;
                visitor.visit_none()
            }
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        let (parameter, value) = self.take()?;
        match value {
            Some(value) => Values { name: parameter, values: &[value], first_only: false }
                .deserialize_enum(name, variants, visitor),
            None => Err(missing(parameter)),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, BindError> {
        self.pairs().deserialize_struct(name, fields, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        self.pairs().deserialize_any(visitor)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        let remaining = self.parameters.len().saturating_sub(*self.next);
        visitor.visit_seq(RouteElements { route: self, remaining })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_seq(RouteElements { route: self, remaining: len })
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, BindError> {
        visitor.visit_seq(RouteElements { route: self, remaining: len })
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, BindError> {
        visitor.visit_unit()
    }
}

struct RouteElements<'r, 'a> {
    route: Route<'r, 'a>,
    remaining: usize,
}

impl<'de> SeqAccess<'de> for RouteElements<'_, '_> {
    type Error = BindError;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, BindError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        seed.deserialize(Route { parameters: self.route.parameters, next: self.route.next }).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BadHttpRequestExceptionExt;
    use rustnet_system::ExceptionKind;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    enum Sort {
        NewestFirst,
        Price,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Id(u64);

    #[derive(Debug, Deserialize)]
    struct Search {
        q: String,
        page: Option<i32>,
        #[serde(default)]
        tag: Vec<Id>,
        sort: Option<Sort>,
        #[serde(default)]
        exact: bool,
    }

    fn query(pairs: &[(&str, &str)]) -> Result<Search> {
        from_pairs(ValueSource::Query, pairs.to_vec())
    }

    #[test]
    fn a_struct_binds_by_name() {
        let s = query(&[("Q", "a b"), ("PAGE", " 2 "), ("tag", "1"), ("tag", "2"), ("sort", "NEWESTFIRST"), ("x", "")])
            .unwrap();
        assert_eq!((s.q.as_str(), s.page, s.sort, s.exact), ("a b", Some(2), Some(Sort::NewestFirst), false));
        assert_eq!(s.tag, [Id(1), Id(2)]);
        assert!(query(&[("q", ""), ("exact", "True")]).unwrap().exact);
        assert_eq!(query(&[("q", "a"), ("q", "b")]).unwrap().q, "a,b");
    }

    #[test]
    fn bad_values_are_bad_requests() {
        let error = query(&[("q", ""), ("page", "x")]).unwrap_err();
        assert_eq!(error.message(), "Failed to bind parameter \"i32 page\" from \"x\".");
        assert_eq!(error.bad_request_status_code(), Some(400));
        let error = query(&[]).unwrap_err();
        assert_eq!(error.message(), "Required parameter \"q\" was not provided from query string.");
        assert!(query(&[("q", ""), ("sort", "size")]).unwrap_err().message().contains("\"Sort sort\""));
        assert!(query(&[("q", ""), ("page", "1"), ("page", "2")]).is_err());
    }

    #[test]
    fn a_nameless_type_is_the_applications_mistake() {
        let error = from_pairs::<i32>(ValueSource::Query, vec![("a", "1")]).unwrap_err();
        assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
    }

    #[test]
    fn headers_match_dashes() {
        #[derive(Deserialize)]
        struct Headers {
            x_request_id: u32,
        }
        let h: Headers = from_pairs(ValueSource::Header, vec![("x-request-id", "7")]).unwrap();
        assert_eq!(h.x_request_id, 7);
    }

    #[test]
    fn route_values_bind_in_order_or_by_name() {
        let parameters = [("customer", Some("ann")), ("id", Some("7")), ("format", None)];
        let mut next = 0;
        let (customer, id): (String, Id) = from_route(&parameters, &mut next).unwrap();
        assert_eq!((customer.as_str(), id), ("ann", Id(7)));
        assert_eq!(from_route::<Option<String>>(&parameters, &mut next).unwrap(), None);
        assert_eq!(next, 3);
        assert!(from_route::<i32>(&parameters, &mut next).unwrap_err().bad_request_status_code().is_none());

        #[derive(Deserialize)]
        struct Order {
            id: i32,
            format: Option<String>,
        }
        let order: Order = from_route(&parameters, &mut 0).unwrap();
        assert_eq!((order.id, order.format), (7, None));
        let error = from_route::<String>(&parameters, &mut 2).unwrap_err();
        assert_eq!(error.message(), "Required parameter \"format\" was not provided from route.");
    }

    #[test]
    fn one_parameter_binds_like_mvc() {
        use ValueSource::{Header, Query, Route};
        fn bind<T: DeserializeOwned>(source: ValueSource, values: &[&str]) -> Result<T, String> {
            from_values(source, "p", values, false).map_err(|failure| match failure {
                BindFailure::Missing { name } => format!("missing {name}"),
                BindFailure::Invalid { name, value } => format!("invalid {name} '{value}'"),
                other => format!("{other:?}"),
            })
        }
        assert_eq!(bind::<i32>(Query, &["1", "x"]), Ok(1));
        assert_eq!(bind::<i32>(Query, &[]), Err("missing p".into()));
        assert_eq!(bind::<i32>(Query, &[""]), Err("invalid p ''".into()));
        assert_eq!(bind::<i32>(Route, &["x"]), Err("invalid p 'x'".into()));
        assert_eq!(bind::<Option<i32>>(Query, &[]), Ok(None));
        assert_eq!(bind::<Option<i32>>(Query, &[" "]), Ok(None));
        assert_eq!(bind::<Option<i32>>(Query, &["x"]), Err("invalid p 'x'".into()));
        assert_eq!(bind::<String>(Query, &[" "]), Err("missing p".into()));
        assert_eq!(bind::<Option<String>>(Query, &[""]), Ok(None));
        assert_eq!(bind::<Sort>(Query, &["PRICE"]), Ok(Sort::Price));
        assert_eq!(bind::<Id>(Query, &["5"]), Ok(Id(5)));
        assert_eq!(bind::<Vec<i32>>(Query, &[]), Ok(vec![]));
        assert_eq!(bind::<Vec<i32>>(Query, &["1", "2"]), Ok(vec![1, 2]));
        assert_eq!(bind::<Vec<i32>>(Query, &["1", "z"]), Err("invalid p 'z'".into()));
        assert_eq!(bind::<String>(Header, &["a, b", "c"]), Ok("a, b,c".into()));
        let items: Vec<String> = bind(Header, &["a, \"b, c\"", ",d"]).unwrap();
        assert_eq!(items, ["a", "b, c", "d"]);
    }

    #[test]
    fn a_struct_binds_like_mvc() {
        let bind = |pairs: &[(&str, &str)]| from_fields::<Search>(ValueSource::Query, pairs.to_vec());
        let (search, matched) = bind(&[("q", "a"), ("q", "b"), ("tag", "1"), ("tag", "2")]);
        let search = search.unwrap();
        assert_eq!((search.q.as_str(), search.tag.len(), matched), ("a", 2, true));
        let (missing, matched) = bind(&[("other", "a")]);
        assert!(matches!(missing, Err(BindFailure::Missing { name }) if name == "q") && !matched);
    }

    #[test]
    fn many_names_group_quickly() {
        let names: Vec<String> = (0..50_000).map(|i| format!("n{i}")).collect();
        let pairs = names.iter().map(|name| (name.as_str(), "1")).collect();
        let started = std::time::Instant::now();
        let map: std::collections::HashMap<String, String> = from_pairs(ValueSource::Query, pairs).unwrap();
        assert_eq!(map.len(), names.len());
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());

        let map: std::collections::HashMap<String, Vec<String>> =
            from_pairs(ValueSource::Query, vec![("Tag", "a"), ("tAG", "b"), ("é", "c"), ("É", "d")]).unwrap();
        assert_eq!((map["Tag"].len(), map["é"].len()), (2, 2));
    }

    /// The expected values are what .NET 10 binds.
    #[test]
    fn system_types() {
        use rustnet_system::{
            DateOnly, DateTime, DateTimeKind, DateTimeOffset, DayOfWeek, Decimal, Guid, TimeOnly, TimeSpan, Version,
            decimal,
        };
        use rustnet_uri::Uri;

        fn bind<T: DeserializeOwned>(text: &str) -> Result<T> {
            from_route(&[("value", Some(text))], &mut 0)
        }
        let utc =
            |hour, minute| DateTime::new_hms(2026, 12, 24, hour, minute, 0).unwrap().specify_kind(DateTimeKind::Utc);

        for (text, expected) in [("2026-12-24T10:32Z", utc(10, 32)), ("2026-12-24T10:32+05:45", utc(4, 47))] {
            let value: DateTime = bind(text).unwrap();
            assert_eq!((value, value.kind()), (expected, DateTimeKind::Utc), "{text}");
        }
        for text in ["2026-12-24T10:32", " 12/24/2026 10:32 "] {
            let value: DateTime = bind(text).unwrap();
            assert_eq!((value.ticks(), value.kind()), (utc(10, 32).ticks(), DateTimeKind::Unspecified), "{text}");
        }
        let value: DateTimeOffset = bind("2026-12-24T10:32").unwrap();
        assert_eq!((value.utc_date_time(), value.total_offset_minutes()), (utc(10, 32), 0));
        let value: DateTimeOffset = bind("2026-12-24T10:32+05:45").unwrap();
        assert_eq!((value.utc_date_time(), value.total_offset_minutes()), (utc(4, 47), 345));

        assert_eq!(bind::<Decimal>("1,234.50").unwrap().to_string(), "1234.50");
        assert_eq!(
            bind::<Decimal>("-0.1234567890123456789012345678").unwrap(),
            decimal!(-0.1234567890123456789012345678)
        );
        assert!(bind::<Decimal>("1e3").is_err());
        assert_eq!(bind::<Option<DateOnly>>("2026-12-24").unwrap(), Some(DateOnly::new(2026, 12, 24).unwrap()));
        assert_eq!(bind::<TimeOnly>("2:30 PM").unwrap(), TimeOnly::new_hm(14, 30).unwrap());
        assert_eq!(bind::<TimeSpan>("1.02:03:04").unwrap(), TimeSpan::from_dhms(1, 2, 3, 4));
        assert_eq!(bind::<Guid>("{00000000-0000-0000-0000-000000000000}").unwrap(), Guid::EMPTY);
        assert_eq!(bind::<Version>("1.2").unwrap(), Version::new(1, 2).unwrap());
        assert_eq!(bind::<DayOfWeek>("friday").unwrap(), DayOfWeek::Friday);
        assert_eq!(bind::<Uri>("https://example.com").unwrap(), "https://example.com");

        #[derive(Deserialize)]
        struct Query {
            day: Vec<DateOnly>,
        }
        let query: Query = from_pairs(ValueSource::Query, vec![("day", "2026-12-24"), ("day", "2026-12-25")]).unwrap();
        assert_eq!(query.day.len(), 2);

        // serde buffers the values of flattened types.
        #[derive(Deserialize)]
        struct Range {
            from: DateTimeOffset,
            at: DateTime,
            min: Decimal,
        }
        #[derive(Deserialize)]
        struct Flattened {
            #[serde(flatten)]
            range: Range,
        }
        let bind_flattened = |min| {
            let pairs = vec![("from", "2026-12-24T10:32"), ("at", "2026-12-24T10:32+05:45"), ("min", min)];
            from_pairs::<Flattened>(ValueSource::Query, pairs)
        };
        let range = bind_flattened("1,234.50").unwrap().range;
        assert_eq!((range.from.utc_date_time(), range.from.total_offset_minutes()), (utc(10, 32), 0));
        assert_eq!((range.at, range.at.kind()), (utc(4, 47), DateTimeKind::Utc));
        assert_eq!(range.min, decimal!(1234.50));
        assert!(bind_flattened("1e3").is_err());

        for (error, name) in [
            (bind::<Guid>("x").unwrap_err(), "Guid"),
            (bind::<DateTime>("x").unwrap_err(), "DateTime"),
            (bind::<Decimal>("x").unwrap_err(), "Decimal"),
            (bind::<DayOfWeek>("x").unwrap_err(), "DayOfWeek"),
        ] {
            assert_eq!(error.message(), format!("Failed to bind parameter \"{name} value\" from \"x\"."));
        }
    }
}
