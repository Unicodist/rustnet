//! `System.Collections.ObjectModel` and `System.Collections.Specialized`
//! change notification: [`ReadOnlyCollection`], [`ReadOnlyDictionary`],
//! [`ObservableCollection`].

use crate::Dictionary;
use rustnet_system::{Exception, Result};
use std::borrow::{Borrow, Cow};
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, Index};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

fn index_out_of_range() -> Exception {
    Exception::argument_out_of_range(
        "index",
        "Index was out of range. Must be non-negative and less than the size of the collection.",
    )
}

// ---------------------------------------------------------------------------
// ReadOnlyCollection
// ---------------------------------------------------------------------------

/// `ReadOnlyCollection<T>`: a read-only view over a list.
///
/// Like .NET's wrapper it does not copy: it borrows the list, so it is as
/// cheap as a slice and always shows the list's current contents. It
/// dereferences to `[T]`, so every read-only slice method works on it, and it
/// enumerates by reference for LINQ.
///
/// ```
/// use rustnet_collections::{List, ReadOnlyCollection, list};
///
/// struct Order { lines: List<&'static str> }
/// impl Order {
///     // Expose the lines without letting callers change them.
///     fn lines(&self) -> ReadOnlyCollection<'_, &'static str> {
///         self.lines.as_read_only()
///     }
/// }
///
/// let order = Order { lines: list!["tea", "milk"] };
/// let lines = order.lines();
/// assert_eq!(lines.count(), 2);
/// assert_eq!(lines[1], "milk");
/// assert!(lines.contains(&"tea"));
/// assert_eq!(lines, ["tea", "milk"]);
/// ```
pub struct ReadOnlyCollection<'a, T> {
    items: &'a [T],
}

impl<'a, T> ReadOnlyCollection<'a, T> {
    /// `new ReadOnlyCollection<T>(list)`
    pub fn new(list: &'a [T]) -> Self {
        Self { items: list }
    }

    /// `ReadOnlyCollection<T>.Empty`
    pub fn empty() -> Self {
        Self { items: &[] }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// The indexer, without panicking: fails with `ArgumentOutOfRangeException`.
    pub fn get(&self, index: usize) -> Result<&'a T> {
        self.items.get(index).ok_or_else(index_out_of_range)
    }

    /// The wrapped items, for the full lifetime of the borrow.
    pub fn as_slice(&self) -> &'a [T] {
        self.items
    }

    /// Enumerates the items by reference.
    pub fn iter(&self) -> std::slice::Iter<'a, T> {
        self.items.iter()
    }

    /// `Contains(value)`
    pub fn contains(&self, value: &T) -> bool
    where
        T: PartialEq,
    {
        self.items.contains(value)
    }

    /// `IndexOf(value)`: `None` where .NET returns -1.
    pub fn index_of(&self, value: &T) -> Option<usize>
    where
        T: PartialEq,
    {
        self.items.iter().position(|x| x == value)
    }
}

impl<T> Clone for ReadOnlyCollection<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for ReadOnlyCollection<'_, T> {}

impl<T> Default for ReadOnlyCollection<'_, T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> Deref for ReadOnlyCollection<'_, T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.items
    }
}

impl<T> AsRef<[T]> for ReadOnlyCollection<'_, T> {
    fn as_ref(&self) -> &[T] {
        self.items
    }
}

impl<T> Index<usize> for ReadOnlyCollection<'_, T> {
    type Output = T;
    /// Panics like an unhandled `ArgumentOutOfRangeException`; use
    /// [`ReadOnlyCollection::get`] to handle it.
    fn index(&self, index: usize) -> &T {
        match self.items.get(index) {
            Some(v) => v,
            None => panic!("{}", index_out_of_range()),
        }
    }
}

impl<'a, T> From<&'a [T]> for ReadOnlyCollection<'a, T> {
    fn from(items: &'a [T]) -> Self {
        Self::new(items)
    }
}

impl<'a, T> From<&'a Vec<T>> for ReadOnlyCollection<'a, T> {
    fn from(items: &'a Vec<T>) -> Self {
        Self::new(items)
    }
}

