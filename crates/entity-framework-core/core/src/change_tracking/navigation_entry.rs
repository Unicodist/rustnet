//! `ReferenceEntry` and `CollectionEntry`

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::state_manager::Key;
use crate::change_tracking::{EntityEntry, EntityState};
use crate::entity::Entity;
use crate::metadata::{EntityType, Navigation};
use crate::navigation::{Collection, NavigationExpression, NavigationField, Reference};
use crate::query::{ExpressionNode, Queryable, has_key, sides};

/// `ReferenceEntry<TEntity, TProperty>` and
/// `CollectionEntry<TEntity, TRelatedEntity>`: what the context knows about a
/// navigation of an entity. Returned by [`EntityEntry::reference`] and
/// [`EntityEntry::collection`].
///
/// Use it to read related entities later than the entity itself:
///
/// ```
/// # use rustnet_entity_framework_core::*;
/// # use rustnet_system::Result;
/// # #[derive(Entity, Default)]
/// # struct Blog { blog_id: i32, posts: Collection<Post> }
/// # #[derive(Entity, Default)]
/// # struct Post { post_id: i32, rating: i32, blog_id: i32 }
/// async fn example(db: &DbContext, blog: &Tracked<Blog>) -> Result<()> {
///     db.entry(blog)?.collection(|b| b.posts).load_async().await?;
///     println!("{} posts", blog.read().posts.len());
///
///     // Or only some of them, or none:
///     let posts = db.entry(blog)?.collection(|b| b.posts).query()?;
///     println!("{} good posts", posts.count_where_async(|p| p.rating.gt(3)).await?);
///     Ok(())
/// }
/// ```
pub struct NavigationEntry<'a, T, N> {
    entry: &'a EntityEntry<T>,
    index: usize,
    _navigation: PhantomData<fn() -> N>,
}

impl<T: Entity> EntityEntry<T> {
    /// `Reference(p => p.Blog)`: a navigation to one entity.
    pub fn reference<P: Entity>(
        &self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Reference<P>>,
    ) -> NavigationEntry<'_, T, Reference<P>> {
        NavigationEntry { entry: self, index: navigation(T::properties()).index(), _navigation: PhantomData }
    }

    /// `Collection(b => b.Posts)`: a navigation to several entities.
    pub fn collection<P: Entity>(
        &self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Collection<P>>,
    ) -> NavigationEntry<'_, T, Collection<P>> {
        NavigationEntry { entry: self, index: navigation(T::properties()).index(), _navigation: PhantomData }
    }
}

impl<T: Entity, N: NavigationField> NavigationEntry<'_, T, N> {
    /// `Metadata`: the navigation.
    pub fn metadata(&self) -> &Navigation {
        &self.entry.entity_type.navigations[self.index]
    }

    /// `IsLoaded`: whether the context has read the entities of the navigation,
    /// with [`include`](Queryable::include) or [`load_async`](Self::load_async).
    /// A reference that has an entity is loaded too.
    pub fn is_loaded(&self) -> bool {
        let state = self.entry.context.state.lock();
        state.find(self.entry.entity.address()).is_some_and(|e| e.links.is_loaded(self.index))
    }

    /// `IsLoaded = loaded`. With `false`, [`load_async`](Self::load_async)
    /// reads the entities again.
    pub fn set_is_loaded(&self, loaded: bool) {
        let mut state = self.entry.context.state.lock();
        if let Some(entry) = state.find_mut(self.entry.entity.address()) {
            entry.links.set_loaded(self.index, loaded);
        }
    }

    /// `LoadAsync()`: reads the entities of the navigation, unless they are
    /// [loaded](Self::is_loaded) already.
    pub async fn load_async(&self) -> Result<()> {
        self.load_async_with_token(&CancellationToken::default()).await
    }

    /// `LoadAsync(cancellationToken)`
    pub async fn load_async_with_token(&self, token: &CancellationToken) -> Result<()> {
        // The foreign key can have changed since.
        self.entry.context.state.lock().detect_changes_of(self.entry.entity.address())?;
        if self.is_loaded() {
            return Ok(());
        }
        if N::Target::IS_OWNED {
            // They are tracked together with their owner.
            if let Some(key) = self.stored_key()? {
                self.entry.context.load_owned::<N::Target>(self.metadata(), &key, token).await?;
            }
        } else if let Some(query) = self.create_query()? {
            query.to_list_async_with_token(token).await?;
        }
        self.set_is_loaded(true);
        Ok(())
    }

    /// `Query()`: the query that [`load_async`](Self::load_async) runs, to
    /// extend it.
    pub fn query(&self) -> Result<Queryable<N::Target>> {
        if N::Target::TOTAL.properties == 0 {
            return Err(Exception::not_supported(format!(
                "There is no query for the navigation '{}.{}', because the owned type '{}' has no properties. Its \
                 entities can only be read with their owner.",
                self.entry.entity_type.name,
                self.metadata().name(),
                self.target().name
            )));
        }
        match self.create_query()? {
            Some(query) => Ok(query),
            None => {
                let remote = sides(self.metadata()).1;
                Ok(self.filtered(has_key(self.target(), &remote[..1], &[])))
            }
        }
    }

    fn target(&self) -> &Arc<EntityType> {
        &self.entry.context.model().entity_types()[self.metadata().target_entity_type()]
    }

    fn filtered(&self, condition: ExpressionNode) -> Queryable<N::Target> {
        Queryable::all(self.entry.context.clone(), self.target().clone()).filter(condition).without_shadow_properties()
    }

    /// The query, or `None` if the entity can't have related ones in the
    /// database.
    fn create_query(&self) -> Result<Option<Queryable<N::Target>>> {
        let remote = sides(self.metadata()).1;
        Ok(self.stored_key()?.map(|key| self.filtered(has_key(self.target(), remote, &[&key]))))
    }

    /// The key that the navigation follows, or `None` if the entity can't have
    /// related ones in the database.
    fn stored_key(&self) -> Result<Option<Key>> {
        let local = sides(self.metadata()).0;
        let mut state = self.entry.context.state.lock();
        let address = self.entry.entity.address();
        state.detect_changes_of(address)?;
        let Some(entry) = state.find(address).filter(|e| e.state != EntityState::Detached) else {
            // CoreStrings.CannotLoadDetached
            return Err(Exception::invalid_operation(format!(
                "The navigation '{}.{}' cannot be loaded because the entity is not being tracked. Navigations can only \
                 be loaded for tracked entities.",
                self.entry.entity_type.name,
                self.metadata().name()
            )));
        };
        if local.iter().any(|p| entry.temporary_value(*p).is_some()) {
            return Ok(None);
        }
        let values = local.iter().map(|p| entry.value(*p)).collect::<Result<Vec<_>>>()?;
        if values.iter().any(|v| v.is_null()) {
            return Ok(None);
        }
        Ok(Some(Key::new(values)))
    }
}

impl<T: Entity, N: NavigationField + Clone> NavigationEntry<'_, T, N> {
    /// `CurrentValue`: the navigation. Change it through the entity:
    /// `post.write().blog.set(&blog)`.
    pub fn current_value(&self) -> Result<N> {
        let entity = self.entry.entity.try_read()?;
        let navigation = entity.navigation(self.index).as_any();
        Ok(navigation.downcast_ref::<N>().expect("the index belongs to a navigation of this type").clone())
    }
}

impl<T, N> Clone for NavigationEntry<'_, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, N> Copy for NavigationEntry<'_, T, N> {}

impl<T, N> fmt::Debug for NavigationEntry<'_, T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.entry.entity_type.name(), self.entry.entity_type.navigations()[self.index].name())
    }
}
