//! `ImmutableHashSet<T>`, `ImmutableSortedSet<T>` and their builders.

use crate::errors::index_out_of_range;
use imbl::shared_ptr::DefaultSharedPtr;
use imbl::{GenericHashMap, OrdSet};
use rustnet_system::Result;
use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::Bound;

/// A hash set stored as a map to `()`: `imbl::HashSet` cannot return the
/// stored element for an equal one (`TryGetValue`), a map can.
struct HashSetOf<T, S> {
    map: GenericHashMap<T, (), S, DefaultSharedPtr>,
}

impl<T: Clone, S: Clone> Clone for HashSetOf<T, S> {
    fn clone(&self) -> Self {
        Self { map: self.map.clone() }
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone + Default> Default for HashSetOf<T, S> {
    fn default() -> Self {
        Self { map: GenericHashMap::default() }
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> HashSetOf<T, S> {
    fn with_hasher(hasher: S) -> Self {
        Self { map: GenericHashMap::with_hasher(hasher) }
    }
    fn len(&self) -> usize {
        self.map.len()
    }
    fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    fn contains<Q: ?Sized + Hash + Eq>(&self, value: &Q) -> bool
    where
        T: Borrow<Q>,
    {
        self.map.contains_key(value)
    }
    fn get<Q: ?Sized + Hash + Eq>(&self, value: &Q) -> Option<&T>
    where
        T: Borrow<Q>,
    {
        self.map.get_key_value(value).map(|(k, _)| k)
    }
    fn update(&self, value: T) -> Self {
        Self { map: self.map.update(value, ()) }
    }
    fn without<Q: ?Sized + Hash + Eq>(&self, value: &Q) -> Self
    where
        T: Borrow<Q>,
    {
        Self { map: self.map.without(value) }
    }
    fn insert(&mut self, value: T) -> Option<()> {
        self.map.insert(value, ())
    }
    fn remove<Q: ?Sized + Hash + Eq>(&mut self, value: &Q) -> Option<()>
    where
        T: Borrow<Q>,
    {
        self.map.remove(value)
    }
    fn is_subset(&self, other: &Self) -> bool {
        self.map.is_submap(&other.map)
    }
    fn is_proper_subset(&self, other: &Self) -> bool {
        self.map.is_proper_submap(&other.map)
    }
    fn iter(&self) -> imbl::hashmap::Keys<'_, T, (), DefaultSharedPtr> {
        self.map.keys()
    }
    fn clear(&mut self) {
        self.map.clear();
    }
    fn new_from_self(&self) -> Self {
        Self::with_hasher(self.map.hasher().clone())
    }
}

/// The element iterator of an [`ImmutableHashSet`].
pub type HashSetIter<'a, T> = imbl::hashmap::Keys<'a, T, (), DefaultSharedPtr>;
/// The consuming iterator of an [`ImmutableHashSet`].
pub type HashSetIntoIter<T> = std::iter::Map<imbl::hashmap::ConsumingIter<(T, ()), DefaultSharedPtr>, fn((T, ())) -> T>;

/// The read-only and persistent set methods shared by both sets. `$q` is the
/// bound a borrowed lookup value needs.
macro_rules! set_methods {
    ([$($q:tt)*]) => {
        /// `Count`
        pub fn count(&self) -> usize {
            self.set.len()
        }

        /// `IsEmpty`
        pub fn is_empty(&self) -> bool {
            self.set.is_empty()
        }

        /// `Contains(value)`
        pub fn contains<Q>(&self, value: &Q) -> bool
        where
            T: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.set.contains(value)
        }

        /// `TryGetValue(equalValue, out actualValue)`
        pub fn try_get_value<Q>(&self, equal_value: &Q) -> Option<&T>
        where
            T: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.set.get(equal_value)
        }

        /// `Add(value)`: an unchanged clone (keeping the stored element) if an
        /// equal value is already present.
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn add(&self, value: T) -> Self {
            if self.set.contains(&value) {
                return self.clone();
            }
            Self { set: self.set.update(value) }
        }

        /// `Remove(value)`: an unchanged clone if `value` is absent.
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn remove<Q>(&self, value: &Q) -> Self
        where
            T: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            Self { set: self.set.without(value) }
        }

        /// `Union(other)`
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn union(&self, other: impl IntoIterator<Item = T>) -> Self {
            let mut set = self.set.clone();
            for x in other {
                // Keep the stored element when an equal one is already present.
                if !set.contains(&x) {
                    set.insert(x);
                }
            }
            Self { set }
        }

        /// `Intersect(other)`
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn intersect(&self, other: impl IntoIterator<Item = T>) -> Self {
            let mut set = self.set.new_from_self();
            for x in other {
                // Like .NET, the result holds `other`'s first equal element.
                if self.set.contains(&x) && !set.contains(&x) {
                    set.insert(x);
                }
            }
            Self { set }
        }

        /// `Except(other)`
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn except(&self, other: impl IntoIterator<Item = T>) -> Self {
            let mut set = self.set.clone();
            for x in other {
                set.remove(&x);
            }
            Self { set }
        }

        /// `SymmetricExcept(other)`
        #[must_use = "an immutable set is never changed in place; use the returned set"]
        pub fn symmetric_except(&self, other: impl IntoIterator<Item = T>) -> Self {
            let other: Self = Self { set: self.set.new_from_self() }.union(other);
            let mut set = self.set.clone();
            for x in other.set.iter() {
                if set.remove(x).is_none() {
                    set.insert(x.clone());
                }
            }
            Self { set }
        }

        /// `IsSubsetOf(other)`
        pub fn is_subset_of(&self, other: &Self) -> bool {
            self.set.is_subset(&other.set)
        }

        /// `IsProperSubsetOf(other)`
        pub fn is_proper_subset_of(&self, other: &Self) -> bool {
            self.set.is_proper_subset(&other.set)
        }

        /// `IsSupersetOf(other)`
        pub fn is_superset_of(&self, other: &Self) -> bool {
            other.set.is_subset(&self.set)
        }

        /// `IsProperSupersetOf(other)`
        pub fn is_proper_superset_of(&self, other: &Self) -> bool {
            other.set.is_proper_subset(&self.set)
        }

        /// `Overlaps(other)`
        pub fn overlaps(&self, other: &Self) -> bool {
            let (small, large) = if self.set.len() <= other.set.len() { (self, other) } else { (other, self) };
            small.set.iter().any(|x| large.set.contains(x))
        }

        /// `SetEquals(other)`
        pub fn set_equals(&self, other: &Self) -> bool {
            self.set.len() == other.set.len() && self.set.is_subset(&other.set)
        }
    };
}

