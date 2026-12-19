//! `System.Collections.Concurrent.ConcurrentDictionary<TKey, TValue>`

use crossbeam_utils::CachePadded;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use parking_lot::{RwLock, RwLockReadGuard};
use rustnet_system::{Exception, Result};
use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hash};

/// A key, its value, and the shard version at which the value was last
/// written, so an optimistic `add_or_update` can tell whether *its* entry
/// changed while the delegate ran outside the lock.
type Item<K, V> = (K, V, u64);

struct Shard<K, V> {
    table: HashTable<Item<K, V>>,
    /// Bumped on every change; the source of the entries' stamps.
    version: u64,
}

/// One lock stripe, padded to its own cache line(s).
type ShardLock<K, V> = CachePadded<RwLock<Shard<K, V>>>;

/// `ConcurrentDictionary<TKey, TValue>`: a thread-safe hash map.
///
/// Keys are spread over independently locked shards (like .NET's lock
/// striping, sized to the machine), each a `hashbrown` table with the hash
/// computed once per operation. Reads take a shared lock, so readers never
/// block each other.
///
/// Like .NET, values come back by value: methods that return a value clone
/// it, so store `Arc<V>` for large values. Delegates passed to
/// [`get_or_add_with`](Self::get_or_add_with) and
/// [`add_or_update`](Self::add_or_update) run *outside* the lock, exactly as
/// in .NET: they may run more than once under contention, but they may
/// freely use the dictionary themselves (recursive memoization works).
///
/// ```
/// use rustnet_collections_concurrent::ConcurrentDictionary;
///
/// let hits = ConcurrentDictionary::new();
/// std::thread::scope(|s| {
///     for _ in 0..4 {
///         s.spawn(|| {
///             for page in ["/", "/docs", "/"] {
///                 hits.add_or_update(page, 1, |_, n| n + 1);
///             }
///         });
///     }
/// });
/// assert_eq!(hits.get("/").unwrap(), 8);
/// assert_eq!(hits.try_get_value("/docs"), Some(4));
/// assert_eq!(hits.get_or_add("/new", 0), 0);
/// assert_eq!(hits.count(), 3);
/// ```
pub struct ConcurrentDictionary<K, V, S = RandomState> {
    shards: Box<[ShardLock<K, V>]>,
    /// `64 - log2(shards.len())`; the shard is picked from hash bits below
    /// the top 7, which hashbrown uses for its control bytes.
    shift: u32,
    hasher: S,
}

fn default_shard_count() -> usize {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    (threads * 4).next_power_of_two()
}

impl<K: Hash + Eq, V> ConcurrentDictionary<K, V> {
    /// `new ConcurrentDictionary<TKey, TValue>()`
    pub fn new() -> Self {
        Self::with_capacity(0)
    }

    /// `new ConcurrentDictionary<TKey, TValue>(concurrencyLevel: default, capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_concurrency_level_and_hasher(default_shard_count(), capacity, RandomState::new())
    }

    /// `new ConcurrentDictionary<TKey, TValue>(concurrencyLevel, capacity)`:
    /// `concurrency_level` is the number of independently locked shards
    /// (rounded up to a power of two).
    pub fn with_concurrency_level(concurrency_level: usize, capacity: usize) -> Self {
        Self::with_concurrency_level_and_hasher(concurrency_level, capacity, RandomState::new())
    }
}

impl<K: Hash + Eq, V> Default for ConcurrentDictionary<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Hash + Eq, V, S: BuildHasher> ConcurrentDictionary<K, V, S> {
    /// `new ConcurrentDictionary<TKey, TValue>(comparer)`: the hasher stands
    /// in for .NET's `IEqualityComparer<TKey>`.
    pub fn with_hasher(hasher: S) -> Self {
        Self::with_concurrency_level_and_hasher(default_shard_count(), 0, hasher)
    }

