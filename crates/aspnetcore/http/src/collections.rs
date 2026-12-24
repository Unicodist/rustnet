//! `QueryCollection` and `RouteValueDictionary`.

use crate::values::{self, ValueSource};
use rustnet_system::Result;
use serde::de::DeserializeOwned;
use std::sync::Arc;

/// `IQueryCollection`: the parsed query string. Names ignore case and may
/// repeat.
///
/// ```
/// use rustnet_aspnetcore_http::QueryCollection;
///
/// let query = QueryCollection::parse("?q=caf%C3%A9+au+lait&tag=a&TAG=b");
/// assert_eq!(query.get("Q"), Some("café au lait"));
/// assert_eq!(query.get_values("tag"), ["a", "b"]);
/// ```
#[derive(Debug, Clone, Default)]
pub struct QueryCollection {
    pairs: Vec<(String, String)>,
}

impl QueryCollection {
    /// Parses a query string, with or without its leading `?`.
    pub fn parse(query: &str) -> Self {
        let query = query.strip_prefix('?').unwrap_or(query);
        let pairs = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                (decode_component(name), decode_component(value))
            })
            .collect();
        Self { pairs }
    }

    /// `query[key]`: the first value.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs.iter().find(|(name, _)| values::eq_ignore_case(name, key)).map(|(_, value)| value.as_str())
    }

    /// Every value of `key`, in order.
    pub fn get_values(&self, key: &str) -> Vec<&str> {
        self.pairs.iter().filter(|(name, _)| values::eq_ignore_case(name, key)).map(|(_, v)| v.as_str()).collect()
    }

    /// `ContainsKey(key)`
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// The number of `name=value` pairs.
    pub fn count(&self) -> usize {
        self.pairs.len()
    }

    /// The pairs in the order they appear.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.pairs.iter().map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// Reads the query into a `serde` type: a struct whose fields are the
    /// parameters (matched ignoring case; `Option` fields may be missing,
    /// `Vec` fields take every value), or a map.
    ///
    /// ```
    /// # use rustnet_aspnetcore_http::QueryCollection;
    /// #[derive(serde::Deserialize)]
    /// struct Paging { page: Option<u32>, size: u32, tag: Vec<String> }
    ///
    /// let paging: Paging = QueryCollection::parse("SIZE=20&tag=a&tag=b").bind()?;
    /// assert_eq!((paging.page, paging.size, paging.tag.len()), (None, 20, 2));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn bind<T: DeserializeOwned>(&self) -> Result<T> {
        values::from_pairs(ValueSource::Query, self.pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect())
    }
}

/// Decodes a query component: `+` is a space, and malformed escapes stay.
fn decode_component(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if !bytes.iter().any(|b| matches!(b, b'%' | b'+')) {
        return raw.to_owned();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => match crate::path::hex_pair(bytes, i + 1) {
                Some(b) => {
                    out.push(b);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `RouteValueDictionary`: the values routing took from the path, such as
/// `id` for `/orders/{id}`. Names ignore case.
#[derive(Debug, Clone, Default)]
pub struct RouteValueDictionary {
    values: Vec<(Arc<str>, String)>,
}

impl RouteValueDictionary {
    /// An empty dictionary; it does not allocate.
    pub const fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// `values[key]`
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().find(|(name, _)| values::eq_ignore_case(name, key)).map(|(_, value)| value.as_str())
    }

    /// `ContainsKey(key)`
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// `values[key] = value`
    pub fn set(&mut self, key: impl Into<Arc<str>>, value: impl Into<String>) {
        let key = key.into();
        match self.values.iter_mut().find(|(name, _)| values::eq_ignore_case(name, &key)) {
            Some((_, existing)) => *existing = value.into(),
            None => self.values.push((key, value.into())),
        }
    }

    /// `Remove(key)`
    pub fn remove(&mut self, key: &str) -> Option<String> {
        let index = self.values.iter().position(|(name, _)| values::eq_ignore_case(name, key))?;
        Some(self.values.remove(index).1)
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.values.len()
    }

    /// The names and values.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.values.iter().map(|(name, value)| (&**name, value.as_str()))
    }
}