/// Builder methods shared by both set builders.
macro_rules! set_builder_methods {
    ([$($q:tt)*]) => {
        /// `Count`
        pub fn count(&self) -> usize {
            self.set.len()
        }

        /// `Add(item)`: returns `false` if the item was already present.
        pub fn add(&mut self, item: T) -> bool {
            // Like .NET, an equal element already present is kept.
            if self.set.contains(&item) {
                return false;
            }
            self.set.insert(item);
            true
        }

        /// `Remove(item)`: returns whether the item was present.
        pub fn remove<Q>(&mut self, item: &Q) -> bool
        where
            T: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.set.remove(item).is_some()
        }

        /// `Contains(item)`
        pub fn contains<Q>(&self, item: &Q) -> bool
        where
            T: Borrow<Q>,
            Q: ?Sized + $($q)*,
        {
            self.set.contains(item)
        }

        /// `UnionWith(other)`
        pub fn union_with(&mut self, other: impl IntoIterator<Item = T>) {
            for x in other {
                self.add(x);
            }
        }

        /// `ExceptWith(other)`
        pub fn except_with(&mut self, other: impl IntoIterator<Item = T>) {
            for x in other {
                self.set.remove(&x);
            }
        }

        /// `IntersectWith(other)`
        pub fn intersect_with(&mut self, other: impl IntoIterator<Item = T>) {
            let mut kept = self.set.new_from_self();
            for x in other {
                // Like .NET, the result holds `other`'s first equal element.
                if self.set.contains(&x) && !kept.contains(&x) {
                    kept.insert(x);
                }
            }
            self.set = kept;
        }

        /// `Clear()`
        pub fn clear(&mut self) {
            self.set.clear();
        }
    };
}

