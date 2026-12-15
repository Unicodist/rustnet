//! `Dictionary<TKey, TValue>` and `SortedDictionary<TKey, TValue>`.

use rustnet_system::{Exception, Result};
use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, btree_map, hash_map};
use std::fmt::Debug;
use std::hash::{BuildHasher, Hash};
use std::ops::Index;

macro_rules! dictionary_impl {
    ([$($gen:tt)*], $self_ty:ty, $map:ty, $module:ident, [$($qb:tt)*]) => {
        impl<$($gen)*> $self_ty {
            /// `Count`
            pub fn count(&self) -> usize {
                self.map.len()
            }
            /// `Add(key, value)`: fails with `ArgumentException` if the key exists.
            pub fn add(&mut self, key: K, value: V) -> Result<()>
            where
                K: Debug,
            {
                match self.map.entry(key) {
                    $module::Entry::Occupied(e) => Err(Exception::argument(
                        "key",
                        format!("An item with the same key has already been added. Key: {:?}", e.key()),
                    )),
                    $module::Entry::Vacant(e) => {
                        e.insert(value);
                        Ok(())
                    }
                }
            }
            /// `TryAdd(key, value)`: returns `false` and leaves the map unchanged if the key exists.
            pub fn try_add(&mut self, key: K, value: V) -> bool {
                match self.map.entry(key) {
                    $module::Entry::Occupied(_) => false,
                    $module::Entry::Vacant(e) => {
                        e.insert(value);
                        true
                    }
                }
            }
            /// The indexer setter `dict[key] = value`: inserts or overwrites.
            /// Returns the previous value, if any.
            pub fn set(&mut self, key: K, value: V) -> Option<V> {
                self.map.insert(key, value)
            }
            /// The indexer getter `dict[key]`: fails with `KeyNotFoundException`.
            pub fn get<Q>(&self, key: &Q) -> Result<&V>
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)* + Debug,
            {
                self.map.get(key).ok_or_else(|| Exception::key_not_found(key))
            }
            /// Mutable indexer access.
            pub fn get_mut<Q>(&mut self, key: &Q) -> Result<&mut V>
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)* + Debug,
            {
                self.map.get_mut(key).ok_or_else(|| Exception::key_not_found(key))
            }
            /// `TryGetValue(key, out value)`
            pub fn try_get_value<Q>(&self, key: &Q) -> Option<&V>
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.map.get(key)
            }
            /// `GetValueOrDefault(key)`
            pub fn get_value_or_default<Q>(&self, key: &Q) -> V
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
                V: Clone + Default,
            {
                self.map.get(key).cloned().unwrap_or_default()
            }
            /// `GetValueOrDefault(key, defaultValue)`
            pub fn get_value_or<Q>(&self, key: &Q, default_value: V) -> V
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
                V: Clone,
            {
                self.map.get(key).cloned().unwrap_or(default_value)
            }
            /// Returns the value for `key`, inserting `factory()` first if absent
            /// (`ConcurrentDictionary.GetOrAdd`, also handy on a plain dictionary).
            pub fn get_or_add(&mut self, key: K, factory: impl FnOnce() -> V) -> &mut V {
                self.map.entry(key).or_insert_with(factory)
            }
            /// `ContainsKey(key)`
            pub fn contains_key<Q>(&self, key: &Q) -> bool
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.map.contains_key(key)
            }
            /// `ContainsValue(value)`
            pub fn contains_value(&self, value: &V) -> bool
            where
                V: PartialEq,
            {
                self.map.values().any(|v| v == value)
            }
            /// `Remove(key)`: returns whether the key was present.
            pub fn remove<Q>(&mut self, key: &Q) -> bool
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.map.remove(key).is_some()
            }
            /// `Remove(key, out value)`
            pub fn remove_value<Q>(&mut self, key: &Q) -> Option<V>
            where
                K: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.map.remove(key)
            }
            /// `Clear()`
            pub fn clear(&mut self) {
                self.map.clear();
            }
            /// `Keys`
            pub fn keys(&self) -> $module::Keys<'_, K, V> {
                self.map.keys()
            }
            /// `Values`
            pub fn values(&self) -> $module::Values<'_, K, V> {
                self.map.values()
            }
            /// Enumerates `KeyValuePair`s as `(&K, &V)` tuples.
            pub fn iter(&self) -> $module::Iter<'_, K, V> {
                self.map.iter()
            }
            /// Enumerates entries with mutable values.
            pub fn iter_mut(&mut self) -> $module::IterMut<'_, K, V> {
                self.map.iter_mut()
            }
            /// `Values` with mutable access.
            pub fn values_mut(&mut self) -> $module::ValuesMut<'_, K, V> {
                self.map.values_mut()
            }
            /// Keeps only the entries for which `predicate` returns `true`.
            pub fn retain(&mut self, predicate: impl FnMut(&K, &mut V) -> bool) {
                self.map.retain(predicate);
            }
        }

        impl<$($gen)*> Default for $self_ty
        where
            $map: Default,
        {
            fn default() -> Self {
                Self { map: Default::default() }
            }
        }

        impl<$($gen)*, Q> Index<&Q> for $self_ty
        where
            K: Borrow<Q>,
            Q: ?Sized + $($qb)* + Debug,
        {
            type Output = V;
            /// Panics like an unhandled `KeyNotFoundException`; use `get` or
            /// `try_get_value` to handle a missing key.
            fn index(&self, key: &Q) -> &V {
                match self.map.get(key) {
                    Some(v) => v,
                    None => panic!("{}", Exception::key_not_found(key)),
                }
            }
        }

        impl<$($gen)*> FromIterator<(K, V)> for $self_ty
        where
            $map: Default,
        {
            /// Later duplicates overwrite earlier ones. Use LINQ's
            /// `to_dictionary` for .NET's duplicate-key exception.
            fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
                let mut map: $map = Default::default();
                map.extend(iter);
                Self { map }
            }
        }

        impl<$($gen)*> Extend<(K, V)> for $self_ty {
            fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                self.map.extend(iter);
            }
        }

        impl<$($gen)*> IntoIterator for $self_ty {
            type Item = (K, V);
            type IntoIter = <$map as IntoIterator>::IntoIter;
            fn into_iter(self) -> Self::IntoIter {
                self.map.into_iter()
            }
        }

        impl<'a, $($gen)*> IntoIterator for &'a $self_ty {
            type Item = (&'a K, &'a V);
            type IntoIter = <&'a $map as IntoIterator>::IntoIter;
            fn into_iter(self) -> Self::IntoIter {
                self.map.iter()
            }
        }

        impl<$($gen)*, const N: usize> From<[(K, V); N]> for $self_ty
        where
            $map: Default,
        {
            fn from(items: [(K, V); N]) -> Self {
                items.into_iter().collect()
            }
        }
    };
}

