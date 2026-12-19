//! `ConfigurationProvider`: the base the built-in providers share.

use crate::key::{ConfigurationKeyComparer, Key, KeyRef, strip_prefix_ignore_case};
use hashbrown::{HashMap, HashSet};
use rustnet_extensions_configuration_abstractions::{ConfigurationReloadToken, IConfigurationProvider};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::Result;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};

/// A provider's key/value data: `IDictionary<string, string?>` with
/// `StringComparer.OrdinalIgnoreCase`. Keys keep the spelling they were
/// first added with.
#[derive(Debug, Clone, Default)]
pub struct ConfigurationData {
    map: HashMap<Key, Option<String>>,
}

impl ConfigurationData {
    /// An empty set of data.
    pub fn new() -> Self {
        Self::default()
    }

    /// `this[key] = value`: replaces the value of an existing key (keeping
    /// its spelling) or adds the key.
    pub fn insert(&mut self, key: impl Into<String> + AsRef<str>, value: Option<String>) {
        if let Some(slot) = self.map.get_mut(KeyRef::new(key.as_ref())) {
            *slot = value;
        } else {
            self.map.insert(Key::from(key.into()), value);
        }
    }

    /// `TryGetValue(key)`: `Some(None)` for a key set to null.
    pub fn get(&self, key: &str) -> Option<Option<&str>> {
        self.map.get(KeyRef::new(key)).map(Option::as_deref)
    }

    /// `ContainsKey(key)`
    pub fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(KeyRef::new(key))
    }

    /// `Remove(key)`
    pub fn remove(&mut self, key: &str) -> Option<Option<String>> {
        self.map.remove(KeyRef::new(key))
    }

    /// `Count`
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether there is no data.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// The pairs, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v.as_deref()))
    }
}

impl<K: Into<String> + AsRef<str>, V: Into<String>> FromIterator<(K, Option<V>)> for ConfigurationData {
    fn from_iter<I: IntoIterator<Item = (K, Option<V>)>>(iter: I) -> Self {
        let mut data = Self::new();
        for (k, v) in iter {
            data.insert(k, v.map(Into::into));
        }
        data
    }
}

/// `ConfigurationProvider`: the shared implementation of
/// [`IConfigurationProvider`] over [`ConfigurationData`]. Custom providers
/// embed one, fill it in their `load` with [`set_data`](Self::set_data),
/// and forward the other trait methods to it.
///
/// ```
/// use rustnet_extensions_configuration::{ConfigurationData, ConfigurationProvider};
/// use rustnet_extensions_configuration_abstractions::IConfigurationProvider;
/// use rustnet_extensions_primitives::IChangeToken;
/// use std::sync::Arc;
///
/// struct ConstantProvider(ConfigurationProvider);
///
/// impl IConfigurationProvider for ConstantProvider {
///     fn load(&self) -> rustnet_system::Result<()> {
///         let mut data = ConfigurationData::new();
///         data.insert("Answer", Some("42".to_owned()));
///         self.0.set_data(data);
///         Ok(())
///     }
///     fn try_get(&self, key: &str) -> Option<Option<String>> { self.0.try_get(key) }
///     fn set(&self, key: &str, value: Option<&str>) { self.0.set(key, value) }
///     fn get_reload_token(&self) -> Arc<dyn IChangeToken> { self.0.get_reload_token() }
///     fn get_child_keys(&self, earlier: Vec<String>, parent: Option<&str>) -> Vec<String> {
///         self.0.get_child_keys(earlier, parent)
///     }
/// }
///
/// let p = ConstantProvider(ConfigurationProvider::new());
/// p.load()?;
/// assert_eq!(p.try_get("answer"), Some(Some("42".to_owned())));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct ConfigurationProvider {
    data: RwLock<ConfigurationData>,
    reload_token: Mutex<Arc<ConfigurationReloadToken>>,
}

impl ConfigurationProvider {
    /// An empty provider.
    pub fn new() -> Self {
        Self::with_data(ConfigurationData::new())
    }

    /// A provider that starts with `data`.
    pub fn with_data(data: ConfigurationData) -> Self {
        Self { data: RwLock::new(data), reload_token: Mutex::new(Arc::new(ConfigurationReloadToken::new())) }
    }

    /// `Data` (read)
    pub fn data(&self) -> RwLockReadGuard<'_, ConfigurationData> {
        self.data.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// `Data = data`: replaces all data (what a `Load` does).
    pub fn set_data(&self, data: ConfigurationData) {
        *self.data.write().unwrap_or_else(PoisonError::into_inner) = data;
    }

    /// Runs `f` with the data locked for writing.
    pub fn with_data_mut<R>(&self, f: impl FnOnce(&mut ConfigurationData) -> R) -> R {
        f(&mut self.data.write().unwrap_or_else(PoisonError::into_inner))
    }

    /// `OnReload()`: fires the current reload token and creates the next.
    pub fn on_reload(&self) {
        let previous = std::mem::replace(
            &mut *self.reload_token.lock().unwrap_or_else(PoisonError::into_inner),
            Arc::new(ConfigurationReloadToken::new()),
        );
        previous.on_reload();
    }

    /// `TryGet(key)`: `Some(None)` for a key set to null.
    pub fn try_get(&self, key: &str) -> Option<Option<String>> {
        self.data().get(key).map(|v| v.map(str::to_owned))
    }

    /// `Set(key, value)`
    pub fn set(&self, key: &str, value: Option<&str>) {
        self.with_data_mut(|d| d.insert(key, value.map(str::to_owned)));
    }