/// Builds an empty `OrdSet` (the hash set has its own `new_from_self`).
trait NewFromSelf {
    fn new_from_self(&self) -> Self;
}

impl<T: Ord + Clone> NewFromSelf for OrdSet<T> {
    fn new_from_self(&self) -> Self {
        OrdSet::new()
    }
}

/// `ImmutableHashSet<T>`: a persistent hash set ([`imbl::HashSet`]). Every
/// "modifying" method returns a new set in O(log n) that shares structure
/// with `self`; cloning is O(1). The hasher `S` stands in for .NET's
/// equality comparer.
///
/// ```
/// use rustnet_collections_immutable::ImmutableHashSet;
///
/// let a: ImmutableHashSet<i32> = [1, 2, 3].into_iter().collect();
/// let b = a.add(4).remove(&1);
/// assert!(a.contains(&1) && !b.contains(&1));
/// assert_eq!(a.intersect([2, 3, 9]).count(), 2);
/// assert!(a.overlaps(&b));
/// ```
pub struct ImmutableHashSet<T, S = RandomState> {
    set: HashSetOf<T, S>,
}

impl<T: Clone, S: Clone> Clone for ImmutableHashSet<T, S> {
    fn clone(&self) -> Self {
        Self { set: self.set.clone() }
    }
}

impl<T: Hash + Eq + Clone> ImmutableHashSet<T> {
    /// `ImmutableHashSet<T>.Empty`
    pub fn empty() -> Self {
        Self { set: HashSetOf::default() }
    }

    /// `ImmutableHashSet.CreateRange(items)`
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        items.into_iter().collect()
    }

    /// `ImmutableHashSet.CreateBuilder<T>()`
    pub fn create_builder() -> ImmutableHashSetBuilder<T> {
        ImmutableHashSetBuilder { set: HashSetOf::default() }
    }
}

impl<T: Hash + Eq + Clone> Default for ImmutableHashSet<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> ImmutableHashSet<T, S> {
    /// `ImmutableHashSet.Create<T>(equalityComparer)`: an empty set with a
    /// custom hasher.
    pub fn with_hasher(hasher: S) -> Self {
        Self { set: HashSetOf::with_hasher(hasher) }
    }

    set_methods!([Hash + Eq]);

    /// `Clear()`: an empty set with the same hasher.
    #[must_use = "an immutable set is never changed in place; use the returned set"]
    pub fn clear(&self) -> Self {
        Self { set: self.set.new_from_self() }
    }

    /// Enumerates the elements (in no particular order).
    pub fn iter(&self) -> HashSetIter<'_, T> {
        self.set.iter()
    }

    /// `ToBuilder()`: O(1).
    pub fn to_builder(&self) -> ImmutableHashSetBuilder<T, S> {
        ImmutableHashSetBuilder { set: self.set.clone() }
    }
}

/// `ImmutableSortedSet<T>`: a persistent set kept in order
/// ([`imbl::OrdSet`], a B-tree). Every "modifying" method returns a new set
/// in O(log n); cloning is O(1). The order is `T`'s [`Ord`].
///
/// ```
/// use rustnet_collections_immutable::ImmutableSortedSet;
///
/// let s = ImmutableSortedSet::create_range([5, 1, 3]);
/// assert_eq!(s.min(), Some(&1));
/// assert_eq!(s.max(), Some(&5));
/// assert_eq!(s.add(2).iter().copied().collect::<Vec<_>>(), [1, 2, 3, 5]);
/// assert_eq!(s.get(1).unwrap(), &3);
/// ```
pub struct ImmutableSortedSet<T> {
    set: OrdSet<T>,
}

impl<T: Clone> Clone for ImmutableSortedSet<T> {
    fn clone(&self) -> Self {
        Self { set: self.set.clone() }
    }
}

impl<T: Ord + Clone> Default for ImmutableSortedSet<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T: Ord + Clone> ImmutableSortedSet<T> {
    /// `ImmutableSortedSet<T>.Empty`
    pub fn empty() -> Self {
        Self { set: OrdSet::new() }
    }