impl<'a, T> IntoIterator for ReadOnlyCollection<'a, T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<'a, T> IntoIterator for &ReadOnlyCollection<'a, T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T: fmt::Debug> fmt::Debug for ReadOnlyCollection<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items).finish()
    }
}

impl<T: Hash> Hash for ReadOnlyCollection<'_, T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.items.hash(state);
    }
}

impl<T: PartialEq<U>, U> PartialEq<ReadOnlyCollection<'_, U>> for ReadOnlyCollection<'_, T> {
    fn eq(&self, other: &ReadOnlyCollection<'_, U>) -> bool {
        self.items == other.items
    }
}
impl<T: Eq> Eq for ReadOnlyCollection<'_, T> {}

macro_rules! read_only_collection_eq {
    ($([$($gen:tt)*] $rhs:ty),* $(,)?) => {$(
        impl<T: PartialEq<U>, U, $($gen)*> PartialEq<$rhs> for ReadOnlyCollection<'_, T> {
            fn eq(&self, other: &$rhs) -> bool {
                self.items[..] == other[..]
            }
        }
    )*};
}
read_only_collection_eq!([] [U], [] Vec<U>, [const N: usize] [U; N], [const N: usize] &[U; N]);

impl<T: PartialEq<U>, U> PartialEq<&[U]> for ReadOnlyCollection<'_, T> {
    fn eq(&self, other: &&[U]) -> bool {
        self.items == *other
    }
}

// ---------------------------------------------------------------------------
// ReadOnlyDictionary
// ---------------------------------------------------------------------------

/// `ReadOnlyDictionary<TKey, TValue>`: a read-only view over a
/// [`Dictionary`]. It borrows rather than copies, so it always shows the
/// dictionary's current contents.
///
/// ```
/// use rustnet_collections::{Dictionary, dict};
///
/// let prices: Dictionary<&str, u32> = dict! { "tea" => 3, "cake" => 5 };
/// let view = prices.as_read_only();
/// assert_eq!(view.count(), 2);
/// assert_eq!(view[&"tea"], 3);
/// assert_eq!(view.try_get_value(&"pie"), None);
/// ```
pub struct ReadOnlyDictionary<'a, K, V, S = std::collections::hash_map::RandomState> {
    dictionary: &'a Dictionary<K, V, S>,
}

impl<'a, K: Eq + Hash, V, S: BuildHasher> ReadOnlyDictionary<'a, K, V, S> {
    /// `new ReadOnlyDictionary<TKey, TValue>(dictionary)`
    pub fn new(dictionary: &'a Dictionary<K, V, S>) -> Self {
        Self { dictionary }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.dictionary.count()
    }

    /// The indexer getter: fails with `KeyNotFoundException`.
    pub fn get<Q>(&self, key: &Q) -> Result<&'a V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq + fmt::Debug,
    {
        self.dictionary.get(key)
    }

    /// `TryGetValue(key, out value)`
    pub fn try_get_value<Q>(&self, key: &Q) -> Option<&'a V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.dictionary.try_get_value(key)
    }

    /// `ContainsKey(key)`
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.dictionary.contains_key(key)
    }

    /// `Keys`
    pub fn keys(&self) -> std::collections::hash_map::Keys<'a, K, V> {
        self.dictionary.keys()
    }

    /// `Values`
    pub fn values(&self) -> std::collections::hash_map::Values<'a, K, V> {
        self.dictionary.values()
    }

    /// Enumerates the pairs.
    pub fn iter(&self) -> std::collections::hash_map::Iter<'a, K, V> {
        self.dictionary.iter()
    }
}

impl<K, V, S> Clone for ReadOnlyDictionary<'_, K, V, S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K, V, S> Copy for ReadOnlyDictionary<'_, K, V, S> {}

impl<K, V, S, Q> Index<&Q> for ReadOnlyDictionary<'_, K, V, S>
where
    K: Eq + Hash + Borrow<Q>,
    Q: ?Sized + Hash + Eq + fmt::Debug,
    S: BuildHasher,
{
    type Output = V;
    /// Panics like an unhandled `KeyNotFoundException`; use
    /// [`ReadOnlyDictionary::get`] to handle it.
    fn index(&self, key: &Q) -> &V {
        match self.dictionary.get(key) {
            Ok(v) => v,
            Err(e) => panic!("{e}"),
        }
    }
}

