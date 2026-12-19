//! Case-insensitive configuration keys and `ConfigurationKeyComparer`.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// Folds one character the way `StringComparison.OrdinalIgnoreCase` does:
/// a simple, one-to-one uppercase mapping.
#[inline]
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_uppercase()
    } else {
        let mut upper = c.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(u), None) => u,
            _ => c,
        }
    }
}

/// Compares two strings with `StringComparison.OrdinalIgnoreCase`.
pub fn compare_ignore_case(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        let (a, b) = (a.as_bytes(), b.as_bytes());
        for (x, y) in a.iter().zip(b) {
            match x.to_ascii_uppercase().cmp(&y.to_ascii_uppercase()) {
                Ordering::Equal => {}
                other => return other,
            }
        }
        return a.len().cmp(&b.len());
    }
    a.chars().map(fold).cmp(b.chars().map(fold))
}

/// Whether two strings are equal ignoring case (`OrdinalIgnoreCase`).
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// `key` without `prefix`, compared ignoring case; `None` if it does not
/// start with it.
pub fn strip_prefix_ignore_case<'a>(key: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_ascii() {
        // Only the head of `key` matters: no need to scan the rest.
        let head = key.as_bytes().get(..prefix.len())?;
        if head.eq_ignore_ascii_case(prefix.as_bytes()) {
            // `head` equals ASCII bytes, so it ends on a char boundary.
            return Some(&key[prefix.len()..]);
        }
        if head.is_ascii() {
            return None;
        }
    }
    let mut rest = key.char_indices();
    for p in prefix.chars() {
        let (_, k) = rest.next()?;
        if fold(k) != fold(p) {
            return None;
        }
    }
    Some(rest.next().map_or("", |(i, _)| &key[i..]))
}

/// A borrowed configuration key that hashes and compares ignoring case.
#[derive(Debug)]
#[repr(transparent)]
pub struct KeyRef(str);

impl KeyRef {
    /// Views `key` as a case-insensitive key.
    pub fn new(key: &str) -> &KeyRef {
        // SAFETY: `KeyRef` is `#[repr(transparent)]` over `str`, so the two
        // references have the same layout and metadata.
        unsafe { &*(key as *const str as *const KeyRef) }
    }
}

impl PartialEq for KeyRef {
    fn eq(&self, other: &Self) -> bool {
        eq_ignore_case(&self.0, &other.0)
    }
}

impl Eq for KeyRef {}

impl Hash for KeyRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if self.0.is_ascii() {
            // Uppercase into a stack buffer and hash in chunks: one
            // `write` per 64 bytes instead of one per byte.
            let mut buf = [0u8; 64];
            for chunk in self.0.as_bytes().chunks(buf.len()) {
                let out = &mut buf[..chunk.len()];
                for (o, b) in out.iter_mut().zip(chunk) {
                    *o = b.to_ascii_uppercase();
                }
                state.write(out);
            }
        } else {
            for c in self.0.chars().map(fold) {
                if c.is_ascii() {
                    state.write_u8(c as u8);
                } else {
                    state.write_u32(c as u32);
                }
            }
        }
        state.write_u8(0xff);
    }
}

/// An owned configuration key: keeps its original spelling, but hashes and
/// compares ignoring case, like the `StringComparer.OrdinalIgnoreCase`
/// dictionaries .NET providers use.
#[derive(Debug, Clone)]
pub struct Key(Box<str>);

impl Key {
    /// The key as first written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Key {
    fn from(s: &str) -> Self {
        Key(s.into())
    }
}

impl From<String> for Key {
    fn from(s: String) -> Self {
        Key(s.into_boxed_str())
    }
}

impl Borrow<KeyRef> for Key {
    fn borrow(&self) -> &KeyRef {
        KeyRef::new(&self.0)
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        KeyRef::new(&self.0) == KeyRef::new(&other.0)
    }
}

impl Eq for Key {}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        KeyRef::new(&self.0).hash(state);
    }
}