    /// `ImmutableSortedSet.CreateRange(items)`
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        items.into_iter().collect()
    }

    /// `ImmutableSortedSet.CreateBuilder<T>()`
    pub fn create_builder() -> ImmutableSortedSetBuilder<T> {
        ImmutableSortedSetBuilder { set: OrdSet::new() }
    }

    set_methods!([Ord]);

    /// `Clear()`
    #[must_use = "an immutable set is never changed in place; use the returned set"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// `Min`
    pub fn min(&self) -> Option<&T> {
        self.set.get_min()
    }

    /// `Max`
    pub fn max(&self) -> Option<&T> {
        self.set.get_max()
    }

    /// The indexer `set[index]`: the element at `index` in sort order. Fails
    /// with `ArgumentOutOfRangeException`. O(n): the B-tree does not track
    /// subtree sizes, so prefer [`iter`](Self::iter) for sequential access.
    pub fn get(&self, index: usize) -> Result<&T> {
        self.set.iter().nth(index).ok_or_else(index_out_of_range)
    }

    /// `IndexOf(item)`: the position in sort order. O(n).
    pub fn index_of<Q>(&self, item: &Q) -> Option<usize>
    where
        T: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        if !self.set.contains(item) {
            return None;
        }
        Some(self.set.range::<_, Q>((Bound::Unbounded, Bound::Excluded(item))).count())
    }

    /// `Reverse()`: the elements in descending order.
    pub fn reverse(&self) -> std::iter::Rev<imbl::ordset::Iter<'_, T, DefaultSharedPtr>> {
        self.set.iter().rev()
    }

    /// The elements in `range`, in order (`GetViewBetween`).
    pub fn range<R, Q>(&self, range: R) -> imbl::ordset::RangedIter<'_, T, DefaultSharedPtr>
    where
        R: std::ops::RangeBounds<Q>,
        T: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.set.range(range)
    }

    /// Enumerates the elements in order.
    pub fn iter(&self) -> imbl::ordset::Iter<'_, T, DefaultSharedPtr> {
        self.set.iter()
    }

    /// `ToBuilder()`: O(1).
    pub fn to_builder(&self) -> ImmutableSortedSetBuilder<T> {
        ImmutableSortedSetBuilder { set: self.set.clone() }
    }
}

/// `ImmutableHashSet<T>.Builder`: a mutable set that converts to and from
/// [`ImmutableHashSet`] in O(1).
pub struct ImmutableHashSetBuilder<T, S = RandomState> {
    set: HashSetOf<T, S>,
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> ImmutableHashSetBuilder<T, S> {
    set_builder_methods!([Hash + Eq]);

    /// Enumerates the elements.
    pub fn iter(&self) -> HashSetIter<'_, T> {
        self.set.iter()
    }

    /// `ToImmutable()`: O(1).
    pub fn to_immutable(&self) -> ImmutableHashSet<T, S> {
        ImmutableHashSet { set: self.set.clone() }
    }
}

/// `ImmutableSortedSet<T>.Builder`: a mutable sorted set that converts to
/// and from [`ImmutableSortedSet`] in O(1).
pub struct ImmutableSortedSetBuilder<T> {
    set: OrdSet<T>,
}

impl<T: Ord + Clone> ImmutableSortedSetBuilder<T> {
    set_builder_methods!([Ord]);

    /// Enumerates the elements in order.
    pub fn iter(&self) -> imbl::ordset::Iter<'_, T, DefaultSharedPtr> {
        self.set.iter()
    }

    /// `ToImmutable()`: O(1).
    pub fn to_immutable(&self) -> ImmutableSortedSet<T> {
        ImmutableSortedSet { set: self.set.clone() }
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone + Default> FromIterator<T> for ImmutableHashSet<T, S> {
    /// Keeps the first of several equal elements, like .NET's `CreateRange`.
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut builder = ImmutableHashSetBuilder { set: HashSetOf::default() };
        builder.union_with(iter);
        builder.to_immutable()
    }
}

