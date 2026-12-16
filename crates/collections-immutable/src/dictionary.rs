//! `ImmutableDictionary<TKey, TValue>`, `ImmutableSortedDictionary<TKey, TValue>`
//! and their builders.

use imbl::shared_ptr::DefaultSharedPtr;
use imbl::{GenericHashMap, OrdMap};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::Index;

type HashMapOf<K, V, S> = GenericHashMap<K, V, S, DefaultSharedPtr>;

fn duplicate_key(key: &dyn fmt::Debug) -> Exception {
    // .NET's ImmutableDictionary message; like .NET, no parameter name.
    Exception::of_kind(
        ExceptionKind::ArgumentException,
        format!("An element with the same key but a different value already exists. Key: '{key:?}'"),
    )
}

/// Sets `key` to `value`, keeping the stored key if an equal one is present
/// (as .NET does; `imbl`'s `insert` would replace the key too). Evaluates to
/// the previous value.
macro_rules! set_keeping_key {
    ($map:expr, $key:expr, $value:expr) => {
        match $map.get_mut(&$key) {
            Some(slot) => Some(std::mem::replace(slot, $value)),
            None => {
                $map.insert($key, $value);
                None
            }
        }
    };
}

/// Methods shared by both dictionaries and both builders. `$q` is the bound
/// a borrowed lookup key needs (`Hash + Eq` or `Ord`).
macro_rules! read_methods {
    ($map:ident, [$($q:tt)*]) => {
        /// `Count`
        pub fn count(&self) -> usize {
            self.$map.len()
        }

        /// `IsEmpty`
        pub fn is_empty(&self) -> bool {
            self.$map.is_empty()
        }

        /// The indexer getter: fails with `KeyNotFoundException`.
        pub fn get<Q>(&self, key: &Q) -> Result<&V>
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)* + fmt::Debug,
        {
            self.$map.get(key).ok_or_else(|| Exception::key_not_found(key))
        }

        /// `TryGetValue(key, out value)`
        pub fn try_get_value<Q>(&self, key: &Q) -> Option<&V>
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.$map.get(key)
        }

        /// `TryGetKey(equalKey, out actualKey)`: the stored key equal to `equal_key`.
        pub fn try_get_key<Q>(&self, equal_key: &Q) -> Option<&K>
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.$map.get_key_value(equal_key).map(|(k, _)| k)
        }

        /// `ContainsKey(key)`
        pub fn contains_key<Q>(&self, key: &Q) -> bool
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.$map.contains_key(key)
        }

        /// `ContainsValue(value)`: a linear scan.
        pub fn contains_value(&self, value: &V) -> bool
        where
            V: PartialEq,
        {
            self.$map.values().any(|v| v == value)
        }

        /// `Contains(pair)`
        pub fn contains<Q>(&self, key: &Q, value: &V) -> bool
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
            V: PartialEq,
        {
            self.$map.get(key).is_some_and(|v| v == value)
        }

        /// `GetValueOrDefault(key)`
        pub fn get_value_or_default<Q>(&self, key: &Q) -> V
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
            V: Default,
        {
            self.$map.get(key).cloned().unwrap_or_default()
        }
    };
}

/// The persistent "modifying" methods of both dictionaries.
macro_rules! persistent_methods {
    ([$($q:tt)*]) => {
        /// `Add(key, value)`: fails with `ArgumentException` if the key exists
        /// with a different value. Adding an identical pair returns an
        /// unchanged dictionary, as in .NET.
        pub fn add(&self, key: K, value: V) -> Result<Self>
        where
            K: fmt::Debug,
            V: PartialEq,
        {
            match self.map.get(&key) {
                Some(existing) if *existing == value => Ok(self.clone()),
                Some(_) => Err(duplicate_key(&key)),
                None => Ok(Self { map: self.map.update(key, value) }),
            }
        }

        /// `AddRange(pairs)`: fails with `ArgumentException` on a key that
        /// exists with a different value; `self` is unchanged either way.
        pub fn add_range(&self, pairs: impl IntoIterator<Item = (K, V)>) -> Result<Self>
        where
            K: fmt::Debug,
            V: PartialEq,
        {
            let mut map = self.map.clone();
            for (key, value) in pairs {
                match map.get(&key) {
                    Some(existing) if *existing == value => {}
                    Some(_) => return Err(duplicate_key(&key)),
                    None => {
                        map.insert(key, value);
                    }
                }
            }
            Ok(Self { map })
        }

        /// `SetItem(key, value)`: adds or overwrites.
        #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
        pub fn set_item(&self, key: K, value: V) -> Self {
            let mut map = self.map.clone();
            set_keeping_key!(map, key, value);
            Self { map }
        }

        /// `SetItems(pairs)`: adds or overwrites each pair.
        #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
        pub fn set_items(&self, pairs: impl IntoIterator<Item = (K, V)>) -> Self {
            let mut map = self.map.clone();
            for (key, value) in pairs {
                set_keeping_key!(map, key, value);
            }
            Self { map }
        }

        /// `Remove(key)`: an unchanged clone if the key is absent.
        #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
        pub fn remove<Q>(&self, key: &Q) -> Self
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            Self { map: self.map.without(key) }
        }

        /// `RemoveRange(keys)`
        #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
        pub fn remove_range<'q, Q>(&self, keys: impl IntoIterator<Item = &'q Q>) -> Self
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)* + 'q,
        {
            let mut map = self.map.clone();
            for key in keys {
                map.remove(key);
            }
            Self { map }
        }
    };
}

