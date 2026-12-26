//! Navigations: the fields of an entity that refer to other entities.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use hashbrown::{HashMap, HashSet};

use crate::entity::{Entity, EntityCell, IntoTracked, Tracked, WeakTracked, address_of};

/// A reference navigation, such as `Blog? Blog` of a post: the one entity on
/// the other side of a relationship, or nothing.
///
/// ```
/// use rustnet_entity_framework_core::{Entity, Reference, Tracked};
///
/// #[derive(Entity, Default)]
/// struct Blog {
///     blog_id: i32,
///     url: String,
/// }
///
/// #[derive(Entity, Default)]
/// struct Post {
///     post_id: i32,
///     title: String,
///     blog_id: i32,          // the foreign key, found by its name
///     blog: Reference<Blog>, // the navigation
/// }
///
/// let blog = Tracked::new(Blog { url: "https://a.example".into(), ..Default::default() });
/// let post = Post { title: "Hello".into(), blog: (&blog).into(), ..Default::default() };
/// assert_eq!(post.blog.get().unwrap().read().url, "https://a.example");
/// ```
///
/// It is empty when there is no such entity, and also when the context hasn't
/// read it: use [`include`](crate::Queryable::include) or
/// [`load_async`](crate::change_tracking::NavigationEntry::load_async).
pub struct Reference<T: 'static> {
    link: Option<Link<T>>,
}

/// A collection navigation, such as `ICollection<Post> Posts` of a blog: the
/// entities on the other side of a one-to-many relationship.
///
/// ```
/// use rustnet_entity_framework_core::{Collection, Entity};
///
/// #[derive(Entity, Default)]
/// struct Blog {
///     blog_id: i32,
///     posts: Collection<Post>,
/// }
///
/// #[derive(Entity, Default)]
/// struct Post {
///     post_id: i32,
///     title: String,
///     blog_id: i32,
/// }
///
/// let mut blog = Blog { posts: [Post { title: "One".into(), ..Default::default() }].into(), ..Default::default() };
/// blog.posts.add(Post { title: "Two".into(), ..Default::default() });
/// for post in &blog.posts {
///     println!("{}", post.read().title);
/// }
/// assert_eq!(blog.posts.len(), 2);
/// ```
///
/// It has the entities that the context knows, which are all of them only
/// after [`include`](crate::Queryable::include) or
/// [`load_async`](crate::change_tracking::NavigationEntry::load_async).
pub struct Collection<T: 'static> {
    links: Vec<Link<T>>,
}

/// One entity that another one refers to.
///
/// Links keep their entities alive, as in .NET. When a context goes away, it
/// makes one link of every circle weak, because nothing would free the
/// entities otherwise; see [`break_cycles`].
enum Link<T: 'static> {
    Strong(Strong<T>),
    Weak(WeakTracked<T>),
}

/// Always has a value, except while it is dropped.
struct Strong<T: 'static>(Option<Tracked<T>>);

impl<T: 'static> Drop for Strong<T> {
    fn drop(&mut self) {
        if let Some(entity) = self.0.take() {
            // Otherwise this only lowers the count.
            if entity.strong_count() == 1 {
                drop_flat(entity.into_any());
            }
        }
    }
}

/// Drops an entity without recursion into the ones it refers to, so that a long
/// chain of them can't overflow the stack.
fn drop_flat(entity: Arc<dyn Any>) {
    thread_local! {
        static IS_DROPPING: Cell<bool> = const { Cell::new(false) };
        static WAITING: RefCell<Vec<Arc<dyn Any>>> = const { RefCell::new(Vec::new()) };
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            let _ = IS_DROPPING.try_with(|d| d.set(false));
        }
    }

    // The thread's storage is gone when the thread ends; then just drop it.
    let Ok(is_nested) = IS_DROPPING.try_with(|d| d.replace(true)) else { return };
    if is_nested {
        let _ = WAITING.try_with(|w| w.borrow_mut().push(entity));
        return;
    }
    let _reset = Reset;
    drop(entity);
    // The list isn't borrowed while the entity is dropped.
    while let Some(next) = WAITING.try_with(|w| w.borrow_mut().pop()).ok().flatten() {
        drop(next);
    }
}