/// `ConfigurationKeyComparer`: orders keys segment by segment; segments
/// that are both integers compare numerically, integers sort before
/// other text, and other text compares ordinal ignoring case. This is the
/// order of `GetChildren()`, so arrays bound from configuration keep their
/// numeric order (`2` before `10`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfigurationKeyComparer;

impl ConfigurationKeyComparer {
    /// `ConfigurationKeyComparer.Instance`
    pub const INSTANCE: ConfigurationKeyComparer = ConfigurationKeyComparer;

    /// `Compare(x, y)`
    ///
    /// ```
    /// use rustnet_extensions_configuration::ConfigurationKeyComparer;
    /// let mut keys = vec!["10", "b", "2", "A", "1:x"];
    /// keys.sort_by(|a, b| ConfigurationKeyComparer::compare(a, b));
    /// assert_eq!(keys, ["1:x", "2", "10", "A", "b"]);
    /// ```
    pub fn compare(x: &str, y: &str) -> Ordering {
        let mut xs = x.split(':');
        let mut ys = y.split(':');
        loop {
            match (xs.next(), ys.next()) {
                (Some(a), Some(b)) => {
                    let result = match (parse_int(a), parse_int(b)) {
                        (Some(i), Some(j)) => i.cmp(&j),
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => compare_ignore_case(a, b),
                    };
                    if result != Ordering::Equal {
                        return result;
                    }
                }
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (None, None) => return Ordering::Equal,
            }
        }
    }
}

/// `int.TryParse` with the default `NumberStyles.Integer`: optional
/// surrounding whitespace and a leading sign.
fn parse_int(s: &str) -> Option<i32> {
    let t = s.trim();
    if t.is_empty() || !t.bytes().last().is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn case_insensitive_map() {
        let mut map: HashMap<Key, i32> = HashMap::new();
        map.insert(Key::from("Logging:LogLevel"), 1);
        assert_eq!(map.get(KeyRef::new("logging:loglevel")), Some(&1));
        assert_eq!(map.get(KeyRef::new("LOGGING:LOGLEVEL")), Some(&1));
        map.insert(Key::from("Ärger"), 2);
        assert_eq!(map.get(KeyRef::new("äRGER")), Some(&2));
        assert_eq!(map.get(KeyRef::new("Logging")), None);
        assert_eq!(map.keys().find(|k| k.as_str().starts_with('L')).unwrap().as_str(), "Logging:LogLevel");
    }

    #[test]
    fn prefixes() {
        assert_eq!(strip_prefix_ignore_case("Logging:Level", "logging:"), Some("Level"));
        assert_eq!(strip_prefix_ignore_case("Log", "logging:"), None);
        assert_eq!(strip_prefix_ignore_case("Äa:b", "äA:"), Some("b"));
        assert_eq!(strip_prefix_ignore_case("Äa", "äA"), Some(""));
        assert_eq!(strip_prefix_ignore_case("é", "e"), None);
        assert_eq!(strip_prefix_ignore_case("A\u{e9}:x", "a"), Some("\u{e9}:x"));
        assert_eq!(strip_prefix_ignore_case("\u{e9}", "\u{c9}"), Some(""));
    }

    #[test]
    fn comparer() {
        let c = ConfigurationKeyComparer::compare;
        assert_eq!(c("2", "10"), Ordering::Less);
        assert_eq!(c("a", "B"), Ordering::Less);
        assert_eq!(c("A", "a"), Ordering::Equal);
        assert_eq!(c("1", "a"), Ordering::Less);
        assert_eq!(c("a:1", "a"), Ordering::Greater);
        assert_eq!(c("a:2", "a:10"), Ordering::Less);
        assert_eq!(c(" 3", "-1"), Ordering::Greater);
        assert_eq!(c("+", "1"), Ordering::Greater);
        assert_eq!(compare_ignore_case("äb", "ÄC"), Ordering::Less);
    }
}