/// `ImmutableDictionary<TKey, TValue>`: a persistent hash map. Every
/// "modifying" method returns a new dictionary sharing structure with
/// `self`, in O(log n) (a hash array mapped trie, [`imbl::HashMap`]).
/// Cloning is O(1). The hasher `S` stands in for .NET's key comparer.
///
/// ```
/// use rustnet_collections_immutable::ImmutableDictionary;
///
/// let empty = ImmutableDictionary::empty();
/// let one = empty.add("a", 1).unwrap();
/// let two = one.set_item("b", 2);
/// assert!(one.add("a", 9).is_err()); // ArgumentException: different value
/// assert_eq!(two["b"], 2);
/// assert_eq!(one.count(), 1);
/// assert_eq!(two.remove("a").count(), 1);
/// ```
pub struct ImmutableDictionary<K, V, S = RandomState> {
    map: HashMapOf<K, V, S>,
}

impl<K: Clone, V: Clone, S: Clone> Clone for ImmutableDictionary<K, V, S> {
    fn clone(&self) -> Self {
        Self { map: self.map.clone() }
    }
}

impl<K: Hash + Eq + Clone, V: Clone> ImmutableDictionary<K, V> {
    /// `ImmutableDictionary<TKey, TValue>.Empty`
    pub fn empty() -> Self {
        Self { map: HashMapOf::default() }
    }

    /// `ImmutableDictionary.CreateBuilder<TKey, TValue>()`
    pub fn create_builder() -> ImmutableDictionaryBuilder<K, V> {
        ImmutableDictionaryBuilder { map: HashMapOf::default() }
    }

    /// `ImmutableDictionary.CreateRange(pairs)`: fails with
    /// `ArgumentException` on a key repeated with a different value.
    pub fn create_range(pairs: impl IntoIterator<Item = (K, V)>) -> Result<Self>
    where
        K: fmt::Debug,
        V: PartialEq,
    {
        Self::empty().add_range(pairs)
    }
}

impl<K: Hash + Eq + Clone, V: Clone> Default for ImmutableDictionary<K, V> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone> ImmutableDictionary<K, V, S> {
    /// `ImmutableDictionary.Create<TKey, TValue>(keyComparer)`: an empty
    /// dictionary with a custom hasher.
    pub fn with_hasher(hasher: S) -> Self {
        Self { map: HashMapOf::with_hasher(hasher) }
    }

    read_methods!(map, [Hash + Eq]);
    persistent_methods!([Hash + Eq]);

    /// `Clear()`: an empty dictionary with the same hasher.
    #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
    pub fn clear(&self) -> Self {
        Self { map: HashMapOf::with_hasher(self.map.hasher().clone()) }
    }

    /// `Keys`
    pub fn keys(&self) -> imbl::hashmap::Keys<'_, K, V, DefaultSharedPtr> {
        self.map.keys()
    }

    /// `Values`
    pub fn values(&self) -> imbl::hashmap::Values<'_, K, V, DefaultSharedPtr> {
        self.map.values()
    }

    /// Enumerates the pairs (in no particular order).
    pub fn iter(&self) -> imbl::hashmap::Iter<'_, K, V, DefaultSharedPtr> {
        self.map.iter()
    }

    /// `ToBuilder()`: O(1).
    pub fn to_builder(&self) -> ImmutableDictionaryBuilder<K, V, S> {
        ImmutableDictionaryBuilder { map: self.map.clone() }
    }
}