impl<T: 'static> Link<T> {
    fn new(entity: Tracked<T>) -> Self {
        Self::Strong(Strong(Some(entity)))
    }

    fn get(&self) -> Option<Tracked<T>> {
        match self {
            Self::Strong(entity) => entity.0.clone(),
            Self::Weak(entity) => entity.upgrade(),
        }
    }

    fn address(&self) -> usize {
        match self {
            Self::Strong(entity) => entity.0.as_ref().map_or(0, Tracked::address),
            Self::Weak(entity) => entity.address(),
        }
    }

    fn is_alive(&self) -> bool {
        match self {
            Self::Strong(_) => true,
            Self::Weak(entity) => entity.is_alive(),
        }
    }

    fn weaken(&mut self) {
        if let Self::Strong(Strong(Some(entity))) = self {
            *self = Self::Weak(entity.downgrade());
        }
    }
}

impl<T: 'static> Clone for Link<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Strong(entity) => Self::Strong(Strong(entity.0.clone())),
            Self::Weak(entity) => Self::Weak(entity.clone()),
        }
    }
}

impl<T: 'static> Reference<T> {
    /// `null`
    pub const fn new() -> Self {
        Self { link: None }
    }

    /// The entity, or `None` if there is none or it isn't loaded.
    pub fn get(&self) -> Option<Tracked<T>> {
        self.link.as_ref()?.get()
    }

    /// `post.Blog = blog`. The context sets the foreign key when it looks for
    /// changes.
    pub fn set(&mut self, entity: impl IntoTracked<T>) {
        self.link = Some(Link::new(entity.into_tracked()));
    }

    /// `post.Blog = null`: ends the relationship. If the foreign key can't be
    /// null, that deletes the entity, unless
    /// [`on_delete`](crate::metadata::RelationshipBuilder::on_delete) says
    /// otherwise.
    pub fn clear(&mut self) {
        self.link = None;
    }

    /// `post.Blog != null`
    pub fn is_some(&self) -> bool {
        self.link.as_ref().is_some_and(Link::is_alive)
    }

    /// `post.Blog == null`
    pub fn is_none(&self) -> bool {
        !self.is_some()
    }
}

impl<T: 'static> Collection<T> {
    /// `new List<T>()`
    pub const fn new() -> Self {
        Self { links: Vec::new() }
    }

    fn alive(&self) -> impl DoubleEndedIterator<Item = &Link<T>> {
        self.links.iter().filter(|l| l.is_alive())
    }

    /// `Add(entity)`. The context sets the foreign key of the entity, and
    /// tracks it if it is new, when it looks for changes. Then it also removes an
    /// entity that was added twice.
    pub fn add(&mut self, entity: impl IntoTracked<T>) {
        self.links.push(Link::new(entity.into_tracked()));
    }

    /// `Remove(entity)`: whether it was in the collection. If its foreign key
    /// can't be null, that deletes the entity, unless
    /// [`on_delete`](crate::metadata::RelationshipBuilder::on_delete) says
    /// otherwise.
    pub fn remove(&mut self, entity: impl IntoTracked<T>) -> bool {
        let address = entity.into_tracked().address();
        let position = self.links.iter().position(|l| l.address() == address);
        position.map(|i| self.links.remove(i)).is_some()
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.links.clear();
    }

    /// `Count`
    pub fn len(&self) -> usize {
        self.alive().count()
    }

    /// `Count == 0`
    pub fn is_empty(&self) -> bool {
        self.alive().next().is_none()
    }

    /// `Contains(entity)`: whether this instance is in the collection.
    pub fn contains(&self, entity: impl IntoTracked<T>) -> bool {
        let address = entity.into_tracked().address();
        self.links.iter().any(|l| l.address() == address)
    }

    /// `ElementAtOrDefault(index)`
    pub fn get(&self, index: usize) -> Option<Tracked<T>> {
        self.iter().nth(index)
    }

    /// The entities. The order is that in which the context got to know them.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Tracked<T>> + '_ {
        self.links.iter().filter_map(Link::get)
    }
}

