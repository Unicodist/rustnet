//! `IChangeToken` and `ChangeToken.OnChange`.

use crate::{CallbackRegistration, ChangeCallback};
use rustnet_system::IDisposable;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// `IChangeToken`: propagates notifications that a change has occurred.
///
/// A token changes at most once. Sources hand out a new token after each
/// change, so consumers that want every change use
/// [`ChangeToken::on_change`].
pub trait IChangeToken: Send + Sync {
    /// `HasChanged`: whether a change has occurred.
    fn has_changed(&self) -> bool;

    /// `ActiveChangeCallbacks`: whether the token proactively runs
    /// callbacks. When `false`, consumers must poll
    /// [`has_changed`](Self::has_changed).
    fn active_change_callbacks(&self) -> bool;

    /// `RegisterChangeCallback(callback, state)`: runs `callback` when the
    /// token changes (immediately, if it already has). Dispose the returned
    /// registration to unregister.
    fn register_change_callback(&self, callback: ChangeCallback) -> CallbackRegistration;
}

/// A token that never changes (`NullChangeToken.Singleton`), for sources
/// that do not support change notification.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullChangeToken;

impl NullChangeToken {
    /// `NullChangeToken.Singleton`, as a shareable token.
    pub fn singleton() -> Arc<dyn IChangeToken> {
        static SINGLETON: std::sync::OnceLock<Arc<dyn IChangeToken>> = std::sync::OnceLock::new();
        SINGLETON.get_or_init(|| Arc::new(NullChangeToken)).clone()
    }
}

impl IChangeToken for NullChangeToken {
    fn has_changed(&self) -> bool {
        false
    }
    fn active_change_callbacks(&self) -> bool {
        false
    }
    fn register_change_callback(&self, _callback: ChangeCallback) -> CallbackRegistration {
        CallbackRegistration::empty()
    }
}

/// `ChangeToken`: static helpers for consuming change tokens.
pub struct ChangeToken;

impl ChangeToken {
    /// `ChangeToken.OnChange(changeTokenProducer, changeTokenConsumer)`:
    /// runs `consumer` every time the token from `producer` changes, asking
    /// `producer` for a fresh token after each change. Stops when `producer`
    /// returns `None` or the returned registration is disposed.
    ///
    /// The next token is obtained *before* `consumer` runs, so a change that
    /// happens while `consumer` is running is not lost, as in .NET.
    ///
    /// The registration stays alive as long as the current token does, even
    /// if the returned handle is dropped; dispose it to stop listening.
    pub fn on_change<P, C>(producer: P, consumer: C) -> CallbackRegistration
    where
        P: Fn() -> Option<Arc<dyn IChangeToken>> + Send + Sync + 'static,
        C: Fn() + Send + Sync + 'static,
    {
        let state =
            Arc::new(OnChange { producer, consumer, disposed: AtomicBool::new(false), current: Mutex::new(None) });
        let token = (state.producer)();
        OnChange::register(&state, token);
        CallbackRegistration::new(move || {
            state.disposed.store(true, Ordering::Release);
            let current = state.current.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(mut registration) = current {
                registration.dispose();
            }
        })
    }

    /// `ChangeToken.OnChange<TState>(producer, consumer, state)`: the form
    /// that passes `state` to `consumer`.
    pub fn on_change_with_state<P, C, S>(producer: P, consumer: C, state: S) -> CallbackRegistration
    where
        P: Fn() -> Option<Arc<dyn IChangeToken>> + Send + Sync + 'static,
        C: Fn(&S) + Send + Sync + 'static,
        S: Send + Sync + 'static,
    {
        Self::on_change(producer, move || consumer(&state))
    }
}

struct OnChange<P, C> {
    producer: P,
    consumer: C,
    disposed: AtomicBool,
    current: Mutex<Option<CallbackRegistration>>,
}

