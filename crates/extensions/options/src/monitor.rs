//! `OptionsMonitor<TOptions>`.

use crate::{
    IOptionsChangeTokenSource, IOptionsFactory, IOptionsMonitor, IOptionsMonitorCache, Options, OptionsChangeListener,
};
use rustnet_extensions_primitives::{CallbackRegistration, ChangeToken};
use rustnet_system::{IDisposable, Result};
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock, Weak};

/// `OptionsMonitor<TOptions>`: the singleton behind [`IOptionsMonitor`].
///
/// Instances are cached in an [`IOptionsMonitorCache`]. When an
/// [`IOptionsChangeTokenSource`] fires, the instance it names is evicted,
/// recomputed, and passed to every `on_change` listener.
pub struct OptionsMonitor<T: Send + Sync + 'static> {
    inner: Arc<Inner<T>>,
    registrations: Vec<CallbackRegistration>,
}

struct Inner<T: Send + Sync + 'static> {
    factory: Arc<dyn IOptionsFactory<T>>,
    cache: Arc<dyn IOptionsMonitorCache<T>>,
    listeners: RwLock<Listeners<T>>,
}

type SharedListener<T> = Arc<dyn Fn(Arc<T>, &str) + Send + Sync>;

struct Listeners<T> {
    next_id: u64,
    list: Vec<(u64, SharedListener<T>)>,
}

impl<T: Send + Sync + 'static> Inner<T> {
    fn get(&self, name: &str) -> Result<Arc<T>> {
        self.cache.get_or_add(name, &mut || self.factory.create(name))
    }

    fn invoke_changed(&self, name: &str) {
        self.cache.try_remove(name);
        let listeners: Vec<_> =
            self.listeners.read().unwrap_or_else(PoisonError::into_inner).list.iter().map(|(_, l)| l.clone()).collect();
        if listeners.is_empty() {
            return;
        }
        // A failure is reported by the next `get`; listeners only see valid options.
        if let Ok(options) = self.get(name) {
            for listener in listeners {
                listener(options.clone(), name);
            }
        }
    }
}

impl<T: Send + Sync + 'static> OptionsMonitor<T> {
    /// `new OptionsMonitor<TOptions>(factory, sources, cache)`
    pub fn new(
        factory: Arc<dyn IOptionsFactory<T>>,
        sources: Vec<Arc<dyn IOptionsChangeTokenSource<T>>>,
        cache: Arc<dyn IOptionsMonitorCache<T>>,
    ) -> Self {
        let inner =
            Arc::new(Inner { factory, cache, listeners: RwLock::new(Listeners { next_id: 0, list: Vec::new() }) });
        let registrations = sources
            .into_iter()
            .map(|source| {
                let weak: Weak<Inner<T>> = Arc::downgrade(&inner);
                let producer_source = source.clone();
                ChangeToken::on_change(
                    move || Some(producer_source.get_change_token()),
                    move || {
                        if let Some(inner) = weak.upgrade() {
                            inner.invoke_changed(source.name());
                        }
                    },
                )
            })
            .collect();
        Self { inner, registrations }
    }
}

impl<T: Send + Sync + 'static> IOptionsMonitor<T> for OptionsMonitor<T> {
    fn current_value(&self) -> Result<Arc<T>> {
        self.inner.get(Options::DEFAULT_NAME)
    }

    fn get(&self, name: &str) -> Result<Arc<T>> {
        self.inner.get(name)
    }

    fn on_change(&self, listener: OptionsChangeListener<T>) -> CallbackRegistration {
        let id = {
            let mut listeners = self.inner.listeners.write().unwrap_or_else(PoisonError::into_inner);
            let id = listeners.next_id;
            listeners.next_id += 1;
            listeners.list.push((id, Arc::from(listener)));
            id
        };
        let weak = Arc::downgrade(&self.inner);
        CallbackRegistration::new(move || {
            if let Some(inner) = weak.upgrade() {
                let removed = {
                    let mut listeners = inner.listeners.write().unwrap_or_else(PoisonError::into_inner);
                    listeners.list.iter().position(|(lid, _)| *lid == id).map(|i| listeners.list.remove(i))
                };
                drop(removed);
            }
        })
    }
}

impl<T: Send + Sync + 'static> Drop for OptionsMonitor<T> {
    /// `Dispose()`: stops listening to the change token sources.
    fn drop(&mut self) {
        for r in &mut self.registrations {
            r.dispose();
        }
    }
}

impl<T: Send + Sync + 'static> fmt::Debug for OptionsMonitor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionsMonitor").field("sources", &self.registrations.len()).finish_non_exhaustive()
    }
}
