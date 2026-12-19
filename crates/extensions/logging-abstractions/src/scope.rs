//! Logger scopes: `BeginScope`, `IExternalScopeProvider` and
//! `LoggerExternalScopeProvider`.

use crate::LogState;
use rustnet_system::IDisposable;
use std::any::Any;
use std::cell::RefCell;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

/// The state of a scope: shared, because providers keep it for the
/// scope's lifetime and may read it from their own threads.
pub type ScopeState = Arc<dyn LogState + Send + Sync>;

/// The `IDisposable` that `BeginScope` returns: ends the scope when dropped
/// or disposed.
///
/// Scopes are ambient per thread (as .NET's are per async flow), so the
/// guard is `!Send`: it must end on the thread that began it. Across
/// `.await` points use [`LoggerScopeFutureExt::with_logger_scope`] instead
/// of holding a guard.
#[must_use = "the scope ends when this guard is dropped"]
pub struct LoggerScope {
    inner: Option<Box<dyn Any>>,
    _not_send: PhantomData<*const ()>,
}

impl LoggerScope {
    /// A scope that does nothing (`NullScope.Instance`).
    pub const fn none() -> Self {
        Self { inner: None, _not_send: PhantomData }
    }

    /// Wraps a provider's guard: dropping the scope drops `guard`.
    pub fn new<G: 'static>(guard: G) -> Self {
        Self { inner: Some(Box::new(guard)), _not_send: PhantomData }
    }

    /// Combines several scopes; they end in reverse order.
    pub fn combine(scopes: Vec<LoggerScope>) -> Self {
        let mut scopes: Vec<LoggerScope> = scopes.into_iter().filter(|s| s.inner.is_some()).collect();
        match scopes.len() {
            0 => Self::none(),
            1 => scopes.pop().expect("one scope"),
            _ => Self::new(ReverseDrop(scopes)),
        }
    }

    /// Whether the scope does nothing.
    pub fn is_none(&self) -> bool {
        self.inner.is_none()
    }
}

struct ReverseDrop(Vec<LoggerScope>);
impl Drop for ReverseDrop {
    fn drop(&mut self) {
        while let Some(scope) = self.0.pop() {
            drop(scope);
        }
    }
}

impl IDisposable for LoggerScope {
    fn dispose(&mut self) {
        self.inner = None;
    }
}

impl std::fmt::Debug for LoggerScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoggerScope").field("active", &self.inner.is_some()).finish()
    }
}

/// `IExternalScopeProvider`: stores scopes for providers that share one
/// scope stack, which is how `LoggerFactory` avoids pushing every scope
/// into every provider.
pub trait IExternalScopeProvider: Send + Sync {
    /// `ForEachScope`: calls `callback` for each active scope, outermost first.
    fn for_each_scope(&self, callback: &mut dyn FnMut(&(dyn LogState + Send + Sync)));

    /// `Push`: begins a scope, ended when the guard drops.
    fn push(&self, state: ScopeState) -> LoggerScope;
}

/// `ISupportExternalScope`: a provider that reads scopes from the
/// factory's [`IExternalScopeProvider`] instead of tracking its own.
pub trait ISupportExternalScope: Send + Sync {
    /// `SetScopeProvider`
    fn set_scope_provider(&self, scope_provider: Arc<dyn IExternalScopeProvider>);
}

struct ScopeNode {
    state: ScopeState,
    parent: Option<Arc<ScopeNode>>,
}

thread_local! {
    /// The current scope of every live `LoggerExternalScopeProvider`, by id.
    /// Usually zero or one entry, so a vector beats a map.
    static CURRENT: RefCell<Vec<(usize, Arc<ScopeNode>)>> = const { RefCell::new(Vec::new()) };
}

fn current(id: usize) -> Option<Arc<ScopeNode>> {
    CURRENT.with(|c| c.borrow().iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone()))
}

fn set_current(id: usize, node: Option<Arc<ScopeNode>>) {
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let pos = c.iter().position(|(i, _)| *i == id);
        match (pos, node) {
            (Some(p), Some(n)) => c[p].1 = n,
            (Some(p), None) => {
                c.swap_remove(p);
            }
            (None, Some(n)) => c.push((id, n)),
            (None, None) => {}
        }
    });
}

/// `LoggerExternalScopeProvider`: the default scope store, a linked stack
/// of immutable scopes per thread. Pushing a scope is one allocation;
/// enumerating scopes allocates nothing.
pub struct LoggerExternalScopeProvider {
    id: usize,
}