/// `ImmutableSortedDictionary<TKey, TValue>`: a persistent map kept in key
/// order (a B-tree, [`imbl::OrdMap`]). Every "modifying" method returns a
/// new dictionary in O(log n); cloning is O(1). The key order is `K`'s
/// [`Ord`]; wrap keys in a newtype for a custom comparer.
///
/// ```
/// use rustnet_collections_immutable::ImmutableSortedDictionary;
///
/// let d = ImmutableSortedDictionary::create_range([(3, "c"), (1, "a"), (2, "b")]).unwrap();
/// assert_eq!(d.keys().copied().collect::<Vec<_>>(), [1, 2, 3]);
/// assert_eq!(d.min(), Some((&1, &"a")));
/// assert_eq!(d.remove(&1).min(), Some((&2, &"b")));
/// ```
pub struct ImmutableSortedDictionary<K, V> {
    map: OrdMap<K, V>,
}

impl<K: Clone, V: Clone> Clone for ImmutableSortedDictionary<K, V> {
    fn clone(&self) -> Self {
        Self { map: self.map.clone() }
    }
}

impl<K: Ord + Clone, V: Clone> Default for ImmutableSortedDictionary<K, V> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<K: Ord + Clone, V: Clone> ImmutableSortedDictionary<K, V> {
    /// `ImmutableSortedDictionary<TKey, TValue>.Empty`
    pub fn empty() -> Self {
        Self { map: OrdMap::new() }
    }

    /// `ImmutableSortedDictionary.CreateBuilder<TKey, TValue>()`
    pub fn create_builder() -> ImmutableSortedDictionaryBuilder<K, V> {
        ImmutableSortedDictionaryBuilder { map: OrdMap::new() }
    }

    /// `ImmutableSortedDictionary.CreateRange(pairs)`: fails with
    /// `ArgumentException` on a key repeated with a different value.
    pub fn create_range(pairs: impl IntoIterator<Item = (K, V)>) -> Result<Self>
    where
        K: fmt::Debug,
        V: PartialEq,
    {
        Self::empty().add_range(pairs)
    }

    read_methods!(map, [Ord]);
    persistent_methods!([Ord]);

    /// `Clear()`
    #[must_use = "an immutable dictionary is never changed in place; use the returned dictionary"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// The pair with the smallest key.
    pub fn min(&self) -> Option<(&K, &V)> {
        self.map.get_min().map(|(k, v)| (k, v))
    }

    /// The pair with the largest key.
    pub fn max(&self) -> Option<(&K, &V)> {
        self.map.get_max().map(|(k, v)| (k, v))
    }

    /// The pairs whose keys fall in `range`, in key order.
    pub fn range<R, Q>(&self, range: R) -> imbl::ordmap::RangedIter<'_, K, V, DefaultSharedPtr>
    where
        R: std::ops::RangeBounds<Q>,
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.map.range(range)
    }

    /// `Keys`, in order.
    pub fn keys(&self) -> imbl::ordmap::Keys<'_, K, V, DefaultSharedPtr> {
        self.map.keys()
    }

    /// `Values`, in key order.
    pub fn values(&self) -> imbl::ordmap::Values<'_, K, V, DefaultSharedPtr> {
        self.map.values()
    }

    /// Enumerates the pairs in key order.
    pub fn iter(&self) -> imbl::ordmap::Iter<'_, K, V, DefaultSharedPtr> {
        self.map.iter()
    }

    /// `ToBuilder()`: O(1).
    pub fn to_builder(&self) -> ImmutableSortedDictionaryBuilder<K, V> {
        ImmutableSortedDictionaryBuilder { map: self.map.clone() }
    }
}

/// `ImmutableDictionary<TKey, TValue>.Builder`: a mutable dictionary that
/// converts to and from [`ImmutableDictionary`] in O(1).
///
/// ```
/// use rustnet_collections_immutable::ImmutableDictionary;
///
/// let mut b = ImmutableDictionary::create_builder();
/// b.add("a", 1).unwrap();
/// b.set("b", 2);
/// let d = b.to_immutable();
/// assert_eq!(d.count(), 2);
/// ```
pub struct ImmutableDictionaryBuilder<K, V, S = RandomState> {
    map: HashMapOf<K, V, S>,
}