impl<T: 'static> Default for Reference<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: 'static> Default for Collection<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// The clone refers to the same entity.
impl<T: 'static> Clone for Reference<T> {
    fn clone(&self) -> Self {
        Self { link: self.link.clone() }
    }
}

/// The clone has the same entities.
impl<T: 'static> Clone for Collection<T> {
    fn clone(&self) -> Self {
        Self { links: self.links.clone() }
    }
}

/// `ReferenceEquals`: whether both refer to the same instance.
impl<T: 'static> PartialEq for Reference<T> {
    fn eq(&self, other: &Self) -> bool {
        let address = |reference: &Self| reference.link.as_ref().filter(|l| l.is_alive()).map(Link::address);
        address(self) == address(other)
    }
}

impl<T: 'static> Eq for Reference<T> {}

/// Whether both have the same instances in the same order.
impl<T: 'static> PartialEq for Collection<T> {
    fn eq(&self, other: &Self) -> bool {
        self.alive().map(Link::address).eq(other.alive().map(Link::address))
    }
}

impl<T: 'static> Eq for Collection<T> {}

/// Entities refer to each other, so this doesn't show them.
impl<T: 'static> fmt::Debug for Reference<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = crate::errors::short_name(std::any::type_name::<T>());
        if self.is_some() { write!(f, "Reference({name})") } else { f.write_str("Reference(None)") }
    }
}

/// Entities refer to each other, so this only shows how many there are.
impl<T: 'static> fmt::Debug for Collection<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Collection({} {})", self.len(), crate::errors::short_name(std::any::type_name::<T>()))
    }
}

impl<T: Entity, D: Entity<Root = T::Root>> From<D> for Reference<T> {
    fn from(entity: D) -> Self {
        Self { link: Some(Link::new(entity.into_tracked())) }
    }
}

impl<T: Entity, D: Entity<Root = T::Root>> From<Tracked<D>> for Reference<T> {
    fn from(entity: Tracked<D>) -> Self {
        Self { link: Some(Link::new(entity.into_tracked())) }
    }
}

impl<T: Entity, D: Entity<Root = T::Root>> From<&Tracked<D>> for Reference<T> {
    fn from(entity: &Tracked<D>) -> Self {
        entity.clone().into()
    }
}

impl<T: 'static> From<Option<Tracked<T>>> for Reference<T> {
    fn from(entity: Option<Tracked<T>>) -> Self {
        Self { link: entity.map(Link::new) }
    }
}

impl<T: 'static, E: IntoTracked<T>> From<Vec<E>> for Collection<T> {
    fn from(entities: Vec<E>) -> Self {
        entities.into_iter().collect()
    }
}

impl<T: 'static, E: IntoTracked<T>, const COUNT: usize> From<[E; COUNT]> for Collection<T> {
    fn from(entities: [E; COUNT]) -> Self {
        entities.into_iter().collect()
    }
}

impl<T: 'static, E: IntoTracked<T>> FromIterator<E> for Collection<T> {
    fn from_iter<I: IntoIterator<Item = E>>(entities: I) -> Self {
        Self { links: entities.into_iter().map(|e| Link::new(e.into_tracked())).collect() }
    }
}

impl<T: 'static, E: IntoTracked<T>> Extend<E> for Collection<T> {
    /// `AddRange(entities)`
    fn extend<I: IntoIterator<Item = E>>(&mut self, entities: I) {
        self.links.extend(entities.into_iter().map(|e| Link::new(e.into_tracked())));
    }
}

/// The entities of a [`Collection`].
pub struct CollectionIter<'a, T: 'static>(std::slice::Iter<'a, Link<T>>);

impl<T: 'static> Iterator for CollectionIter<'_, T> {
    type Item = Tracked<T>;

    fn next(&mut self) -> Option<Tracked<T>> {
        self.0.find_map(Link::get)
    }
}

impl<T: 'static> fmt::Debug for CollectionIter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CollectionIter")
    }
}