impl LoggerExternalScopeProvider {
    /// `new LoggerExternalScopeProvider()`
    pub fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
        Self { id: NEXT_ID.fetch_add(1, Ordering::Relaxed) }
    }
}

impl Default for LoggerExternalScopeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for LoggerExternalScopeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoggerExternalScopeProvider").field("id", &self.id).finish()
    }
}

struct PoppedOnDrop {
    id: usize,
    parent: Option<Arc<ScopeNode>>,
}

impl Drop for PoppedOnDrop {
    fn drop(&mut self) {
        set_current(self.id, self.parent.take());
    }
}

impl IExternalScopeProvider for LoggerExternalScopeProvider {
    fn for_each_scope(&self, callback: &mut dyn FnMut(&(dyn LogState + Send + Sync))) {
        fn walk(node: &ScopeNode, callback: &mut dyn FnMut(&(dyn LogState + Send + Sync))) {
            if let Some(parent) = &node.parent {
                walk(parent, callback);
            }
            callback(&*node.state);
        }
        if let Some(node) = current(self.id) {
            walk(&node, callback);
        }
    }

    fn push(&self, state: ScopeState) -> LoggerScope {
        let parent = current(self.id);
        set_current(self.id, Some(Arc::new(ScopeNode { state, parent: parent.clone() })));
        LoggerScope::new(PoppedOnDrop { id: self.id, parent })
    }
}

/// Runs a future inside a logger scope: the scope is active during every
/// poll, on whichever thread polls it. This is how scopes flow through
/// `async` code, where .NET relies on `AsyncLocal`.
pub trait LoggerScopeFutureExt: Future + Sized {
    /// Begins `state` on `logger` around each poll of `self`.
    fn with_logger_scope<L>(self, logger: L, state: ScopeState) -> WithLoggerScope<Self, L>
    where
        L: std::ops::Deref,
        L::Target: crate::ILogger,
    {
        WithLoggerScope { future: self, logger, state }
    }
}

impl<F: Future> LoggerScopeFutureExt for F {}

/// The future returned by [`LoggerScopeFutureExt::with_logger_scope`].
pub struct WithLoggerScope<F, L> {
    future: F,
    logger: L,
    state: ScopeState,
}

impl<F: Future, L> Future for WithLoggerScope<F, L>
where
    L: std::ops::Deref,
    L::Target: crate::ILogger,
{
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // SAFETY: `future` is structurally pinned; `logger` and `state` are
        // never moved out of the pinned struct.
        let this = unsafe { self.get_unchecked_mut() };
        let _scope = crate::ILogger::begin_scope(&*this.logger, this.state.clone());
        // SAFETY: see above.
        unsafe { Pin::new_unchecked(&mut this.future) }.poll(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LogProperties;

    fn scopes(p: &dyn IExternalScopeProvider) -> Vec<String> {
        let mut out = Vec::new();
        p.for_each_scope(&mut |s| out.push(s.to_string()));
        out
    }

    fn state(s: &str) -> ScopeState {
        Arc::new(LogProperties::new().with("S", s.to_owned()))
    }

    #[test]
    fn nested_scopes_are_listed_outermost_first_and_pop_in_order() {
        let p = LoggerExternalScopeProvider::new();
        let other = LoggerExternalScopeProvider::new();
        assert!(scopes(&p).is_empty());
        let a = p.push(state("a"));
        {
            let _b = p.push(state("b"));
            assert_eq!(scopes(&p), ["S:a", "S:b"]);
            assert!(scopes(&other).is_empty(), "providers do not share scopes");
        }
        assert_eq!(scopes(&p), ["S:a"]);
        drop(a);
        assert!(scopes(&p).is_empty());
        CURRENT.with(|c| assert!(c.borrow().is_empty(), "no entry left behind"));
    }

    #[test]
    fn scopes_are_per_thread() {
        let p = Arc::new(LoggerExternalScopeProvider::new());
        let _a = p.push(state("a"));
        let p2 = p.clone();
        let seen = std::thread::spawn(move || scopes(&*p2)).join().unwrap();
        assert!(seen.is_empty());
    }

    #[test]
    fn combine_drops_in_reverse_order() {
        let p = LoggerExternalScopeProvider::new();
        let mut a = p.push(state("a"));
        let b = p.push(state("b"));
        let combined = LoggerScope::combine(vec![LoggerScope::none(), b]);
        drop(combined);
        assert_eq!(scopes(&p), ["S:a"]);
        a.dispose();
        assert!(a.is_none());
        assert!(scopes(&p).is_empty());
    }
}
