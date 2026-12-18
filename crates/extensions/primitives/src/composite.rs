//! `CompositeChangeToken`.

use crate::{CallbackRegistration, ChangeCallback, IChangeToken, TriggerChangeToken};
use rustnet_system::IDisposable;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// `CompositeChangeToken`: changes when any of its tokens changes.
///
/// ```
/// use rustnet_extensions_primitives::*;
/// use std::sync::Arc;
///
/// let a = Arc::new(TriggerChangeToken::new());
/// let b = Arc::new(TriggerChangeToken::new());
/// let composite = CompositeChangeToken::new(vec![a.clone(), b.clone()]);
/// assert!(!composite.has_changed());
/// b.trigger();
/// assert!(composite.has_changed());
/// ```
pub struct CompositeChangeToken {
    tokens: Vec<Arc<dyn IChangeToken>>,
    active: bool,
    inner: Arc<Inner>,
}

struct Inner {
    trigger: TriggerChangeToken,
    // Registrations on the child tokens, made on the first callback
    // registration (as .NET does lazily) and disposed once any child fires.
    children: OnceLock<()>,
    registrations: Mutex<Vec<CallbackRegistration>>,
    // Set when the composite is dropped: from then on, the child
    // registrations are released as soon as no callback is waiting on it.
    dropped: AtomicBool,
}

impl Inner {
    fn release_children(&self) {
        let registrations = std::mem::take(&mut *self.registrations.lock().unwrap_or_else(PoisonError::into_inner));
        for mut r in registrations {
            r.dispose();
        }
    }

    fn fire(&self) {
        self.release_children();
        self.trigger.trigger();
    }

    /// Releases the child registrations of a dropped composite that nobody
    /// is listening to any more, so a long-lived child does not keep it alive.
    fn release_if_unobserved(&self) {
        if self.dropped.load(Ordering::Acquire) && self.trigger.pending_callbacks() == 0 {
            self.release_children();
        }
    }
}

impl CompositeChangeToken {
    /// `new CompositeChangeToken(changeTokens)`
    pub fn new<T: IChangeToken + 'static>(tokens: Vec<Arc<T>>) -> Self {
        Self::from_tokens(tokens.into_iter().map(|t| t as Arc<dyn IChangeToken>).collect())
    }

    /// `new CompositeChangeToken(changeTokens)` over tokens of different types.
    pub fn from_tokens(tokens: Vec<Arc<dyn IChangeToken>>) -> Self {
        let active = tokens.iter().any(|t| t.active_change_callbacks());
        Self {
            tokens,
            active,
            inner: Arc::new(Inner {
                trigger: TriggerChangeToken::new(),
                children: OnceLock::new(),
                registrations: Mutex::new(Vec::new()),
                dropped: AtomicBool::new(false),
            }),
        }
    }

    /// `ChangeTokens`
    pub fn change_tokens(&self) -> &[Arc<dyn IChangeToken>] {
        &self.tokens
    }

    fn ensure_callbacks_initialized(&self) {
        self.inner.children.get_or_init(|| {
            let mut registrations = Vec::new();
            for token in self.tokens.iter().filter(|t| t.active_change_callbacks()) {
                // A strong reference, as in .NET: registrations on the
                // composite keep working after the caller drops it.
                let inner = self.inner.clone();
                let r = token.register_change_callback(Box::new(move || inner.fire()));
                registrations.push(r);
            }
            let mut slot = self.inner.registrations.lock().unwrap_or_else(PoisonError::into_inner);
            if self.inner.trigger.has_changed() {
                // A child fired while we were registering: nothing left to listen to.
                drop(slot);
                for mut r in registrations {
                    r.dispose();
                }
            } else {
                *slot = registrations;
            }
        });
    }
}

impl IChangeToken for CompositeChangeToken {
    fn has_changed(&self) -> bool {
        self.inner.trigger.has_changed() || self.tokens.iter().any(|t| t.has_changed())
    }

    fn active_change_callbacks(&self) -> bool {
        self.active
    }

    fn register_change_callback(&self, callback: ChangeCallback) -> CallbackRegistration {
        self.ensure_callbacks_initialized();
        let mut registration = self.inner.trigger.register_change_callback(callback);
        if !registration.is_active() {
            return registration;
        }
        // Weak: the callback may (through `ChangeToken::on_change`) own this
        // registration, and a strong reference would be a cycle.
        let inner = Arc::downgrade(&self.inner);
        CallbackRegistration::new(move || {
            registration.dispose();
            if let Some(inner) = inner.upgrade() {
                inner.release_if_unobserved();
            }
        })
    }
}