/// `ImmutableSortedDictionary<TKey, TValue>.Builder`: a mutable sorted
/// dictionary that converts to and from [`ImmutableSortedDictionary`] in O(1).
pub struct ImmutableSortedDictionaryBuilder<K, V> {
    map: OrdMap<K, V>,
}

/// Builder methods shared by both builders.
macro_rules! builder_methods {
    ($immutable:ident, [$($q:tt)*]) => {
        read_methods!(map, [$($q)*]);

        /// `Add(key, value)`: fails with `ArgumentException` if the key
        /// exists with a different value.
        pub fn add(&mut self, key: K, value: V) -> Result<()>
        where
            K: fmt::Debug,
            V: PartialEq,
        {
            match self.map.get(&key) {
                Some(existing) if *existing == value => Ok(()),
                Some(_) => Err(duplicate_key(&key)),
                None => {
                    self.map.insert(key, value);
                    Ok(())
                }
            }
        }

        /// The indexer setter: adds or overwrites; returns the previous value.
        pub fn set(&mut self, key: K, value: V) -> Option<V> {
            set_keeping_key!(self.map, key, value)
        }

        /// Mutable access to a value: fails with `KeyNotFoundException`.
        pub fn get_mut<Q>(&mut self, key: &Q) -> Result<&mut V>
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)* + fmt::Debug,
        {
            match self.map.get_mut(key) {
                Some(v) => Ok(v),
                None => Err(Exception::key_not_found(key)),
            }
        }

        /// `Remove(key)`: returns whether the key was present.
        pub fn remove<Q>(&mut self, key: &Q) -> bool
        where
            K: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.map.remove(key).is_some()
        }

        /// `Clear()`
        pub fn clear(&mut self) {
            self.map.clear();
        }

        /// `ToImmutable()`: O(1).
        pub fn to_immutable(&self) -> $immutable<K, V> {
            $immutable { map: self.map.clone() }
        }
    };
}

impl<K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone> ImmutableDictionaryBuilder<K, V, S> {
    read_methods!(map, [Hash + Eq]);

    /// `Add(key, value)`: fails with `ArgumentException` if the key exists
    /// with a different value.
    pub fn add(&mut self, key: K, value: V) -> Result<()>
    where
        K: fmt::Debug,
        V: PartialEq,
    {
        match self.map.get(&key) {
            Some(existing) if *existing == value => Ok(()),
            Some(_) => Err(duplicate_key(&key)),
            None => {
                self.map.insert(key, value);
                Ok(())
            }
        }
    }

    /// The indexer setter: adds or overwrites; returns the previous value.
    pub fn set(&mut self, key: K, value: V) -> Option<V> {
        set_keeping_key!(self.map, key, value)
    }

    /// Mutable access to a value: fails with `KeyNotFoundException`.
    pub fn get_mut<Q>(&mut self, key: &Q) -> Result<&mut V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq + fmt::Debug,
    {
        match self.map.get_mut(key) {
            Some(v) => Ok(v),
            None => Err(Exception::key_not_found(key)),
        }
    }

    /// `Remove(key)`: returns whether the key was present.
    pub fn remove<Q>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.map.remove(key).is_some()
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Enumerates the pairs.
    pub fn iter(&self) -> imbl::hashmap::Iter<'_, K, V, DefaultSharedPtr> {
        self.map.iter()
    }

    /// `ToImmutable()`: O(1).
    pub fn to_immutable(&self) -> ImmutableDictionary<K, V, S> {
        ImmutableDictionary { map: self.map.clone() }
    }
}

impl<K: Ord + Clone, V: Clone> ImmutableSortedDictionaryBuilder<K, V> {
    builder_methods!(ImmutableSortedDictionary, [Ord]);

    /// Enumerates the pairs in key order.
    pub fn iter(&self) -> imbl::ordmap::Iter<'_, K, V, DefaultSharedPtr> {
        self.map.iter()
    }
}

impl<K, V, S, Q> Index<&Q> for ImmutableDictionary<K, V, S>
where
    K: Hash + Eq + Clone + Borrow<Q>,
    V: Clone,
    S: BuildHasher + Clone,
    Q: ?Sized + Hash + Eq + fmt::Debug,
{
    type Output = V;
    /// Panics like an unhandled `KeyNotFoundException`; use
    /// [`ImmutableDictionary::get`] to handle it.
    fn index(&self, key: &Q) -> &V {
        match self.get(key) {
            Ok(v) => v,
            Err(e) => panic!("{e}"),
        }
    }
}