impl<'a, K: Eq + Hash, V, S: BuildHasher> IntoIterator for ReadOnlyDictionary<'a, K, V, S> {
    type Item = (&'a K, &'a V);
    type IntoIter = std::collections::hash_map::Iter<'a, K, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K: fmt::Debug + Eq + Hash, V: fmt::Debug, S: BuildHasher> fmt::Debug for ReadOnlyDictionary<'_, K, V, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Eq + Hash, V, S: BuildHasher> Dictionary<K, V, S> {
    /// `AsReadOnly()`: a read-only view of this dictionary.
    pub fn as_read_only(&self) -> ReadOnlyDictionary<'_, K, V, S> {
        ReadOnlyDictionary::new(self)
    }
}

// ---------------------------------------------------------------------------
// Change notification
// ---------------------------------------------------------------------------

/// Identifies a subscribed event handler, so it can be removed again (the
/// `-=` half of a .NET event).
///
/// Tokens are unique across the whole process, so passing a token to the
/// wrong event or the wrong collection removes nothing and returns `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventToken(u64);

/// A `u64` incremented once per subscription cannot wrap in practice.
static NEXT_EVENT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The handlers of one event. Handlers are only ever called through
/// `&mut self`, so the list is `Sync` even though the handlers (`FnMut`) need
/// only be `Send`.
struct Handlers<H: ?Sized> {
    list: Vec<(EventToken, Box<H>)>,
}

// SAFETY: no `&self` method reads or calls a handler; they are reachable only
// through `&mut self`, so sharing `&Handlers` across threads exposes nothing
// that needs `Sync`. Moving handlers needs `Send`, which `H` provides.
unsafe impl<H: ?Sized + Send> Sync for Handlers<H> {}

impl<H: ?Sized> Default for Handlers<H> {
    fn default() -> Self {
        Self { list: Vec::new() }
    }
}

impl<H: ?Sized> Handlers<H> {
    fn add(&mut self, handler: Box<H>) -> EventToken {
        let token = EventToken(NEXT_EVENT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.list.push((token, handler));
        token
    }

    fn remove(&mut self, token: EventToken) -> bool {
        match self.list.iter().position(|(t, _)| *t == token) {
            Some(i) => {
                self.list.remove(i);
                true
            }
            None => false,
        }
    }

    fn len(&self) -> usize {
        self.list.len()
    }
}

/// `System.Collections.Specialized.NotifyCollectionChangedAction`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotifyCollectionChangedAction {
    /// One or more items were added.
    Add,
    /// One or more items were removed.
    Remove,
    /// One or more items were replaced.
    Replace,
    /// One or more items were moved within the collection.
    Move,
    /// The content of the collection changed dramatically (e.g. `Clear`).
    Reset,
}

/// `NotifyCollectionChangedEventArgs`: what changed in a collection.
///
/// The item lists borrow from the collection (or, for removed items, from the
/// value being removed), so raising the event copies nothing.
#[derive(Debug)]
pub struct NotifyCollectionChangedEventArgs<'a, T> {
    action: NotifyCollectionChangedAction,
    new_items: &'a [T],
    old_items: &'a [T],
    new_starting_index: Option<usize>,
    old_starting_index: Option<usize>,
}

impl<'a, T> NotifyCollectionChangedEventArgs<'a, T> {
    /// `Action`
    pub fn action(&self) -> NotifyCollectionChangedAction {
        self.action
    }
    /// `NewItems`: the added or replacing items (empty if none).
    pub fn new_items(&self) -> &'a [T] {
        self.new_items
    }
    /// `OldItems`: the removed, replaced or moved items (empty if none).
    pub fn old_items(&self) -> &'a [T] {
        self.old_items
    }
    /// `NewStartingIndex`: `None` where .NET reports -1.
    pub fn new_starting_index(&self) -> Option<usize> {
        self.new_starting_index
    }
    /// `OldStartingIndex`: `None` where .NET reports -1.
    pub fn old_starting_index(&self) -> Option<usize> {
        self.old_starting_index
    }
}

/// `System.ComponentModel.PropertyChangedEventArgs`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyChangedEventArgs {
    property_name: Cow<'static, str>,
}