impl<'a, T: 'static> IntoIterator for &'a Collection<T> {
    type Item = Tracked<T>;
    type IntoIter = CollectionIter<'a, T>;

    fn into_iter(self) -> CollectionIter<'a, T> {
        CollectionIter(self.links.iter())
    }
}

/// The two types of a navigation field: [`Reference<T>`](Reference) and
/// [`Collection<T>`](Collection).
pub trait NavigationField: NavigationValue + Default + 'static {
    /// The type of the entities on the other side.
    type Target: Entity;
    /// Whether there can be several.
    const IS_COLLECTION: bool;
}

impl<T: Entity> NavigationField for Reference<T> {
    type Target = T;
    const IS_COLLECTION: bool = false;
}

impl<T: Entity> NavigationField for Collection<T> {
    type Target = T;
    const IS_COLLECTION: bool = true;
}

/// Names the navigation `N` of the entity `E`, as `|b| b.posts` does in
/// `include`. `#[derive(Entity)]` makes one for every navigation.
pub struct NavigationExpression<E, N> {
    index: usize,
    name: &'static str,
    _types: PhantomData<fn(&E) -> N>,
}

impl<E, N> NavigationExpression<E, N> {
    /// For implementations of [`Entity`]: the navigation at `index`.
    pub const fn new(index: usize, name: &'static str) -> Self {
        Self { index, name, _types: PhantomData }
    }

    /// The position among the navigations of the entity.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The name of the navigation.
    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl<E, N> Clone for NavigationExpression<E, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E, N> Copy for NavigationExpression<E, N> {}

impl<E, N> fmt::Debug for NavigationExpression<E, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NavigationExpression({})", self.name)
    }
}

/// An entity of any type; what the library passes to a [`NavigationValue`].
#[doc(hidden)]
#[derive(Clone)]
pub struct AnyTracked(pub(crate) Arc<dyn EntityCell>);

/// Something to do with a navigation, by the change tracker.
#[doc(hidden)]
pub struct LinkChange {
    pub(crate) target: Arc<dyn EntityCell>,
    pub(crate) is_added: bool,
}

/// What a navigation had when the change tracker last looked: the addresses of
/// its entities.
#[doc(hidden)]
#[derive(Debug)]
pub enum Snapshot {
    /// Zero for null.
    Reference(usize),
    Collection(Vec<usize>),
}

impl Snapshot {
    pub(crate) fn new(is_collection: bool) -> Self {
        if is_collection { Self::Collection(Vec::new()) } else { Self::Reference(0) }
    }

    pub(crate) fn addresses(&self) -> &[usize] {
        match self {
            Self::Reference(0) => &[],
            Self::Reference(address) => std::slice::from_ref(address),
            Self::Collection(addresses) => addresses,
        }
    }

    pub(crate) fn set(&mut self, entities: &[Arc<dyn EntityCell>]) {
        match self {
            Self::Reference(address) => *address = entities.first().map_or(0, address_of),
            Self::Collection(addresses) => *addresses = entities.iter().map(address_of).collect(),
        }
    }
}

/// The value of a navigation, of whatever type.
#[doc(hidden)]
pub trait NavigationValue: Any + Send + Sync {
    /// Whether the entities are those of the snapshot.
    fn matches(&self, snapshot: &Snapshot) -> bool;
    fn entities(&self) -> Vec<AnyTracked>;
    /// The entities that the navigation keeps alive.
    fn owned_entities(&self) -> Vec<AnyTracked>;
    /// Replaces the entities.
    fn set_entities(&mut self, entities: Vec<AnyTracked>);
    /// Changes the navigation and its snapshot. What the application has
    /// changed since the snapshot stays.
    fn apply(&mut self, changes: &[LinkChange], snapshot: Option<&mut Snapshot>);
    /// Makes the links to an entity weak.
    fn weaken(&mut self, address: usize);
    /// Makes the links of a collection to some entities weak.
    fn weaken_collection(&mut self, _addresses: &HashSet<usize>) {}
    fn as_any(&self) -> &dyn Any;
}