impl Drop for CompositeChangeToken {
    /// Registrations made on the composite keep it alive (as in .NET), but
    /// once it is dropped and has no live callbacks, its registrations on
    /// the child tokens are released.
    fn drop(&mut self) {
        self.inner.dropped.store(true, Ordering::Release);
        self.inner.release_if_unobserved();
    }
}

impl fmt::Debug for CompositeChangeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompositeChangeToken")
            .field("tokens", &self.tokens.len())
            .field("has_changed", &self.has_changed())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NullChangeToken;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn fires_once_when_any_child_fires() {
        let a = Arc::new(TriggerChangeToken::new());
        let b = Arc::new(TriggerChangeToken::new());
        let composite = CompositeChangeToken::new(vec![a.clone(), b.clone()]);
        assert!(composite.active_change_callbacks());
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        composite.register_change_callback(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        a.trigger();
        b.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(composite.has_changed());
    }

    #[test]
    fn passive_children_make_it_passive() {
        let composite = CompositeChangeToken::from_tokens(vec![NullChangeToken::singleton()]);
        assert!(!composite.active_change_callbacks());
        assert!(!composite.has_changed());
        assert_eq!(composite.change_tokens().len(), 1);
    }

    #[test]
    fn already_changed_child_runs_callback_immediately() {
        let a = Arc::new(TriggerChangeToken::new());
        a.trigger();
        let composite = CompositeChangeToken::new(vec![a]);
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        composite.register_change_callback(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn disposed_callback_does_not_run() {
        let a = Arc::new(TriggerChangeToken::new());
        let composite = CompositeChangeToken::new(vec![a.clone()]);
        let mut r = composite.register_change_callback(Box::new(|| unreachable!()));
        r.dispose();
        a.trigger();
        assert!(composite.has_changed());
    }

    #[test]
    fn registrations_outlive_the_composite() {
        let a = Arc::new(TriggerChangeToken::new());
        let composite = CompositeChangeToken::new(vec![a.clone()]);
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        composite.register_change_callback(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        drop(composite);
        a.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dropped_unobserved_composite_releases_children() {
        let a = Arc::new(TriggerChangeToken::new());
        let composite = CompositeChangeToken::new(vec![a.clone()]);
        let mut r = composite.register_change_callback(Box::new(|| unreachable!()));
        drop(composite);
        assert_eq!(a.pending_callbacks(), 1, "a live callback keeps the composite registered");
        r.dispose();
        assert_eq!(a.pending_callbacks(), 0);

        let composite = CompositeChangeToken::new(vec![a.clone()]);
        let mut r = composite.register_change_callback(Box::new(|| unreachable!()));
        r.dispose();
        assert_eq!(a.pending_callbacks(), 1, "still owned by the caller");
        drop(composite);
        assert_eq!(a.pending_callbacks(), 0);
    }

    #[test]
    fn fire_and_forget_on_change_over_composite_does_not_leak() {
        let child = Arc::new(TriggerChangeToken::new());
        let marker = Arc::new(());
        let (weak_child, m) = (Arc::downgrade(&child), marker.clone());
        drop(crate::ChangeToken::on_change(
            move || {
                let child = weak_child.upgrade()?;
                Some(Arc::new(CompositeChangeToken::new(vec![child])) as Arc<dyn IChangeToken>)
            },
            move || {
                let _ = &m;
            },
        ));
        assert_eq!(Arc::strong_count(&marker), 2, "subscribed while the child lives");
        drop(child);
        assert_eq!(Arc::strong_count(&marker), 1, "the subscription is freed with the child");
    }

    #[test]
    fn on_change_with_fresh_composites() {
        let a = Arc::new(std::sync::Mutex::new(Arc::new(TriggerChangeToken::new())));
        let n = Arc::new(AtomicUsize::new(0));
        let (p, c) = (a.clone(), n.clone());
        crate::ChangeToken::on_change(
            move || {
                let child = p.lock().unwrap().clone();
                Some(Arc::new(CompositeChangeToken::new(vec![child])) as Arc<dyn IChangeToken>)
            },
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        );
        for _ in 0..2 {
            let old = std::mem::replace(&mut *a.lock().unwrap(), Arc::new(TriggerChangeToken::new()));
            old.trigger();
        }
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }
}