    /// `new ConcurrentDictionary<TKey, TValue>(concurrencyLevel, capacity, comparer)`
    pub fn with_concurrency_level_and_hasher(concurrency_level: usize, capacity: usize, hasher: S) -> Self {
        let shards = concurrency_level.clamp(1, 1 << 16).next_power_of_two();
        let per_shard = capacity.div_ceil(shards);
        Self {
            shards: (0..shards)
                .map(|_| {
                    CachePadded::new(RwLock::new(Shard { table: HashTable::with_capacity(per_shard), version: 0 }))
                })
                .collect(),
            shift: 64 - shards.trailing_zeros(),
            hasher,
        }
    }

    #[inline]
    fn locate<Q: ?Sized + Hash>(&self, key: &Q) -> (u64, &RwLock<Shard<K, V>>) {
        let hash = self.hasher.hash_one(key);
        // With one shard, `shift` is 64 and `checked_shr` yields `None`.
        let index = (hash << 7).checked_shr(self.shift).unwrap_or(0) as usize;
        (hash, &self.shards[index])
    }

    #[inline]
    fn rehash(&self) -> impl Fn(&Item<K, V>) -> u64 + '_ {
        |(k, ..)| self.hasher.hash_one(k)
    }

    /// `Count`: a moment-in-time count (briefly locks every shard).
    pub fn count(&self) -> usize {
        self.read_all().iter().map(|s| s.table.len()).sum()
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.shards.iter().all(|s| s.read().table.is_empty())
    }

    /// `TryAdd(key, value)`: returns `false` and leaves the dictionary
    /// unchanged if the key exists.
    pub fn try_add(&self, key: K, value: V) -> bool {
        let (hash, shard) = self.locate(&key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        match table.entry(hash, |(k, ..)| *k == key, self.rehash()) {
            Entry::Occupied(_) => false,
            Entry::Vacant(e) => {
                *version += 1;
                e.insert((key, value, *version));
                true
            }
        }
    }

    /// `ContainsKey(key)`
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        let (hash, shard) = self.locate(key);
        shard.read().table.find(hash, |(k, ..)| k.borrow() == key).is_some()
    }

    /// Runs `f` on the value for `key` under the shard's read lock, without
    /// cloning it. `f` must not write to this dictionary (it would deadlock).
    pub fn with_value<Q, R>(&self, key: &Q, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        let (hash, shard) = self.locate(key);
        let shard = shard.read();
        shard.table.find(hash, |(k, ..)| k.borrow() == key).map(|(_, v, _)| f(v))
    }

    /// `TryGetValue(key, out value)`
    pub fn try_get_value<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
        V: Clone,
    {
        self.with_value(key, V::clone)
    }

    /// The indexer getter `dict[key]`: fails with `KeyNotFoundException`.
    pub fn get<Q>(&self, key: &Q) -> Result<V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq + fmt::Debug,
        V: Clone,
    {
        self.try_get_value(key).ok_or_else(|| Exception::key_not_found(key))
    }

    /// The indexer setter `dict[key] = value`: adds or overwrites. Returns
    /// the previous value, if any.
    pub fn set(&self, key: K, value: V) -> Option<V> {
        let (hash, shard) = self.locate(&key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        *version += 1;
        match table.entry(hash, |(k, ..)| *k == key, self.rehash()) {
            Entry::Occupied(e) => {
                let (_, current, stamp) = e.into_mut();
                *stamp = *version;
                Some(std::mem::replace(current, value))
            }
            Entry::Vacant(e) => {
                e.insert((key, value, *version));
                None
            }
        }
    }

    /// `TryRemove(key, out value)`
    pub fn try_remove<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.try_remove_entry(key).map(|(_, v)| v)
    }

    /// `TryRemove(key, out value)`, returning the stored key too.
    pub fn try_remove_entry<Q>(&self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        let (hash, shard) = self.locate(key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        let entry = table.find_entry(hash, |(k, ..)| k.borrow() == key).ok()?;
        *version += 1;
        let ((k, v, _), _) = entry.remove();
        Some((k, v))
    }

    /// `TryRemove(KeyValuePair)`: removes the key only if it maps to `value`.
    pub fn try_remove_pair<Q>(&self, key: &Q, value: &V) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
        V: PartialEq,
    {
        let (hash, shard) = self.locate(key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        match table.find_entry(hash, |(k, ..)| k.borrow() == key) {
            Ok(entry) if entry.get().1 == *value => {
                entry.remove();
                *version += 1;
                true
            }
            _ => false,
        }
    }

    /// `TryUpdate(key, newValue, comparisonValue)`: sets `key` to
    /// `new_value` only if it currently maps to `comparison_value`.
    pub fn try_update<Q>(&self, key: &Q, new_value: V, comparison_value: &V) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
        V: PartialEq,
    {
        let (hash, shard) = self.locate(key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        match table.find_mut(hash, |(k, ..)| k.borrow() == key) {
            Some((_, current, stamp)) if *current == *comparison_value => {
                *current = new_value;
                *version += 1;
                *stamp = *version;
                true
            }
            _ => false,
        }
    }

    /// `GetOrAdd(key, value)`: the existing value, or `value` after adding it.
    pub fn get_or_add(&self, key: K, value: V) -> V
    where
        V: Clone,
    {
        let (hash, shard) = self.locate(&key);
        let mut shard = shard.write();
        let Shard { table, version } = &mut *shard;
        match table.entry(hash, |(k, ..)| *k == key, self.rehash()) {
            Entry::Occupied(e) => e.get().1.clone(),
            Entry::Vacant(e) => {
                *version += 1;
                e.insert((key, value, *version)).get().1.clone()
            }
        }
    }

    /// `GetOrAdd(key, valueFactory)`: the existing value, or the factory's
    /// value after adding it. The factory runs outside the lock (so it may
    /// use this dictionary); if another thread adds the key first, its value
    /// wins and the factory's result is dropped, as in .NET.
    pub fn get_or_add_with(&self, key: K, value_factory: impl FnOnce(&K) -> V) -> V
    where
        V: Clone,
    {
        if let Some(v) = self.try_get_value(&key) {
            return v;
        }
        let value = value_factory(&key);
        self.get_or_add(key, value)
    }

    /// `AddOrUpdate(key, addValue, updateValueFactory)`: adds `add_value`, or
    /// replaces the existing value with `update(key, existing)`. Returns the
    /// value now stored.
    ///
    /// `update` runs outside the lock (so it may use this dictionary) and is
    /// retried if another thread changed this key meanwhile, so it may run
    /// more than once.
    pub fn add_or_update(&self, key: K, add_value: V, mut update: impl FnMut(&K, &V) -> V) -> V
    where
        V: Clone,
    {
        self.add_or_update_impl(
            key,
            Some(add_value),
            |_| unreachable!("the add value is kept for retries"),
            &mut update,
        )
    }

    /// `AddOrUpdate(key, addValueFactory, updateValueFactory)`: like
    /// [`add_or_update`](Self::add_or_update) with a factory for the added
    /// value. The add factory runs at most once; `update` may run more than
    /// once under contention.
    pub fn add_or_update_with(
        &self,
        key: K,
        mut add_value_factory: impl FnMut(&K) -> V,
        mut update: impl FnMut(&K, &V) -> V,
    ) -> V
    where
        V: Clone,
    {
        self.add_or_update_impl(key, None, &mut add_value_factory, &mut update)
    }

    /// The optimistic loop behind `AddOrUpdate`, as in .NET: read the
    /// entry, run a delegate unlocked, then commit only if the entry is as it
    /// was read (still absent, or unchanged since its stamp); otherwise
    /// retry. Writes to other keys in the shard do not force a retry. A
    /// value made for an add that lost the race is kept for the next add
    /// attempt, so the add factory runs at most once.
    fn add_or_update_impl(
        &self,
        key: K,
        mut pending_add: Option<V>,
        mut add: impl FnMut(&K) -> V,
        update: &mut dyn FnMut(&K, &V) -> V,
    ) -> V
    where
        V: Clone,
    {
        let (hash, shard) = self.locate(&key);
        loop {
            let existing = shard.read().table.find(hash, |(k, ..)| *k == key).map(|(_, v, stamp)| (v.clone(), *stamp));
            match existing {
                Some((old, seen)) => {
                    let new_value = update(&key, &old);
                    drop(old);
                    let mut shard = shard.write();
                    let Shard { table, version } = &mut *shard;
                    if let Some((_, current, stamp)) = table.find_mut(hash, |(k, ..)| *k == key) {
                        if *stamp == seen {
                            *version += 1;
                            *stamp = *version;
                            *current = new_value.clone();
                            return new_value;
                        }
                    }
                }
                None => {
                    let new_value = pending_add.take().unwrap_or_else(|| add(&key));
                    let mut shard = shard.write();
                    let Shard { table, version } = &mut *shard;
                    match table.entry(hash, |(k, ..)| *k == key, self.rehash()) {
                        Entry::Vacant(e) => {
                            *version += 1;
                            e.insert((key, new_value.clone(), *version));
                            return new_value;
                        }
                        Entry::Occupied(_) => pending_add = Some(new_value),
                    }
                }
            }
        }
    }

    fn read_all(&self) -> Vec<RwLockReadGuard<'_, Shard<K, V>>> {
        // Always in index order: the only multi-lock path, so no deadlock.
        self.shards.iter().map(|s| s.read()).collect()
    }

    /// `Clear()`: removes everything atomically.
    pub fn clear(&self) {
        let mut guards: Vec<_> = self.shards.iter().map(|s| s.write()).collect();
        let removed: Vec<HashTable<Item<K, V>>> = guards
            .iter_mut()
            .map(|g| {
                g.version += 1;
                std::mem::take(&mut g.table)
            })
            .collect();
        drop(guards);
        // Drop the entries outside the locks.
        drop(removed);
    }

    /// `Keys`: a moment-in-time copy of the keys.
    pub fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        self.read_all().iter().flat_map(|s| s.table.iter().map(|(k, ..)| k.clone())).collect()
    }

    /// `Values`: a moment-in-time copy of the values.
    pub fn values(&self) -> Vec<V>
    where
        V: Clone,
    {
        self.read_all().iter().flat_map(|s| s.table.iter().map(|(_, v, _)| v.clone())).collect()
    }

    /// `ToArray()`: a moment-in-time copy of the pairs.
    pub fn to_array(&self) -> Vec<(K, V)>
    where
        K: Clone,
        V: Clone,
    {
        self.read_all().iter().flat_map(|s| s.table.iter().map(|(k, v, _)| (k.clone(), v.clone()))).collect()
    }

    /// `GetEnumerator()`: enumerates clones of the pairs, one shard at a
    /// time. Like .NET's enumerator it is safe to use while other threads
    /// modify the dictionary, and is not a snapshot: it may or may not see
    /// changes made after it started.
    pub fn iter(&self) -> Iter<'_, K, V, S>
    where
        K: Clone,
        V: Clone,
    {
        Iter { dictionary: self, shard: 0, buffer: Vec::new().into_iter() }
    }
}