impl PropertyChangedEventArgs {
    /// `new PropertyChangedEventArgs(propertyName)`
    pub fn new(property_name: impl Into<Cow<'static, str>>) -> Self {
        Self { property_name: property_name.into() }
    }
    /// `PropertyName`
    pub fn property_name(&self) -> &str {
        &self.property_name
    }
}

/// `INotifyCollectionChanged`: raises `CollectionChanged` when items are
/// added, removed, replaced, moved or the collection is reset.
///
/// .NET's `collection.CollectionChanged += handler` and `-= handler` compile
/// to the `add_CollectionChanged`/`remove_CollectionChanged` accessors, which
/// is what this trait exposes. A handler receives the sender and the event
/// arguments, like an `EventHandler` delegate.
pub trait INotifyCollectionChanged {
    /// The item type.
    type Item;
    /// `CollectionChanged += handler`
    fn add_collection_changed(
        &mut self,
        handler: impl for<'a> FnMut(&Self, &NotifyCollectionChangedEventArgs<'a, Self::Item>) + Send + 'static,
    ) -> EventToken;
    /// `CollectionChanged -= handler`: returns whether the handler was subscribed.
    fn remove_collection_changed(&mut self, token: EventToken) -> bool;
}

/// `INotifyPropertyChanged`: raises `PropertyChanged` when a property value
/// changes.
pub trait INotifyPropertyChanged {
    /// `PropertyChanged += handler`
    fn add_property_changed(
        &mut self,
        handler: impl FnMut(&Self, &PropertyChangedEventArgs) + Send + 'static,
    ) -> EventToken;
    /// `PropertyChanged -= handler`: returns whether the handler was subscribed.
    fn remove_property_changed(&mut self, token: EventToken) -> bool;
}

// ---------------------------------------------------------------------------
// ObservableCollection
// ---------------------------------------------------------------------------

type CollectionChangedHandler<T> =
    dyn for<'a> FnMut(&ObservableCollection<T>, &NotifyCollectionChangedEventArgs<'a, T>) + Send;
type PropertyChangedHandler<T> = dyn FnMut(&ObservableCollection<T>, &PropertyChangedEventArgs) + Send;

const COUNT: &str = "Count";
const INDEXER: &str = "Item[]";

/// `ObservableCollection<T>`: a list that raises `CollectionChanged` and
/// `PropertyChanged` (`"Count"`, `"Item[]"`) on every change, in the same
/// order and with the same arguments as .NET.
///
/// Handlers get the collection as the sender and can read it, but cannot
/// change it while the event is being raised: Rust's borrow rules turn .NET's
/// runtime reentrancy check ("Cannot change ObservableCollection during a
/// CollectionChanged event") into a compile error. Handlers must be `Send`
/// (use `Arc<Mutex<_>>` rather than `Rc<RefCell<_>>` for shared state) so the
/// collection can move between threads.
///
/// ```
/// use rustnet_collections::{
///     INotifyCollectionChanged, NotifyCollectionChangedAction, ObservableCollection,
/// };
/// use std::sync::{Arc, Mutex};
///
/// let log = Arc::new(Mutex::new(Vec::new()));
/// let mut todo = ObservableCollection::new();
/// let sink = Arc::clone(&log);
/// todo.add_collection_changed(move |sender, e| {
///     sink.lock().unwrap().push(format!("{:?} -> {} items", e.action(), sender.count()));
/// });
///
/// todo.add("write");
/// todo.add("test");
/// todo.move_(1, 0).unwrap();
/// todo.remove(&"write");
/// assert_eq!(todo, ["test"]);
/// assert_eq!(*log.lock().unwrap(), [
///     "Add -> 1 items", "Add -> 2 items", "Move -> 2 items", "Remove -> 1 items",
/// ]);
/// # let _ = NotifyCollectionChangedAction::Add;
/// ```
pub struct ObservableCollection<T> {
    items: Vec<T>,
    collection_changed: Handlers<CollectionChangedHandler<T>>,
    property_changed: Handlers<PropertyChangedHandler<T>>,
}