impl<P, C> OnChange<P, C>
where
    P: Fn() -> Option<Arc<dyn IChangeToken>> + Send + Sync + 'static,
    C: Fn() + Send + Sync + 'static,
{
    fn register(this: &Arc<Self>, token: Option<Arc<dyn IChangeToken>>) {
        let Some(token) = token else { return };
        if this.disposed.load(Ordering::Acquire) {
            return;
        }
        // Set by the callback before anything else, so we know for certain
        // whether this registration is spent, whichever thread fired it.
        let fired = Arc::new(AtomicBool::new(false));
        let (state, flag) = (this.clone(), fired.clone());
        let mut registration = token.register_change_callback(Box::new(move || {
            flag.store(true, Ordering::Release);
            state.fired();
        }));
        let mut current = this.current.lock().unwrap_or_else(PoisonError::into_inner);
        if this.disposed.load(Ordering::Acquire) || fired.load(Ordering::Acquire) {
            // Disposed meanwhile, or the callback already ran and stored (or
            // will store, after this lock is released) the registration for
            // the next token: storing this spent one would hide it.
            drop(current);
            registration.dispose();
        } else {
            // A callback that fires from now on stores its successor after us.
            *current = Some(registration);
        }
    }

    fn fired(self: Arc<Self>) {
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        let next = (self.producer)();
        // Re-register even if the consumer panics, like .NET's try/finally.
        struct Reregister<'a, P, C>
        where
            P: Fn() -> Option<Arc<dyn IChangeToken>> + Send + Sync + 'static,
            C: Fn() + Send + Sync + 'static,
        {
            state: &'a Arc<OnChange<P, C>>,
            next: Option<Option<Arc<dyn IChangeToken>>>,
        }
        impl<P, C> Drop for Reregister<'_, P, C>
        where
            P: Fn() -> Option<Arc<dyn IChangeToken>> + Send + Sync + 'static,
            C: Fn() + Send + Sync + 'static,
        {
            fn drop(&mut self) {
                if let Some(next) = self.next.take() {
                    OnChange::register(self.state, next);
                }
            }
        }
        let _guard = Reregister { state: &self, next: Some(next) };
        (self.consumer)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TriggerChangeToken;
    use std::sync::atomic::AtomicUsize;

    struct Source {
        token: Mutex<Arc<TriggerChangeToken>>,
    }

    impl Source {
        fn new() -> Arc<Self> {
            Arc::new(Self { token: Mutex::new(Arc::new(TriggerChangeToken::new())) })
        }
        fn token(&self) -> Arc<dyn IChangeToken> {
            self.token.lock().unwrap().clone()
        }
        fn change(&self) {
            let old = std::mem::replace(&mut *self.token.lock().unwrap(), Arc::new(TriggerChangeToken::new()));
            old.trigger();
        }
    }

    #[test]
    fn null_token_never_fires() {
        let t = NullChangeToken::singleton();
        assert!(!t.has_changed() && !t.active_change_callbacks());
        let r = t.register_change_callback(Box::new(|| unreachable!()));
        assert!(!r.is_active());
    }

    #[test]
    fn on_change_follows_new_tokens_until_disposed() {
        let source = Source::new();
        let n = Arc::new(AtomicUsize::new(0));
        let (s, c) = (source.clone(), n.clone());
        let mut r = ChangeToken::on_change(
            move || Some(s.token()),
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        );
        for _ in 0..3 {
            source.change();
        }
        assert_eq!(n.load(Ordering::SeqCst), 3);
        r.dispose();
        source.change();
        assert_eq!(n.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn dropped_handle_keeps_listening() {
        let source = Source::new();
        let n = Arc::new(AtomicUsize::new(0));
        let (s, c) = (source.clone(), n.clone());
        drop(ChangeToken::on_change(
            move || Some(s.token()),
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        ));
        source.change();
        source.change();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn producer_returning_none_stops() {
        let token = Arc::new(TriggerChangeToken::new());
        let n = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let (t, c, k) = (token.clone(), n.clone(), calls.clone());
        ChangeToken::on_change(
            move || (k.fetch_add(1, Ordering::SeqCst) == 0).then(|| t.clone() as Arc<dyn IChangeToken>),
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        );
        token.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn change_during_consumer_is_not_lost() {
        let source = Source::new();
        let n = Arc::new(AtomicUsize::new(0));
        let (s, s2, c) = (source.clone(), source.clone(), n.clone());
        ChangeToken::on_change(
            move || Some(s.token()),
            move || {
                if c.fetch_add(1, Ordering::SeqCst) == 0 {
                    s2.change();
                }
            },
        );
        source.change();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn already_changed_token_does_not_hide_the_live_registration() {
        let fired = Arc::new(TriggerChangeToken::new());
        fired.trigger();
        let next = Arc::new(TriggerChangeToken::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let n = Arc::new(AtomicUsize::new(0));
        let (f, x, k, c) = (fired.clone(), next.clone(), calls.clone(), n.clone());
        let mut r = ChangeToken::on_change(
            move || {
                let t: Arc<dyn IChangeToken> =
                    if k.fetch_add(1, Ordering::SeqCst) == 0 { f.clone() } else { x.clone() };
                Some(t)
            },
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        );
        assert_eq!(n.load(Ordering::SeqCst), 1);
        r.dispose();
        next.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1, "disposed registration must not fire");
    }

    #[test]
    fn concurrent_fire_during_registration_keeps_listening() {
        for _ in 0..200 {
            let source = Source::new();
            let n = Arc::new(AtomicUsize::new(0));
            let (s, c) = (source.clone(), n.clone());
            let changer = {
                let source = source.clone();
                std::thread::spawn(move || source.change())
            };
            let mut r = ChangeToken::on_change(
                move || Some(s.token()),
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                },
            );
            changer.join().unwrap();
            let before = n.load(Ordering::SeqCst);
            assert!(before <= 1);
            source.change();
            assert_eq!(n.load(Ordering::SeqCst), before + 1, "still subscribed after a racing change");
            r.dispose();
            source.change();
            assert_eq!(n.load(Ordering::SeqCst), before + 1, "dispose stops the latest registration");
        }
    }

    #[test]
    fn composite_with_changed_passive_child_still_fires() {
        struct Passive;
        impl IChangeToken for Passive {
            fn has_changed(&self) -> bool {
                true
            }
            fn active_change_callbacks(&self) -> bool {
                false
            }
            fn register_change_callback(&self, _: ChangeCallback) -> CallbackRegistration {
                CallbackRegistration::empty()
            }
        }
        let active = Arc::new(TriggerChangeToken::new());
        let composite: Arc<dyn IChangeToken> =
            Arc::new(crate::CompositeChangeToken::from_tokens(vec![Arc::new(Passive), active.clone()]));
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        let produced = Arc::new(AtomicUsize::new(0));
        ChangeToken::on_change(
            move || (produced.fetch_add(1, Ordering::SeqCst) == 0).then(|| composite.clone()),
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            },
        );
        active.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn state_is_passed() {
        let source = Source::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = source.clone();
        ChangeToken::on_change_with_state(
            move || Some(s.token()),
            |seen: &Arc<Mutex<Vec<u8>>>| seen.lock().unwrap().push(7),
            seen.clone(),
        );
        source.change();
        assert_eq!(*seen.lock().unwrap(), [7]);
    }
}