    /// `GetReloadToken()`
    pub fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.reload_token.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// `GetChildKeys(earlierKeys, parentPath)`
    ///
    /// Unlike .NET, which returns one entry per matching key (the root then
    /// removes duplicates), this adds each child key once, and only if
    /// `earlier_keys` does not already have it (ignoring case): the root
    /// sees the same distinct children, without allocating and sorting a
    /// string for every key under the parent.
    pub fn get_child_keys(&self, mut earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        {
            let data = self.data();
            let mut seen: HashSet<&KeyRef> = earlier_keys.iter().map(|k| KeyRef::new(k)).collect();
            let mut added: Vec<&str> = Vec::new();
            let children: Box<dyn Iterator<Item = &str>> =
                match parent_path {
                    None => Box::new(data.iter().map(|(k, _)| k)),
                    Some(parent) => Box::new(data.iter().filter_map(move |(k, _)| {
                        strip_prefix_ignore_case(k, parent).and_then(|r| r.strip_prefix(':'))
                    })),
                };
            for key in children {
                let child = segment(key);
                if seen.insert(KeyRef::new(child)) {
                    added.push(child);
                }
            }
            drop(seen);
            earlier_keys.extend(added.into_iter().map(str::to_owned));
        }
        earlier_keys.sort_by(|a, b| ConfigurationKeyComparer::compare(a, b));
        earlier_keys
    }
}

fn segment(key: &str) -> &str {
    key.split(':').next().unwrap_or(key)
}

impl Default for ConfigurationProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ConfigurationProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationProvider").field("keys", &self.data().len()).finish()
    }
}

/// Implements [`IConfigurationProvider`] for a type that embeds a
/// [`ConfigurationProvider`], forwarding everything but `load`.
///
/// ```
/// use rustnet_extensions_configuration::{ConfigurationProvider, forward_configuration_provider};
///
/// struct EmptyProvider { base: ConfigurationProvider }
/// forward_configuration_provider!(EmptyProvider, base, |_this| Ok(()));
/// ```
#[macro_export]
macro_rules! forward_configuration_provider {
    ($ty:ty, $field:ident, |$this:ident| $load:expr) => {
        impl $crate::__private::IConfigurationProvider for $ty {
            fn try_get(&self, key: &str) -> ::std::option::Option<::std::option::Option<::std::string::String>> {
                self.$field.try_get(key)
            }
            fn set(&self, key: &str, value: ::std::option::Option<&str>) {
                self.$field.set(key, value)
            }
            fn get_reload_token(&self) -> ::std::sync::Arc<dyn $crate::__private::IChangeToken> {
                self.$field.get_reload_token()
            }
            fn load(&self) -> $crate::__private::Result<()> {
                let $this = self;
                $load
            }
            fn get_child_keys(
                &self,
                earlier_keys: ::std::vec::Vec<::std::string::String>,
                parent_path: ::std::option::Option<&str>,
            ) -> ::std::vec::Vec<::std::string::String> {
                self.$field.get_child_keys(earlier_keys, parent_path)
            }
            fn display_name(&self) -> ::std::string::String {
                $crate::__private::short_type_name::<$ty>()
            }
        }
    };
}

impl IConfigurationProvider for ConfigurationProvider {
    fn try_get(&self, key: &str) -> Option<Option<String>> {
        ConfigurationProvider::try_get(self, key)
    }
    fn set(&self, key: &str, value: Option<&str>) {
        ConfigurationProvider::set(self, key, value)
    }
    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        ConfigurationProvider::get_reload_token(self)
    }
    fn load(&self) -> Result<()> {
        Ok(())
    }
    fn get_child_keys(&self, earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        ConfigurationProvider::get_child_keys(self, earlier_keys, parent_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_keys() {
        let data: ConfigurationData = [
            ("A:B", Some("1")),
            ("a:c:d", Some("2")),
            ("A:10", None),
            ("A:2", Some("x")),
            ("Ab", Some("3")),
            ("Z", Some("z")),
        ]
        .into_iter()
        .collect();
        let p = ConfigurationProvider::with_data(data);
        assert_eq!(p.get_child_keys(vec![], Some("a")), ["2", "10", "B", "c"]);
        let top: Vec<String> = p.get_child_keys(vec!["Y".into()], None).iter().map(|k| k.to_uppercase()).collect();
        assert_eq!(top, ["A", "AB", "Y", "Z"]);
        // A key the earlier providers already returned is not added again.
        assert_eq!(p.get_child_keys(vec!["a".into()], None), ["a", "Ab", "Z"]);
        assert_eq!(p.get_child_keys(vec![], Some("a:c")), ["d"]);
        assert!(p.get_child_keys(vec![], Some("missing")).is_empty());
        assert_eq!(p.try_get("a:10"), Some(None));
        assert_eq!(p.try_get("a:11"), None);
        assert_eq!(p.data().get("a:10"), Some(None));
        p.set("NEW", Some("v"));
        assert_eq!(p.try_get("new"), Some(Some("v".to_owned())));
    }

    #[test]
    fn insert_keeps_first_spelling() {
        let mut d = ConfigurationData::new();
        d.insert("Key", Some("1".into()));
        d.insert("KEY", Some("2".into()));
        assert_eq!(d.iter().collect::<Vec<_>>(), [("Key", Some("2"))]);
        assert_eq!(d.remove("key"), Some(Some("2".into())));
        assert!(d.is_empty());
    }

    #[test]
    fn reload_token_rotates() {
        let p = ConfigurationProvider::new();
        let first = p.get_reload_token();
        p.on_reload();
        assert!(first.has_changed());
        assert!(!p.get_reload_token().has_changed());
    }
}