impl<T> Default for ObservableCollection<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ObservableCollection<T> {
    /// `new ObservableCollection<T>()`
    pub fn new() -> Self {
        Self::from(Vec::new())
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// The indexer getter, without panicking: fails with
    /// `ArgumentOutOfRangeException`.
    pub fn get(&self, index: usize) -> Result<&T> {
        self.items.get(index).ok_or_else(index_out_of_range)
    }

    /// The items as a slice.
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }

    /// Enumerates the items by reference.
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    /// A read-only view (`new ReadOnlyCollection<T>(collection)`).
    pub fn as_read_only(&self) -> ReadOnlyCollection<'_, T> {
        ReadOnlyCollection::new(&self.items)
    }

    /// `Add(item)`
    pub fn add(&mut self, item: T) {
        let index = self.items.len();
        self.items.push(item);
        self.on_count_and_indexer_changed();
        self.on_single_item(NotifyCollectionChangedAction::Add, index);
    }

    /// `Insert(index, item)`: fails with `ArgumentOutOfRangeException` if
    /// `index > Count`.
    pub fn insert(&mut self, index: usize, item: T) -> Result<()> {
        if index > self.items.len() {
            return Err(Exception::argument_out_of_range("index", "Index must be within the bounds of the List."));
        }
        self.items.insert(index, item);
        self.on_count_and_indexer_changed();
        self.on_single_item(NotifyCollectionChangedAction::Add, index);
        Ok(())
    }

    /// `Remove(item)`: removes the first occurrence; returns whether one was found.
    pub fn remove(&mut self, item: &T) -> bool
    where
        T: PartialEq,
    {
        match self.index_of(item) {
            Some(index) => self.remove_at(index).is_ok(),
            None => false,
        }
    }

    /// `RemoveAt(index)`: returns the removed item. Fails with
    /// `ArgumentOutOfRangeException`.
    pub fn remove_at(&mut self, index: usize) -> Result<T> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        let removed = self.items.remove(index);
        self.on_count_and_indexer_changed();
        self.raise_collection_changed(|_, raise| {
            raise(&NotifyCollectionChangedEventArgs {
                action: NotifyCollectionChangedAction::Remove,
                new_items: &[],
                old_items: std::slice::from_ref(&removed),
                new_starting_index: None,
                old_starting_index: Some(index),
            })
        });
        Ok(removed)
    }

    /// The indexer setter `collection[index] = item`: raises a `Replace`.
    /// Returns the replaced item. Fails with `ArgumentOutOfRangeException`.
    pub fn set(&mut self, index: usize, item: T) -> Result<T> {
        let slot = self.items.get_mut(index).ok_or_else(index_out_of_range)?;
        let old = std::mem::replace(slot, item);
        self.raise_property_changed(INDEXER);
        self.raise_collection_changed(|this, raise| {
            raise(&NotifyCollectionChangedEventArgs {
                action: NotifyCollectionChangedAction::Replace,
                new_items: std::slice::from_ref(&this.items[index]),
                old_items: std::slice::from_ref(&old),
                new_starting_index: Some(index),
                old_starting_index: Some(index),
            })
        });
        Ok(old)
    }

    /// `Move(oldIndex, newIndex)`: fails with `ArgumentOutOfRangeException`
    /// if either index is out of range.
    pub fn move_(&mut self, old_index: usize, new_index: usize) -> Result<()> {
        let len = self.items.len();
        if old_index >= len {
            return Err(index_out_of_range().with_param_name("oldIndex"));
        }
        if new_index >= len {
            return Err(index_out_of_range().with_param_name("newIndex"));
        }
        if old_index < new_index {
            self.items[old_index..=new_index].rotate_left(1);
        } else {
            self.items[new_index..=old_index].rotate_right(1);
        }
        self.raise_property_changed(INDEXER);
        self.raise_collection_changed(|this, raise| {
            let moved = std::slice::from_ref(&this.items[new_index]);
            raise(&NotifyCollectionChangedEventArgs {
                action: NotifyCollectionChangedAction::Move,
                new_items: moved,
                old_items: moved,
                new_starting_index: Some(new_index),
                old_starting_index: Some(old_index),
            })
        });
        Ok(())
    }

    /// `Clear()`: raises a `Reset`.
    pub fn clear(&mut self) {
        self.items.clear();
        self.on_count_and_indexer_changed();
        self.raise_collection_changed(|_, raise| {
            raise(&NotifyCollectionChangedEventArgs {
                action: NotifyCollectionChangedAction::Reset,
                new_items: &[],
                old_items: &[],
                new_starting_index: None,
                old_starting_index: None,
            })
        });
    }

    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool
    where
        T: PartialEq,
    {
        self.items.contains(item)
    }

    /// `IndexOf(item)`: `None` where .NET returns -1.
    pub fn index_of(&self, item: &T) -> Option<usize>
    where
        T: PartialEq,
    {
        self.items.iter().position(|x| x == item)
    }

    /// Consumes the collection, returning its items. Handlers are dropped.
    pub fn into_vec(self) -> Vec<T> {
        self.items
    }

    fn on_count_and_indexer_changed(&mut self) {
        self.raise_property_changed(COUNT);
        self.raise_property_changed(INDEXER);
    }

    /// Raises an `Add` of the single item now at `index`.
    fn on_single_item(&mut self, action: NotifyCollectionChangedAction, index: usize) {
        self.raise_collection_changed(|this, raise| {
            raise(&NotifyCollectionChangedEventArgs {
                action,
                new_items: std::slice::from_ref(&this.items[index]),
                old_items: &[],
                new_starting_index: Some(index),
                old_starting_index: None,
            })
        });
    }

    /// Calls `build(self, raise)`, where `raise(args)` invokes every
    /// `CollectionChanged` handler with `self` as the sender. The handlers
    /// are moved out for the duration so they can see `&self`, and put back
    /// even if one of them panics, so a failing handler stays subscribed
    /// just as it does in .NET.
    fn raise_collection_changed(
        &mut self,
        build: impl FnOnce(&Self, &mut dyn FnMut(&NotifyCollectionChangedEventArgs<'_, T>)),
    ) {
        if self.collection_changed.len() == 0 {
            return;
        }
        let mut handlers = std::mem::take(&mut self.collection_changed);
        let this = &*self;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            build(this, &mut |args| {
                for (_, handler) in &mut handlers.list {
                    handler(this, args);
                }
            })
        }));
        self.collection_changed = handlers;
        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
    }

    fn raise_property_changed(&mut self, name: &'static str) {
        if self.property_changed.len() == 0 {
            return;
        }
        let mut handlers = std::mem::take(&mut self.property_changed);
        let args = PropertyChangedEventArgs::new(name);
        let this = &*self;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            for (_, handler) in &mut handlers.list {
                handler(this, &args);
            }
        }));
        self.property_changed = handlers;
        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
    }
}