/// `System.Collections.Generic.Dictionary<TKey, TValue>`: a hash map.
///
/// Enumeration order is unspecified, as in .NET.
///
/// ```
/// use rustnet_collections::{dict, Dictionary};
/// let mut ages: Dictionary<&str, u32> = dict! { "ada" => 36, "alan" => 41 };
/// assert!(ages.add("ada", 1).is_err()); // duplicate key
/// ages.set("grace", 85);
/// assert_eq!(ages.try_get_value(&"grace"), Some(&85));
/// assert_eq!(ages[&"alan"], 41);
/// assert!(ages.get(&"bob").is_err()); // KeyNotFoundException
/// ```
/// The hasher is pluggable through `S` (the analogue of passing an
/// `IEqualityComparer<TKey>`): use [`Dictionary::with_hasher`] with a faster
/// non-DoS-resistant hasher when keys are trusted.
#[derive(Debug, Clone)]
pub struct Dictionary<K, V, S = RandomState> {
    map: HashMap<K, V, S>,
}

impl<K: Eq + Hash, V: PartialEq, S: BuildHasher> PartialEq for Dictionary<K, V, S> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}
impl<K: Eq + Hash, V: Eq, S: BuildHasher> Eq for Dictionary<K, V, S> {}

dictionary_impl!([K: Eq + Hash, V, S: BuildHasher], Dictionary<K, V, S>, HashMap<K, V, S>, hash_map, [Hash + Eq]);

impl<K: Eq + Hash, V> Dictionary<K, V> {
    /// `new Dictionary<TKey, TValue>()`
    pub fn new() -> Self {
        Self { map: HashMap::new() }
    }
    /// `new Dictionary<TKey, TValue>(capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self { map: HashMap::with_capacity(capacity) }
    }
}

impl<K: Eq + Hash, V, S: BuildHasher> Dictionary<K, V, S> {
    /// `new Dictionary<TKey, TValue>(comparer)`: a dictionary using `hasher`.
    pub fn with_hasher(hasher: S) -> Self {
        Self { map: HashMap::with_hasher(hasher) }
    }
    /// `new Dictionary<TKey, TValue>(capacity, comparer)`
    pub fn with_capacity_and_hasher(capacity: usize, hasher: S) -> Self {
        Self { map: HashMap::with_capacity_and_hasher(capacity, hasher) }
    }
    /// `Capacity`
    pub fn capacity(&self) -> usize {
        self.map.capacity()
    }
    /// `EnsureCapacity(capacity)`: returns the new capacity.
    pub fn ensure_capacity(&mut self, capacity: usize) -> usize {
        self.map.reserve(capacity.saturating_sub(self.map.len()));
        self.map.capacity()
    }
    /// `TrimExcess()`
    pub fn trim_excess(&mut self) {
        self.map.shrink_to_fit();
    }
}

