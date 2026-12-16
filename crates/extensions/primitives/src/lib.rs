//! # rustnet-extensions-primitives
//!
//! `Microsoft.Extensions.Primitives` for Rust: change tokens, the
//! notification mechanism that configuration reloads and
//! `IOptionsMonitor<T>` are built on.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IChangeToken` | [`IChangeToken`] |
//! | `ChangeToken.OnChange(producer, consumer)` | [`ChangeToken::on_change`] |
//! | `CompositeChangeToken` | [`CompositeChangeToken`] |
//! | `CancellationChangeToken` over a `CancellationTokenSource` | [`TriggerChangeToken`] |
//! | `NullChangeToken` | [`NullChangeToken`] |
//! | the `IDisposable` a registration returns | [`CallbackRegistration`] |
//!
//! A change token fires once. To keep listening across changes, register
//! with [`ChangeToken::on_change`], which asks a producer for a fresh token
//! after each change:
//!
//! ```
//! use rustnet_extensions_primitives::*;
//! use std::sync::{Arc, Mutex};
//! use std::sync::atomic::{AtomicUsize, Ordering};
//!
//! // A source that swaps in a new token each time it reloads, the way
//! // `IConfigurationRoot` does.
//! let current = Arc::new(Mutex::new(Arc::new(TriggerChangeToken::new())));
//! let reload = {
//!     let current = current.clone();
//!     move || {
//!         let previous = std::mem::replace(&mut *current.lock().unwrap(), Arc::new(TriggerChangeToken::new()));
//!         previous.trigger();
//!     }
//! };
//!
//! let reloads = Arc::new(AtomicUsize::new(0));
//! let producer = {
//!     let current = current.clone();
//!     move || Some(current.lock().unwrap().clone() as Arc<dyn IChangeToken>)
//! };
//! let counter = reloads.clone();
//! let mut registration = ChangeToken::on_change(producer, move || {
//!     counter.fetch_add(1, Ordering::SeqCst);
//! });
//!
//! reload();
//! reload();
//! assert_eq!(reloads.load(Ordering::SeqCst), 2);
//!
//! use rustnet_system::IDisposable;
//! registration.dispose();
//! reload();
//! assert_eq!(reloads.load(Ordering::SeqCst), 2);
//! ```

mod change_token;
mod composite;
mod registration;
mod trigger;

pub use change_token::{ChangeToken, IChangeToken, NullChangeToken};
pub use composite::CompositeChangeToken;
pub use registration::CallbackRegistration;
pub use trigger::TriggerChangeToken;

/// A callback registered on an [`IChangeToken`]. Tokens fire at most once,
/// so the callback runs at most once.
pub type ChangeCallback = Box<dyn FnOnce() + Send + 'static>;