impl<T> INotifyCollectionChanged for ObservableCollection<T> {
    type Item = T;
    fn add_collection_changed(
        &mut self,
        handler: impl for<'a> FnMut(&Self, &NotifyCollectionChangedEventArgs<'a, T>) + Send + 'static,
    ) -> EventToken {
        self.collection_changed.add(Box::new(handler))
    }
    fn remove_collection_changed(&mut self, token: EventToken) -> bool {
        self.collection_changed.remove(token)
    }
}

impl<T> INotifyPropertyChanged for ObservableCollection<T> {
    fn add_property_changed(
        &mut self,
        handler: impl FnMut(&Self, &PropertyChangedEventArgs) + Send + 'static,
    ) -> EventToken {
        self.property_changed.add(Box::new(handler))
    }
    fn remove_property_changed(&mut self, token: EventToken) -> bool {
        self.property_changed.remove(token)
    }
}

impl<T> From<Vec<T>> for ObservableCollection<T> {
    /// `new ObservableCollection<T>(list)`
    fn from(items: Vec<T>) -> Self {
        Self { items, collection_changed: Handlers::default(), property_changed: Handlers::default() }
    }
}

impl<T, const N: usize> From<[T; N]> for ObservableCollection<T> {
    fn from(items: [T; N]) -> Self {
        Self::from(Vec::from(items))
    }
}

impl<T> FromIterator<T> for ObservableCollection<T> {
    /// `new ObservableCollection<T>(collection)`
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl<T> Extend<T> for ObservableCollection<T> {
    /// Adds each item, raising the events once per item as `Add` does.
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.add(item);
        }
    }
}