/// Enumerator of a [`ConcurrentDictionary`]: clones each shard's pairs under
/// its read lock, then yields them unlocked.
pub struct Iter<'a, K, V, S> {
    dictionary: &'a ConcurrentDictionary<K, V, S>,
    shard: usize,
    buffer: std::vec::IntoIter<(K, V)>,
}

impl<K: Clone, V: Clone, S> Iterator for Iter<'_, K, V, S> {
    type Item = (K, V);
    fn next(&mut self) -> Option<(K, V)> {
        loop {
            if let Some(pair) = self.buffer.next() {
                return Some(pair);
            }
            let shard = self.dictionary.shards.get(self.shard)?;
            self.shard += 1;
            self.buffer =
                shard.read().table.iter().map(|(k, v, _)| (k.clone(), v.clone())).collect::<Vec<_>>().into_iter();
        }
    }
}

impl<'a, K: Hash + Eq + Clone, V: Clone, S: BuildHasher> IntoIterator for &'a ConcurrentDictionary<K, V, S> {
    type Item = (K, V);
    type IntoIter = Iter<'a, K, V, S>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K, V, S> IntoIterator for ConcurrentDictionary<K, V, S> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;
    fn into_iter(self) -> IntoIter<K, V> {
        let tables: Vec<_> =
            self.shards.into_vec().into_iter().map(|s| CachePadded::into_inner(s).into_inner().table).collect();
        IntoIter { inner: tables.into_iter().flatten() }
    }
}