impl<T: Ord + Clone> FromIterator<T> for ImmutableSortedSet<T> {
    /// Keeps the first of several equal elements, like .NET's `CreateRange`.
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        // A stable sort plus `dedup` keeps the first of equal elements, and
        // collecting sorted, distinct input lets imbl build the tree in O(n).
        let mut items: Vec<T> = iter.into_iter().collect();
        if !items.is_sorted() {
            items.sort();
        }
        items.dedup();
        Self { set: items.into_iter().collect() }
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> Extend<T> for ImmutableHashSetBuilder<T, S> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.union_with(iter);
    }
}

impl<T: Ord + Clone> Extend<T> for ImmutableSortedSetBuilder<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.union_with(iter);
    }
}

impl<'a, T: Hash + Eq + Clone, S: BuildHasher + Clone> IntoIterator for &'a ImmutableHashSet<T, S> {
    type Item = &'a T;
    type IntoIter = HashSetIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.set.iter()
    }
}

impl<'a, T: Ord + Clone> IntoIterator for &'a ImmutableSortedSet<T> {
    type Item = &'a T;
    type IntoIter = imbl::ordset::Iter<'a, T, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.set.iter()
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> IntoIterator for ImmutableHashSet<T, S> {
    type Item = T;
    type IntoIter = HashSetIntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.set.map.into_iter().map(|(v, ())| v)
    }
}

impl<T: Ord + Clone> IntoIterator for ImmutableSortedSet<T> {
    type Item = T;
    type IntoIter = imbl::ordset::ConsumingIter<T, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.set.into_iter()
    }
}

impl<T: Hash + Eq + Clone + fmt::Debug, S: BuildHasher + Clone> fmt::Debug for ImmutableHashSet<T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.set.iter()).finish()
    }
}

impl<T: Ord + Clone + fmt::Debug> fmt::Debug for ImmutableSortedSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.set.iter()).finish()
    }
}

impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> PartialEq for ImmutableHashSet<T, S> {
    fn eq(&self, other: &Self) -> bool {
        self.set_equals(other)
    }
}
impl<T: Hash + Eq + Clone, S: BuildHasher + Clone> Eq for ImmutableHashSet<T, S> {}