impl<T: Clone> Clone for ObservableCollection<T> {
    /// Copies the items. Subscribers are not copied: the clone starts with
    /// no handlers, as a new .NET collection would.
    fn clone(&self) -> Self {
        Self::from(self.items.clone())
    }
}

impl<T: fmt::Debug> fmt::Debug for ObservableCollection<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.items).finish()
    }
}

impl<T> Deref for ObservableCollection<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> Index<usize> for ObservableCollection<T> {
    type Output = T;
    /// Panics like an unhandled `ArgumentOutOfRangeException`; use
    /// [`ObservableCollection::get`] to handle it.
    fn index(&self, index: usize) -> &T {
        match self.items.get(index) {
            Some(v) => v,
            None => panic!("{}", index_out_of_range()),
        }
    }
}

impl<'a, T> IntoIterator for &'a ObservableCollection<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T> IntoIterator for ObservableCollection<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<T: PartialEq<U>, U> PartialEq<ObservableCollection<U>> for ObservableCollection<T> {
    fn eq(&self, other: &ObservableCollection<U>) -> bool {
        self.items == other.items
    }
}
impl<T: Eq> Eq for ObservableCollection<T> {}

impl<T: PartialEq<U>, U, const N: usize> PartialEq<[U; N]> for ObservableCollection<T> {
    fn eq(&self, other: &[U; N]) -> bool {
        self.items[..] == other[..]
    }
}

impl<T: PartialEq<U>, U> PartialEq<[U]> for ObservableCollection<T> {
    fn eq(&self, other: &[U]) -> bool {
        self.items[..] == other[..]
    }
}

