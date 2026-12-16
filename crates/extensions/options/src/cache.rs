//! `OptionsCache<TOptions>`.

use crate::IOptionsMonitorCache;
use rustnet_system::Result;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

/// `OptionsCache<TOptions>`: a thread-safe cache of named options.
///
/// Lookups take a shared read lock. Creation runs outside the lock, so a
/// slow or re-entrant configure callback never blocks other names; if two
/// threads create the same name at once, the first result to be stored
/// wins and both callers get it. Failed creations are not cached.
pub struct OptionsCache<T> {
    cache: RwLock<Entries<T>>,
}

/// The default-named instance gets its own slot: it is by far the most
/// read, and skipping the hash lookup makes `CurrentValue` as cheap as an
/// uncontended read lock plus a reference-count increment.
struct Entries<T> {
    default: Option<Arc<T>>,
    named: HashMap<String, Arc<T>>,
}

impl<T> Entries<T> {
    fn get(&self, name: &str) -> Option<&Arc<T>> {
        if name.is_empty() { self.default.as_ref() } else { self.named.get(name) }
    }

    fn len(&self) -> usize {
        self.named.len() + usize::from(self.default.is_some())
    }
}

impl<T> OptionsCache<T> {
    /// `new OptionsCache<TOptions>()`
    pub fn new() -> Self {
        Self { cache: RwLock::new(Entries { default: None, named: HashMap::new() }) }
    }

    /// The cached instance for `name`, if any.
    pub fn get(&self, name: &str) -> Option<Arc<T>> {
        self.cache.read().unwrap_or_else(PoisonError::into_inner).get(name).cloned()
    }
}

impl<T> Default for OptionsCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Send + Sync + 'static> IOptionsMonitorCache<T> for OptionsCache<T> {
    fn get_or_add(&self, name: &str, create: &mut dyn FnMut() -> Result<T>) -> Result<Arc<T>> {
        if let Some(value) = self.get(name) {
            return Ok(value);
        }
        let created = Arc::new(create()?);
        let mut cache = self.cache.write().unwrap_or_else(PoisonError::into_inner);
        Ok(if name.is_empty() {
            cache.default.get_or_insert(created).clone()
        } else {
            cache.named.entry(name.to_owned()).or_insert(created).clone()
        })
    }

    fn try_add(&self, name: &str, options: Arc<T>) -> bool {
        let mut cache = self.cache.write().unwrap_or_else(PoisonError::into_inner);
        if cache.get(name).is_some() {
            return false;
        }
        if name.is_empty() {
            cache.default = Some(options);
        } else {
            cache.named.insert(name.to_owned(), options);
        }
        true
    }

    fn try_remove(&self, name: &str) -> bool {
        let mut cache = self.cache.write().unwrap_or_else(PoisonError::into_inner);
        if name.is_empty() { cache.default.take().is_some() } else { cache.named.remove(name).is_some() }
    }

    fn clear(&self) {
        let mut cache = self.cache.write().unwrap_or_else(PoisonError::into_inner);
        cache.default = None;
        cache.named.clear();
    }
}

impl<T> fmt::Debug for OptionsCache<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self.cache.read().unwrap_or_else(PoisonError::into_inner).len();
        f.debug_struct("OptionsCache").field("len", &len).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::Exception;

    #[test]
    fn caches_successes_only() {
        let cache = OptionsCache::<i32>::new();
        assert!(cache.get_or_add("a", &mut || Err(Exception::new("no"))).is_err());
        assert_eq!(*cache.get_or_add("a", &mut || Ok(1)).unwrap(), 1);
        assert_eq!(*cache.get_or_add("a", &mut || Ok(2)).unwrap(), 1);
        assert!(!cache.try_add("a", Arc::new(3)));
        assert!(cache.try_add("b", Arc::new(3)));
        assert!(cache.try_remove("a"));
        assert!(!cache.try_remove("a"));
        cache.clear();
        assert!(cache.get("b").is_none());
        assert!(cache.try_add("", Arc::new(4)));
        assert!(!cache.try_add("", Arc::new(5)));
        assert_eq!(*cache.get_or_add("", &mut || Ok(6)).unwrap(), 4);
        assert!(cache.try_remove(""));
        assert!(cache.get("").is_none());
    }
}