impl<T: Ord + Clone> PartialEq for ImmutableSortedSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.set == other.set
    }
}
impl<T: Ord + Clone> Eq for ImmutableSortedSet<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn hash_set_operations() {
        let a = ImmutableHashSet::create_range([1, 2, 3]);
        let b = ImmutableHashSet::create_range([3, 4]);
        assert_eq!(a.add(3), a);
        assert_eq!(a.remove(&9), a);
        assert_eq!(a.union([4, 5]).count(), 5);
        assert_eq!(a.intersect([3, 4, 3]), ImmutableHashSet::create_range([3]));
        assert_eq!(a.except([1, 9]), ImmutableHashSet::create_range([2, 3]));
        assert_eq!(a.symmetric_except([3, 4, 4]), ImmutableHashSet::create_range([1, 2, 4]));
        assert!(a.overlaps(&b) && !a.overlaps(&ImmutableHashSet::create_range([7])));
        let sub = ImmutableHashSet::create_range([1, 2]);
        assert!(sub.is_subset_of(&a) && sub.is_proper_subset_of(&a) && !a.is_proper_subset_of(&a));
        assert!(a.is_superset_of(&sub) && a.is_proper_superset_of(&sub));
        assert!(a.set_equals(&a.clone()) && !a.set_equals(&b));
        assert_eq!(a.try_get_value(&2), Some(&2));
        assert!(a.clear().is_empty());
        assert_eq!(a.iter().sum::<i32>(), 6);
        assert_eq!(a.clone().into_iter().count(), 3);
        assert_eq!(format!("{:?}", ImmutableHashSet::create_range([1])), "{1}");
        let s: ImmutableHashSet<String> = ["x".to_string()].into_iter().collect();
        assert!(s.contains("x"));
        assert_eq!(s.remove("x").count(), 0);
    }

    #[test]
    fn sorted_set_operations() {
        let s = ImmutableSortedSet::create_range([5, 1, 3, 3]);
        assert_eq!(s.count(), 3);
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), [1, 3, 5]);
        assert_eq!(s.reverse().copied().collect::<Vec<_>>(), [5, 3, 1]);
        assert_eq!((s.min(), s.max()), (Some(&1), Some(&5)));
        assert_eq!(s.get(2).unwrap(), &5);
        assert!(s.get(3).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert_eq!(s.index_of(&5), Some(2));
        assert_eq!(s.index_of(&4), None);
        assert_eq!(s.range(2..=5).count(), 2);
        assert_eq!(s.symmetric_except([1, 2]), ImmutableSortedSet::create_range([2, 3, 5]));
        assert_eq!(format!("{s:?}"), "{1, 3, 5}");
        assert!(s.clear().is_empty());
        assert_eq!(s.clone().into_iter().next(), Some(1));
    }

    /// Equal by id only, so we can see which of two equal elements is kept.
    #[derive(Clone, Debug)]
    struct User(u32, &'static str);
    impl PartialEq for User {
        fn eq(&self, o: &Self) -> bool {
            self.0 == o.0
        }
    }
    impl Eq for User {}
    impl Hash for User {
        fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
            self.0.hash(h);
        }
    }
    impl PartialOrd for User {
        fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for User {
        fn cmp(&self, o: &Self) -> std::cmp::Ordering {
            self.0.cmp(&o.0)
        }
    }

    #[test]
    fn existing_elements_are_kept_like_dotnet() {
        let probe = User(1, "");
        let h = ImmutableHashSet::create_range([User(1, "old")]);
        assert_eq!(h.add(User(1, "new")).try_get_value(&probe).unwrap().1, "old");
        assert_eq!(h.union([User(1, "new")]).try_get_value(&probe).unwrap().1, "old");
        // Intersect keeps `other`'s first equal element, as .NET does.
        assert_eq!(h.intersect([User(1, "new"), User(1, "newer")]).try_get_value(&probe).unwrap().1, "new");
        // Building keeps the first of equal elements.
        let first = ImmutableHashSet::create_range([User(1, "a"), User(1, "b")]);
        assert_eq!(first.try_get_value(&probe).unwrap().1, "a");
        let first = ImmutableSortedSet::create_range([User(1, "a"), User(1, "b")]);
        assert_eq!(first.min().unwrap().1, "a");
        assert_eq!(h.symmetric_except([User(2, "x"), User(2, "y")]).try_get_value(&User(2, "")).unwrap().1, "x");
        let mut hb = h.to_builder();
        assert!(!hb.add(User(1, "new")));
        hb.union_with([User(1, "newer")]);
        assert_eq!(hb.to_immutable().try_get_value(&probe).unwrap().1, "old");
        hb.intersect_with([User(1, "newest")]);
        assert_eq!(hb.to_immutable().try_get_value(&probe).unwrap().1, "newest");

        let s = ImmutableSortedSet::create_range([User(1, "old")]);
        assert_eq!(s.add(User(1, "new")).try_get_value(&probe).unwrap().1, "old");
        assert_eq!(s.union([User(1, "new")]).min().unwrap().1, "old");
        let mut sb = s.to_builder();
        sb.extend([User(1, "new")]);
        assert_eq!(sb.to_immutable().min().unwrap().1, "old");
    }

    #[test]
    fn builders() {
        let mut b = ImmutableHashSet::create_builder();
        assert!(b.add(1) && !b.add(1));
        b.union_with([2, 3, 4]);
        b.except_with([4]);
        b.intersect_with([1, 2, 9]);
        b.extend([7]);
        assert!(b.contains(&7) && b.remove(&7) && !b.remove(&7));
        assert_eq!(b.count(), 2);
        assert_eq!(b.iter().count(), 2);
        let snap = b.to_immutable();
        b.clear();
        assert_eq!(snap, ImmutableHashSet::create_range([1, 2]));
        assert_eq!(snap.to_builder().count(), 2);

        let mut s = ImmutableSortedSet::create_builder();
        s.extend([3, 1, 2]);
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(s.to_immutable().to_builder().count(), 3);
    }
}