/// Owning iterator over a [`ConcurrentDictionary`]'s pairs.
pub struct IntoIter<K, V> {
    inner: std::iter::Flatten<std::vec::IntoIter<HashTable<Item<K, V>>>>,
}

impl<K, V> Iterator for IntoIter<K, V> {
    type Item = (K, V);
    fn next(&mut self) -> Option<(K, V)> {
        self.inner.next().map(|(k, v, _)| (k, v))
    }
}

impl<K: Hash + Eq, V> FromIterator<(K, V)> for ConcurrentDictionary<K, V> {
    /// A later value overwrites an earlier one for the same key.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let dictionary = Self::with_capacity(iter.size_hint().0);
        for (k, v) in iter {
            dictionary.set(k, v);
        }
        dictionary
    }
}

impl<K: Hash + Eq, V, S: BuildHasher> Extend<(K, V)> for &ConcurrentDictionary<K, V, S> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.set(k, v);
        }
    }
}

impl<K: Hash + Eq + Clone + fmt::Debug, V: Clone + fmt::Debug, S: BuildHasher> fmt::Debug
    for ConcurrentDictionary<K, V, S>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.to_array()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn add_or_update_ignores_writes_to_other_keys() {
        // One shard, so every write bumps the shard version; only changes
        // to the key itself may force the delegates to run again.
        let d = ConcurrentDictionary::with_concurrency_level_and_hasher(1, 0, RandomState::new());
        let mut add_calls = 0;
        let mut update_calls = 0;
        let v = d.add_or_update_with(
            "k",
            |_| {
                add_calls += 1;
                d.set("other", 1); // a write to the shard mid-delegate
                1
            },
            |_, _| unreachable!(),
        );
        assert_eq!((v, add_calls), (1, 1));
        let v = d.add_or_update("k", 0, |_, old| {
            update_calls += 1;
            d.set("other", 2);
            old + 1
        });
        assert_eq!((v, update_calls), (2, 1));
        // A change to the key itself does force a retry.
        let mut first = true;
        let v = d.add_or_update("k", 0, |_, old| {
            if std::mem::take(&mut first) {
                d.set("k", 10);
            }
            old + 1
        });
        assert_eq!(v, 11);
    }

    #[test]
    fn add_or_update_races_with_adds_and_removes() {
        // Value-form adds that lose the race keep their value for the next
        // attempt instead of running out of it.
        let d = ConcurrentDictionary::with_concurrency_level(1, 0);
        std::thread::scope(|s| {
            for t in 0..4 {
                let d = &d;
                s.spawn(move || {
                    for i in 0..2_000 {
                        if (t + i) % 3 == 0 {
                            d.try_remove(&(i % 4));
                        } else {
                            d.add_or_update(i % 4, String::from("a"), |_, old| format!("{}", old.len()));
                        }
                    }
                });
            }
        });
        assert!(d.count() <= 4);
    }

    #[test]
    fn single_threaded_api() {
        let d = ConcurrentDictionary::new();
        assert!(d.is_empty());
        assert!(d.try_add("a".to_string(), 1));
        assert!(!d.try_add("a".to_string(), 2));
        assert_eq!(d.get("a").unwrap(), 1);
        assert!(d.get("b").unwrap_err().is(&ExceptionKind::KeyNotFoundException));
        assert_eq!(d.set("b".into(), 2), None);
        assert_eq!(d.set("b".into(), 3), Some(2));
        assert!(d.contains_key("b"));
        assert_eq!(d.with_value("b", |v| v * 10), Some(30));
        assert!(!d.try_update("b", 9, &2));
        assert!(d.try_update("b", 4, &3));
        assert!(!d.try_remove_pair("b", &3));
        assert!(d.try_remove_pair("b", &4));
        assert_eq!(d.try_remove("a"), Some(1));
        assert_eq!(d.try_remove("a"), None);
        assert_eq!(d.get_or_add("c".into(), 5), 5);
        assert_eq!(d.get_or_add("c".into(), 6), 5);
        assert_eq!(d.get_or_add_with("d".into(), |k| k.len() as i32), 1);
        assert_eq!(d.add_or_update("c".into(), 0, |_, v| v + 1), 6);
        assert_eq!(d.add_or_update_with("e".into(), |_| 7, |_, v| v + 1), 7);
        assert_eq!(d.try_remove_entry("e"), Some(("e".to_string(), 7)));
        let mut keys = d.keys();
        keys.sort();
        assert_eq!(keys, ["c", "d"]);
        assert_eq!(d.values().iter().sum::<i32>(), 7);
        assert_eq!(d.iter().count(), 2);
        assert_eq!(d.to_array().len(), 2);
        assert_eq!(d.count(), 2);
        d.clear();
        assert!(d.is_empty());
        let d: ConcurrentDictionary<i32, i32> = [(1, 1), (1, 2)].into_iter().collect();
        assert_eq!(format!("{d:?}"), "{1: 2}");
        assert_eq!(d.into_iter().collect::<Vec<_>>(), [(1, 2)]);
    }

    #[test]
    fn one_shard_works() {
        let d = ConcurrentDictionary::with_concurrency_level(1, 10);
        (0..100).for_each(|i| assert!(d.try_add(i, i)));
        assert_eq!(d.count(), 100);
    }

    #[test]
    fn concurrent_add_or_update_counts_exactly() {
        let (threads, per) = if cfg!(miri) { (2, 50) } else { (8, 10_000) };
        let d = ConcurrentDictionary::with_concurrency_level(4, 0);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| (0..per).for_each(|i| _ = d.add_or_update(i % 16, 1, |_, n| n + 1)));
            }
        });
        assert_eq!(d.values().iter().sum::<usize>(), threads * per);
    }

    #[test]
    fn delegates_may_use_the_dictionary() {
        // Recursive memoization: the factory calls back into the dictionary.
        fn fib(memo: &ConcurrentDictionary<u64, u64>, n: u64) -> u64 {
            if n < 2 {
                return n;
            }
            memo.get_or_add_with(n, |&n| fib(memo, n - 1) + fib(memo, n - 2))
        }
        let memo = ConcurrentDictionary::with_concurrency_level(1, 0);
        assert_eq!(fib(&memo, 80), 23_416_728_348_467_685);
        let calls = AtomicUsize::new(0);
        memo.add_or_update(1000, 0, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            memo.count() as u64
        });
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(memo.add_or_update(1000, 0, |_, _| memo.count() as u64), 80);
    }

    #[test]
    fn readers_iterate_while_writers_write() {
        let d = ConcurrentDictionary::new();
        let n = if cfg!(miri) { 50 } else { 20_000 };
        std::thread::scope(|s| {
            s.spawn(|| (0..n).for_each(|i| _ = d.set(i, i)));
            s.spawn(|| {
                for _ in 0..10 {
                    assert!(d.iter().all(|(k, v)| k == v));
                }
            });
        });
        assert_eq!(d.count(), n);
    }
}