/// `System.Collections.Generic.SortedDictionary<TKey, TValue>`: a map that
/// enumerates in key order.
///
/// ```
/// use rustnet_collections::SortedDictionary;
/// let d: SortedDictionary<i32, &str> = [(3, "c"), (1, "a"), (2, "b")].into();
/// assert_eq!(d.keys().copied().collect::<Vec<_>>(), [1, 2, 3]);
/// assert_eq!(d.min_key(), Some(&1));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SortedDictionary<K, V> {
    map: BTreeMap<K, V>,
}

dictionary_impl!([K: Ord, V], SortedDictionary<K, V>, BTreeMap<K, V>, btree_map, [Ord]);

impl<K: Ord, V> SortedDictionary<K, V> {
    /// `new SortedDictionary<TKey, TValue>()`
    pub fn new() -> Self {
        Self { map: BTreeMap::new() }
    }
    /// The smallest key (`Keys.First()`).
    pub fn min_key(&self) -> Option<&K> {
        self.map.keys().next()
    }
    /// The largest key (`Keys.Last()`).
    pub fn max_key(&self) -> Option<&K> {
        self.map.keys().next_back()
    }
    /// Entries whose keys fall in `range` (like `SortedSet.GetViewBetween`).
    pub fn range<R: std::ops::RangeBounds<K>>(&self, range: R) -> impl Iterator<Item = (&K, &V)> {
        self.map.range(range)
    }
}

/// Collection initializer: `dict! { "a" => 1, "b" => 2 }` is
/// `new Dictionary<string, int> { ["a"] = 1, ["b"] = 2 }`.
#[macro_export]
macro_rules! dict {
    () => { $crate::Dictionary::new() };
    ($($k:expr => $v:expr),+ $(,)?) => {{
        let mut d = $crate::Dictionary::new();
        $( d.set($k, $v); )+
        d
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn dictionary_api() {
        let mut d = Dictionary::new();
        d.add("a", 1).unwrap();
        let err = d.add("a", 2).unwrap_err();
        assert_eq!(err.kind(), &ExceptionKind::ArgumentException);
        assert!(err.message().contains("same key"));
        assert!(!d.try_add("a", 3));
        assert!(d.try_add("b", 2));
        assert_eq!(d.set("a", 10), Some(1));
        *d.get_mut(&"b").unwrap() += 5;
        assert_eq!(d.get(&"b").unwrap(), &7);
        assert_eq!(d.get(&"z").unwrap_err().kind(), &ExceptionKind::KeyNotFoundException);
        assert_eq!(d.get_value_or_default(&"z"), 0);
        assert_eq!(d.get_value_or(&"z", -1), -1);
        *d.get_or_add("c", || 0) += 1;
        assert_eq!(d[&"c"], 1);
        assert!(d.contains_value(&10));
        assert!(d.remove(&"a"));
        assert!(!d.remove(&"a"));
        assert_eq!(d.remove_value(&"c"), Some(1));
        assert_eq!(d.count(), 1);
        let mut sum = 0;
        for (_, v) in &d {
            sum += v;
        }
        assert_eq!(sum, 7);
    }

    #[test]
    fn borrowed_key_lookups() {
        let mut d: Dictionary<String, i32> = Dictionary::new();
        d.add("a".to_string(), 1).unwrap();
        assert!(d.contains_key("a"));
        assert_eq!(d["a"], 1);
        assert_eq!(d.try_get_value("a"), Some(&1));
        assert_eq!(d.get("zz").unwrap_err().message(), "The given key 'zz' was not present in the dictionary.");
        *d.get_mut("a").unwrap() = 2;
        for v in d.values_mut() {
            *v += 1;
        }
        assert_eq!(d.get_value_or_default("a"), 3);
        d.retain(|_, v| *v > 5);
        assert!(!d.remove("a"));
        assert_eq!(d.keys().len(), 0);
        let s: SortedDictionary<String, i32> = [("x".to_string(), 1)].into();
        assert_eq!(s["x"], 1);
    }

    #[test]
    #[should_panic(expected = "KeyNotFoundException")]
    fn index_panics_like_dotnet() {
        let d: Dictionary<i32, i32> = Dictionary::new();
        let _ = d[&1];
    }

    #[test]
    fn sorted_dictionary_orders_keys() {
        let mut d = SortedDictionary::new();
        for k in [5, 1, 3] {
            d.add(k, k * 10).unwrap();
        }
        assert_eq!(d.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 3, 5]);
        assert_eq!(d.max_key(), Some(&5));
        assert_eq!(d.range(2..=5).count(), 2);
    }

    #[test]
    fn dict_macro() {
        let d = dict! { 1 => "one", 2 => "two" };
        assert_eq!(d.count(), 2);
        let e: Dictionary<i32, i32> = dict! {};
        assert_eq!(e.count(), 0);
    }
}