impl<K, V, Q> Index<&Q> for ImmutableSortedDictionary<K, V>
where
    K: Ord + Clone + Borrow<Q>,
    V: Clone,
    Q: ?Sized + Ord + fmt::Debug,
{
    type Output = V;
    /// Panics like an unhandled `KeyNotFoundException`; use
    /// [`ImmutableSortedDictionary::get`] to handle it.
    fn index(&self, key: &Q) -> &V {
        match self.get(key) {
            Ok(v) => v,
            Err(e) => panic!("{e}"),
        }
    }
}

impl<K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone + Default> FromIterator<(K, V)>
    for ImmutableDictionary<K, V, S>
{
    /// Collects the pairs; a later value overwrites an earlier one for the
    /// same key (use [`ImmutableDictionary::create_range`] to reject them).
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self { map: iter.into_iter().collect() }
    }
}

impl<K: Ord + Clone, V: Clone> FromIterator<(K, V)> for ImmutableSortedDictionary<K, V> {
    /// Collects the pairs; a later value overwrites an earlier one for the
    /// same key (use [`ImmutableSortedDictionary::create_range`] to reject them).
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self { map: iter.into_iter().collect() }
    }
}

impl<K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone> Extend<(K, V)> for ImmutableDictionaryBuilder<K, V, S> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (key, value) in iter {
            self.set(key, value);
        }
    }
}

impl<K: Ord + Clone, V: Clone> Extend<(K, V)> for ImmutableSortedDictionaryBuilder<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (key, value) in iter {
            self.set(key, value);
        }
    }
}

impl<'a, K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone> IntoIterator for &'a ImmutableDictionary<K, V, S> {
    type Item = (&'a K, &'a V);
    type IntoIter = imbl::hashmap::Iter<'a, K, V, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl<'a, K: Ord + Clone, V: Clone> IntoIterator for &'a ImmutableSortedDictionary<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = imbl::ordmap::Iter<'a, K, V, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl<K: Hash + Eq + Clone, V: Clone, S: BuildHasher + Clone> IntoIterator for ImmutableDictionary<K, V, S> {
    type Item = (K, V);
    type IntoIter = imbl::hashmap::ConsumingIter<(K, V), DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter()
    }
}

impl<K: Ord + Clone, V: Clone> IntoIterator for ImmutableSortedDictionary<K, V> {
    type Item = (K, V);
    type IntoIter = imbl::ordmap::ConsumingIter<K, V, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter()
    }
}

impl<K: Hash + Eq + Clone + fmt::Debug, V: Clone + fmt::Debug, S: BuildHasher + Clone> fmt::Debug
    for ImmutableDictionary<K, V, S>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl<K: Ord + Clone + fmt::Debug, V: Clone + fmt::Debug> fmt::Debug for ImmutableSortedDictionary<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl<K: Hash + Eq + Clone, V: Clone + PartialEq, S: BuildHasher + Clone> PartialEq for ImmutableDictionary<K, V, S> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}
impl<K: Hash + Eq + Clone, V: Clone + Eq, S: BuildHasher + Clone> Eq for ImmutableDictionary<K, V, S> {}

