//! `CookieCollection`.

use std::ops::Index;

use super::Cookie;

/// `CookieCollection`: a list of cookies in which each one (by name, domain
/// and path) appears once.
///
/// ```
/// use rustnet_net_http::{Cookie, CookieCollection};
///
/// let mut cookies = CookieCollection::new();
/// cookies.add(Cookie::new("id", "1")?);
/// cookies.add(Cookie::new("ID", "2")?); // replaces the first
/// assert_eq!(cookies.count(), 1);
/// assert_eq!(cookies.get_by_name("id").unwrap().value(), "2");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct CookieCollection {
    list: Vec<Cookie>,
}

impl CookieCollection {
    /// `new CookieCollection()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `Add(cookie)`: replaces a cookie with the same name, domain and path.
    pub fn add(&mut self, cookie: Cookie) {
        match self.index_of(&cookie) {
            Some(i) => self.list[i] = cookie,
            None => self.list.push(cookie),
        }
    }

    /// `Add(cookies)`
    pub fn add_collection(&mut self, cookies: CookieCollection) {
        self.extend(cookies);
    }

    /// Appends without looking for the same cookie: requests can match one
    /// name on several paths, and send them all.
    pub(super) fn push(&mut self, cookie: Cookie) {
        self.list.push(cookie);
    }

    fn index_of(&self, cookie: &Cookie) -> Option<usize> {
        self.list.iter().position(|c| c.is_same(cookie))
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// `Contains(cookie)`: one with the same name, domain and path.
    pub fn contains(&self, cookie: &Cookie) -> bool {
        self.index_of(cookie).is_some()
    }

    /// `Remove(cookie)`: whether there was one with the same name, domain
    /// and path.
    pub fn remove(&mut self, cookie: &Cookie) -> bool {
        self.index_of(cookie).map(|i| self.list.remove(i)).is_some()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.list.len()
    }

    /// Whether there are no cookies.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// `this[index]`, or `None` past the end.
    pub fn get(&self, index: usize) -> Option<&Cookie> {
        self.list.get(index)
    }

    /// `this[name]`: the first cookie with that name, ignoring case.
    pub fn get_by_name(&self, name: &str) -> Option<&Cookie> {
        self.list.iter().find(|c| c.name().eq_ignore_ascii_case(name))
    }

    /// The cookies in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Cookie> {
        self.list.iter()
    }
}

/// `this[index]`: panics past the end, like every indexer in rustnet.
impl Index<usize> for CookieCollection {
    type Output = Cookie;
    fn index(&self, index: usize) -> &Cookie {
        &self.list[index]
    }
}

impl Extend<Cookie> for CookieCollection {
    fn extend<I: IntoIterator<Item = Cookie>>(&mut self, iter: I) {
        iter.into_iter().for_each(|c| self.add(c));
    }
}

impl FromIterator<Cookie> for CookieCollection {
    fn from_iter<I: IntoIterator<Item = Cookie>>(iter: I) -> Self {
        let mut cookies = Self::new();
        cookies.extend(iter);
        cookies
    }
}

impl IntoIterator for CookieCollection {
    type Item = Cookie;
    type IntoIter = std::vec::IntoIter<Cookie>;
    fn into_iter(self) -> Self::IntoIter {
        self.list.into_iter()
    }
}

impl<'a> IntoIterator for &'a CookieCollection {
    type Item = &'a Cookie;
    type IntoIter = std::slice::Iter<'a, Cookie>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