/// A navigation that another type of the hierarchy has: it is always empty.
pub(crate) struct NoNavigation;

impl NavigationValue for NoNavigation {
    fn matches(&self, _: &Snapshot) -> bool {
        true
    }

    fn entities(&self) -> Vec<AnyTracked> {
        Vec::new()
    }

    fn owned_entities(&self) -> Vec<AnyTracked> {
        Vec::new()
    }

    fn set_entities(&mut self, _: Vec<AnyTracked>) {}

    fn apply(&mut self, _: &[LinkChange], _: Option<&mut Snapshot>) {}

    fn weaken(&mut self, _: usize) {}

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn link_to<T: Entity>(entity: &Arc<dyn EntityCell>) -> Option<Link<T>> {
    Tracked::from_cell(entity).map(Link::new)
}

fn owned<T: Entity>(links: &[Link<T>]) -> Vec<AnyTracked> {
    let strong = links.iter().filter(|l| matches!(l, Link::Strong(_)));
    strong.filter_map(Link::get).map(|e| AnyTracked(e.as_cell())).collect()
}

impl<T: Entity> NavigationValue for Reference<T> {
    fn matches(&self, snapshot: &Snapshot) -> bool {
        self.link.as_ref().filter(|l| l.is_alive()).map(Link::address).as_slice() == snapshot.addresses()
    }

    fn entities(&self) -> Vec<AnyTracked> {
        self.get().map(|e| AnyTracked(e.as_cell())).into_iter().collect()
    }

    fn owned_entities(&self) -> Vec<AnyTracked> {
        owned(self.link.as_slice())
    }

    fn set_entities(&mut self, entities: Vec<AnyTracked>) {
        self.link = entities.first().and_then(|e| link_to(&e.0));
    }