impl<K: Ord + Clone, V: Clone + PartialEq> PartialEq for ImmutableSortedDictionary<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}
impl<K: Ord + Clone, V: Clone + Eq> Eq for ImmutableSortedDictionary<K, V> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_dictionary() {
        let empty: ImmutableDictionary<String, i32> = ImmutableDictionary::empty();
        let a = empty.add("a".into(), 1).unwrap();
        // Same pair again: fine and unchanged; different value: ArgumentException.
        assert_eq!(a.add("a".into(), 1).unwrap(), a);
        let err = a.add("a".into(), 2).unwrap_err();
        assert!(err.is(&ExceptionKind::ArgumentException));
        assert_eq!(err.message(), r#"An element with the same key but a different value already exists. Key: '"a"'"#);
        let b = a.add_range([("b".into(), 2), ("c".into(), 3)]).unwrap();
        assert!(a.add_range([("z".into(), 0), ("a".into(), 5)]).is_err());
        assert_eq!(b.count(), 3);
        assert_eq!(b["b"], 2);
        assert!(b.get("x").unwrap_err().is(&ExceptionKind::KeyNotFoundException));
        assert_eq!(b.try_get_value("c"), Some(&3));
        assert_eq!(b.try_get_key("c").map(String::as_str), Some("c"));
        assert!(b.contains_key("a") && b.contains_value(&3) && b.contains("a", &1) && !b.contains("a", &2));
        assert_eq!(b.get_value_or_default("nope"), 0);
        let c = b.set_item("a".into(), 10).set_items([("d".into(), 4)]);
        assert_eq!(c["a"], 10);
        assert_eq!(b["a"], 1);
        assert_eq!(c.remove("a").remove("zzz").count(), 3);
        assert_eq!(c.remove_range(["a", "b"]).count(), 2);
        assert!(c.clear().is_empty());
        let mut keys: Vec<_> = c.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["a", "b", "c", "d"]);
        assert_eq!(c.values().sum::<i32>(), 19);
        assert_eq!(c.iter().count(), 4);
        assert_eq!((&c).into_iter().count() + c.clone().into_iter().count(), 8);
        let dup = ImmutableDictionary::create_range([(1, 'a'), (1, 'b')]);
        assert!(dup.is_err());
        let collected: ImmutableDictionary<i32, char> = [(1, 'a'), (1, 'b')].into_iter().collect();
        assert_eq!(collected[&1], 'b');
        assert_eq!(format!("{collected:?}"), "{1: 'b'}");
    }

    #[test]
    #[should_panic(expected = "KeyNotFoundException")]
    fn indexer_panics_like_dotnet() {
        let d: ImmutableDictionary<i32, i32> = ImmutableDictionary::empty();
        let _ = d[&1];
    }

    #[test]
    fn sorted_dictionary() {
        let d = ImmutableSortedDictionary::create_range([(3, 'c'), (1, 'a'), (2, 'b')]).unwrap();
        assert_eq!(d.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(d.values().collect::<String>(), "abc");
        assert_eq!(d.min(), Some((&1, &'a')));
        assert_eq!(d.max(), Some((&3, &'c')));
        assert_eq!(d.range(2..).count(), 2);
        assert!(d.add(1, 'x').is_err());
        assert_eq!(d.add(1, 'a').unwrap(), d);
        assert_eq!(d.set_item(0, 'z').min(), Some((&0, &'z')));
        assert_eq!(d.remove(&2).count(), 2);
        assert_eq!(d.remove_range([&1, &3]).keys().copied().collect::<Vec<_>>(), [2]);
        assert_eq!(d[&2], 'b');
        assert!(d.clear().is_empty());
        assert_eq!(format!("{d:?}"), "{1: 'a', 2: 'b', 3: 'c'}");
        let s: ImmutableSortedDictionary<String, i32> = [("b".to_string(), 2)].into_iter().collect();
        assert_eq!(s["b"], 2);
        assert_eq!(s.clone().into_iter().next(), Some(("b".to_string(), 2)));
    }

    #[test]
    fn builders() {
        let mut b = ImmutableDictionary::create_builder();
        b.add(1, "one").unwrap();
        b.add(1, "one").unwrap();
        assert!(b.add(1, "uno").is_err());
        assert_eq!(b.set(2, "two"), None);
        *b.get_mut(&2).unwrap() = "TWO";
        assert!(b.get_mut(&3).is_err());
        b.extend([(3, "three")]);
        assert!(b.remove(&3) && !b.remove(&3));
        assert_eq!(b.iter().count(), 2);
        let d = b.to_immutable();
        b.clear();
        assert_eq!(d.count(), 2);
        assert_eq!(d.to_builder().count(), 2);
        assert_eq!(b.count(), 0);

        let mut s = ImmutableSortedDictionary::create_builder();
        s.extend([(2, 'b'), (1, 'a')]);
        s.set(3, 'c');
        assert!(s.add(3, 'x').is_err());
        assert_eq!(s.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 2, 3]);
        let snapshot = s.to_immutable();
        assert!(s.remove(&1));
        assert_eq!(snapshot.count(), 3);
        assert_eq!(snapshot.to_builder().count(), 3);
    }

    #[test]
    fn custom_hasher() {
        use std::hash::BuildHasherDefault;
        type Fixed = BuildHasherDefault<std::collections::hash_map::DefaultHasher>;
        let d: ImmutableDictionary<&str, i32, Fixed> = ImmutableDictionary::with_hasher(Fixed::default());
        let d = d.set_item("x", 1);
        assert_eq!(d["x"], 1);
        assert!(d.clear().is_empty());
        assert_eq!(d.to_builder().to_immutable(), d);
    }
}