impl<T: PartialEq<U>, U> PartialEq<Vec<U>> for ObservableCollection<T> {
    fn eq(&self, other: &Vec<U>) -> bool {
        self.items[..] == other[..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{List, dict, list};
    use rustnet_system::ExceptionKind;
    use std::sync::{Arc, Mutex};

    #[test]
    fn read_only_collection_is_a_live_view() {
        let l: List<i32> = list![1, 2, 3];
        let ro = l.as_read_only();
        assert_eq!(ro.count(), 3);
        assert_eq!(ro.get(1).unwrap(), &2);
        assert!(ro.get(3).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert_eq!(ro.index_of(&3), Some(2));
        assert_eq!(ro, [1, 2, 3]);
        assert_eq!(ro, &[1, 2, 3]);
        assert_eq!(ro, vec![1, 2, 3]);
        assert_eq!(ro, ReadOnlyCollection::from(&vec![1, 2, 3]));
        assert_eq!(ro.iter().sum::<i32>(), 6);
        assert_eq!(ro.into_iter().count(), 3);
        assert_eq!(format!("{ro:?}"), "[1, 2, 3]");
        assert_eq!(ro.first(), Some(&1)); // slice methods via Deref
        let empty: ReadOnlyCollection<'_, i32> = ReadOnlyCollection::empty();
        assert_eq!(empty.count(), 0);
    }

    #[test]
    #[should_panic(expected = "ArgumentOutOfRangeException")]
    fn read_only_collection_indexer_panics_like_dotnet() {
        let _ = ReadOnlyCollection::<i32>::empty()[0];
    }

    #[test]
    fn read_only_dictionary() {
        let d: Dictionary<String, i32> = dict! { "a".to_string() => 1 };
        let ro = d.as_read_only();
        assert_eq!(ro.count(), 1);
        assert_eq!(ro["a"], 1);
        assert_eq!(ro.get("a").unwrap(), &1);
        assert!(ro.get("b").unwrap_err().is(&ExceptionKind::KeyNotFoundException));
        assert!(ro.contains_key("a") && !ro.contains_key("b"));
        assert_eq!(ro.keys().count() + ro.values().count() + ro.into_iter().count(), 3);
        assert_eq!(format!("{ro:?}"), r#"{"a": 1}"#);
    }

    type Log = Arc<Mutex<Vec<String>>>;

    fn observe(c: &mut ObservableCollection<&'static str>) -> (Log, EventToken, EventToken) {
        let log: Log = Arc::default();
        let (a, b) = (Arc::clone(&log), Arc::clone(&log));
        let cc = c.add_collection_changed(move |sender, e| {
            a.lock().unwrap().push(format!(
                "{:?} new={:?}@{:?} old={:?}@{:?} count={}",
                e.action(),
                e.new_items(),
                e.new_starting_index(),
                e.old_items(),
                e.old_starting_index(),
                sender.count()
            ));
        });
        let pc = c.add_property_changed(move |_, e| b.lock().unwrap().push(e.property_name().to_owned()));
        (log, cc, pc)
    }

    fn take(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    #[test]
    fn observable_collection_raises_dotnet_events() {
        let mut c = ObservableCollection::new();
        let (log, cc, pc) = observe(&mut c);

        c.add("a");
        assert_eq!(take(&log), ["Count", "Item[]", r#"Add new=["a"]@Some(0) old=[]@None count=1"#]);

        c.insert(0, "z").unwrap();
        assert_eq!(take(&log)[2], r#"Add new=["z"]@Some(0) old=[]@None count=2"#);
        assert!(c.insert(9, "q").is_err());
        assert!(take(&log).is_empty());

        assert_eq!(c.set(1, "b").unwrap(), "a");
        assert_eq!(take(&log), ["Item[]", r#"Replace new=["b"]@Some(1) old=["a"]@Some(1) count=2"#]);

        c.move_(0, 1).unwrap();
        assert_eq!(c, ["b", "z"]);
        assert_eq!(take(&log), ["Item[]", r#"Move new=["z"]@Some(1) old=["z"]@Some(0) count=2"#]);
        assert_eq!(c.move_(2, 0).unwrap_err().param_name(), Some("oldIndex"));
        assert_eq!(c.move_(0, 2).unwrap_err().param_name(), Some("newIndex"));

        assert!(c.remove(&"b"));
        assert!(!c.remove(&"nope"));
        assert_eq!(take(&log), ["Count", "Item[]", r#"Remove new=[]@None old=["b"]@Some(0) count=1"#]);

        c.clear();
        assert_eq!(take(&log), ["Count", "Item[]", "Reset new=[]@None old=[]@None count=0"]);

        // Tokens of another event or another collection remove nothing.
        assert!(!c.remove_property_changed(cc));
        assert!(!c.remove_collection_changed(pc));
        let mut other: ObservableCollection<&str> = ObservableCollection::new();
        let (_, other_cc, _) = observe(&mut other);
        assert!(!c.remove_collection_changed(other_cc));
        assert!(c.remove_collection_changed(cc));
        assert!(!c.remove_collection_changed(cc));
        assert!(c.remove_property_changed(pc));
        c.add("x");
        assert!(take(&log).is_empty());
    }

    #[test]
    fn a_panicking_handler_stays_subscribed() {
        let mut c: ObservableCollection<i32> = ObservableCollection::new();
        let calls = Arc::new(Mutex::new(0));
        let seen = Arc::clone(&calls);
        c.add_collection_changed(move |_, e| {
            *seen.lock().unwrap() += 1;
            assert!(e.new_items() != [13], "unlucky");
        });
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| c.add(13)));
        assert!(result.is_err());
        c.add(1);
        assert_eq!(*calls.lock().unwrap(), 2);
        assert_eq!(c, [13, 1]);
    }

    #[test]
    fn observable_collection_traits() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ObservableCollection<String>>();

        let mut c: ObservableCollection<i32> = (1..=3).collect();
        let n = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&n);
        c.add_collection_changed(move |_, _| *counter.lock().unwrap() += 1);
        c.extend([4, 5]);
        assert_eq!(*n.lock().unwrap(), 2);
        assert_eq!(c[4], 5);
        assert_eq!(c.get(9).unwrap_err().kind(), &ExceptionKind::ArgumentOutOfRangeException);
        assert_eq!(c.iter().sum::<i32>(), 15);
        assert_eq!(c.as_read_only(), [1, 2, 3, 4, 5]);
        let copy = c.clone();
        assert_eq!(copy, c);
        assert_eq!(format!("{copy:?}"), "[1, 2, 3, 4, 5]");
        assert_eq!(c.into_vec(), vec![1, 2, 3, 4, 5]);
        assert_eq!(ObservableCollection::from([1]).into_iter().next(), Some(1));
    }
}