    fn apply(&mut self, changes: &[LinkChange], snapshot: Option<&mut Snapshot>) {
        let mut unchanged = Snapshot::Reference(self.link.as_ref().map_or(0, Link::address));
        let is_changed = snapshot.as_ref().is_some_and(|s| !self.matches(s));
        let snapshot = snapshot.unwrap_or(&mut unchanged);
        let Snapshot::Reference(current) = snapshot else { return };
        let mut target = None;
        for change in changes {
            let address = address_of(&change.target);
            if change.is_added {
                *current = address;
                target = Some(&change.target);
            } else if *current == address {
                *current = 0;
                target = None;
            }
        }
        if !is_changed {
            match target {
                Some(target) => self.link = link_to(target),
                None if *current == 0 => self.link = None,
                None => {}
            }
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn weaken(&mut self, address: usize) {
        self.link.iter_mut().filter(|l| l.address() == address).for_each(Link::weaken);
    }
}

/// Adds and removes the changes. Afterwards, the list has each of these
/// entities once or not at all.
fn apply_to_list<I>(
    items: &mut Vec<I>,
    changes: &[LinkChange],
    address: impl Fn(&I) -> usize,
    create: impl Fn(&LinkChange) -> Option<I>,
) {
    if let [change] = changes {
        // Without a map, because adding to a long list one by one is common.
        let target = address_of(&change.target);
        let position = items.iter().position(|item| address(item) == target);
        let first = if change.is_added { position.map(|p| p + 1) } else { position };
        if let Some(mut index) = first {
            while let Some(next) = items[index..].iter().position(|item| address(item) == target) {
                index += next;
                items.remove(index);
            }
        } else if change.is_added {
            items.extend(create(change));
        }
        return;
    }
    // The last change of an entity counts.
    let mut wanted: HashMap<usize, bool> = HashMap::with_capacity(changes.len());
    for change in changes {
        wanted.insert(address_of(&change.target), change.is_added);
    }
    // The first one of those that are here already stays, and isn't added.
    items.retain(|item| wanted.get_mut(&address(item)).is_none_or(|is_missing| std::mem::replace(is_missing, false)));
    for change in changes {
        if wanted.remove(&address_of(&change.target)) == Some(true) {
            items.extend(create(change));
        }
    }
}

impl<T: Entity> NavigationValue for Collection<T> {
    fn matches(&self, snapshot: &Snapshot) -> bool {
        self.alive().map(Link::address).eq(snapshot.addresses().iter().copied())
    }

    fn entities(&self) -> Vec<AnyTracked> {
        self.iter().map(|e| AnyTracked(e.as_cell())).collect()
    }

    fn owned_entities(&self) -> Vec<AnyTracked> {
        owned(&self.links)
    }

    fn set_entities(&mut self, entities: Vec<AnyTracked>) {
        self.links = entities.iter().filter_map(|e| link_to(&e.0)).collect();
    }

    fn apply(&mut self, changes: &[LinkChange], snapshot: Option<&mut Snapshot>) {
        apply_to_list(&mut self.links, changes, Link::address, |c| link_to(&c.target));
        if let Some(Snapshot::Collection(addresses)) = snapshot {
            apply_to_list(addresses, changes, |a| *a, |c| Some(address_of(&c.target)));
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn weaken_collection(&mut self, addresses: &HashSet<usize>) {
        self.links.iter_mut().filter(|l| addresses.contains(&l.address())).for_each(Link::weaken);
    }

    fn weaken(&mut self, address: usize) {
        self.links.iter_mut().filter(|l| l.address() == address).for_each(Link::weaken);
    }
}

/// Makes sure that entities which refer to each other in a circle are freed
/// when the application no longer uses them, which .NET leaves to the garbage
/// collector: the link that closes a circle becomes weak.
///
/// It starts from the entities that the application holds, so everything they
/// refer to stays alive. If it holds several entities of one circle, the
/// collections among these don't keep them alive, so each of them keeps its
/// reference when the others are dropped.
pub(crate) fn break_cycles(entities: Vec<Arc<dyn EntityCell>>) {
    struct Step {
        entity: Arc<dyn EntityCell>,
        links: std::vec::IntoIter<Arc<dyn EntityCell>>,
    }
    #[derive(PartialEq)]
    enum Mark {
        OnPath,
        Done,
    }

    // How many references come from navigations and from the list.
    let positions: HashMap<usize, usize> = entities.iter().enumerate().map(|(i, e)| (address_of(e), i)).collect();
    let mut known = vec![1; entities.len()];
    let mut links: Vec<Vec<usize>> = Vec::with_capacity(entities.len());
    for entity in &entities {
        let targets = entity.owned_links();
        links.push(targets.iter().filter_map(|t| positions.get(&address_of(t)).copied()).collect());
        links[links.len() - 1].iter().for_each(|target| known[*target] += 1);
    }
    let is_held: Vec<bool> = entities.iter().zip(known).map(|(e, known)| Arc::strong_count(e) > known).collect();
    let circles = circles(&links);
    for (position, targets) in links.iter().enumerate() {
        let targets = targets.iter().filter(|t| is_held[**t] && circles[**t] == circles[position]);
        let targets: HashSet<usize> = targets.map(|t| address_of(&entities[*t])).collect();
        if !targets.is_empty() {
            entities[position].weaken_collections(&targets);
        }
    }
    let (held, rest): (Vec<_>, Vec<_>) = entities.into_iter().zip(is_held).partition(|(_, is_held)| *is_held);

    let mut marks: HashMap<usize, Mark> = HashMap::new();
    let mut path: Vec<Step> = Vec::new();
    for (root, _) in held.into_iter().chain(rest) {
        if marks.contains_key(&address_of(&root)) {
            continue;
        }
        marks.insert(address_of(&root), Mark::OnPath);
        let links = root.owned_links().into_iter();
        path.push(Step { entity: root, links });
        while let Some(step) = path.last_mut() {
            let Some(target) = step.links.next() else {
                marks.insert(address_of(&step.entity), Mark::Done);
                path.pop();
                continue;
            };
            let address = address_of(&target);
            match marks.get(&address) {
                Some(Mark::Done) => {}
                Some(Mark::OnPath) => {
                    // From the end of the path back to the target. The first
                    // link is the right one, unless its entity is borrowed.
                    let mut next = address;
                    for step in path.iter().rev() {
                        if step.entity.weaken(next) {
                            break;
                        }
                        next = address_of(&step.entity);
                        if next == address {
                            break;
                        }
                    }
                }
                None => {
                    marks.insert(address, Mark::OnPath);
                    let links = target.owned_links().into_iter();
                    path.push(Step { entity: target, links });
                }
            }
        }
    }
}

/// A number for every node of a graph, which is the same for two nodes if each
/// can be reached from the other one (Tarjan's algorithm).
fn circles(links: &[Vec<usize>]) -> Vec<usize> {
    const NEW: usize = usize::MAX;
    // The order of the visits, and the earliest node on the stack that a node
    // reaches.
    let (mut visited, mut lowest) = (vec![NEW; links.len()], vec![0; links.len()]);
    let mut circles = vec![NEW; links.len()];
    let (mut count, mut stack, mut path) = (0, Vec::new(), Vec::new());
    for root in 0..links.len() {
        if visited[root] == NEW {
            path.push((root, 0));
        }
        while let Some((node, next)) = path.last_mut() {
            let node = *node;
            if *next == 0 {
                (visited[node], lowest[node]) = (count, count);
                count += 1;
                stack.push(node);
            }
            if let Some(&target) = links[node].get(*next) {
                *next += 1;
                if visited[target] == NEW {
                    path.push((target, 0));
                } else if circles[target] == NEW {
                    lowest[node] = lowest[node].min(visited[target]);
                }
                continue;
            }
            path.pop();
            if let Some((parent, _)) = path.last() {
                lowest[*parent] = lowest[*parent].min(lowest[node]);
            }
            if lowest[node] == visited[node] {
                while let Some(member) = stack.pop() {
                    circles[member] = node;
                    if member == node {
                        break;
                    }
                }
            }
        }
    }
    circles
}

/// `INavigationBase` before it is part of a model: what `#[derive(Entity)]`
/// knows about a navigation.
#[derive(Debug, Clone)]
pub struct NavigationDefinition {
    pub(crate) name: &'static str,
    pub(crate) target: TypeId,
    pub(crate) is_collection: bool,
    /// Adds the target to the model. Gets the position of the entity type with
    /// the navigation, and that of the navigation.
    pub(crate) add_target: fn(&mut crate::ModelBuilder, (usize, usize)),
    pub(crate) foreign_key: Vec<&'static str>,
    pub(crate) inverse: Option<&'static str>,
    pub(crate) delete_behavior: Option<crate::metadata::DeleteBehavior>,
    pub(crate) is_required: bool,
}

impl NavigationDefinition {
    /// A navigation of type `N`: `Reference<T>` or `Collection<T>`.
    pub fn new<N: NavigationField>(name: &'static str) -> Self {
        Self {
            name,
            target: TypeId::of::<N::Target>(),
            is_collection: N::IS_COLLECTION,
            add_target: |model, owner| model.add_navigation_target::<N::Target>(owner),
            foreign_key: Vec::new(),
            inverse: None,
            delete_behavior: None,
            is_required: false,
        }
    }

    /// `[ForeignKey(names)]`
    pub fn foreign_key(mut self, names: &[&'static str]) -> Self {
        self.foreign_key = names.to_vec();
        self
    }

    /// `[InverseProperty(name)]`
    pub fn inverse_property(mut self, name: &'static str) -> Self {
        self.inverse = Some(name);
        self
    }

    /// `[DeleteBehavior(behavior)]`
    pub fn delete_behavior(mut self, behavior: crate::metadata::DeleteBehavior) -> Self {
        self.delete_behavior = Some(behavior);
        self
    }

    /// `[Required]`
    pub fn required(mut self) -> Self {
        self.is_required = true;
        self
    }
}
