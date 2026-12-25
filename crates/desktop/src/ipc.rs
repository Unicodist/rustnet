//! The functions that pages can call: `rustnet.invoke` in JavaScript.

use crate::BrowserWindow;
use parking_lot::RwLock;
use rustnet_extensions_hosting::{IServiceProvider, IServiceScope, IServiceScopeFactory, ServiceProviderExt};
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_text_json::{JsonSerializer, JsonSerializerOptions};
use rustnet_threading::CancellationToken;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

/// A call from a page, the first argument of every handler: which window it
/// came from, and the services to answer it with.
pub struct IpcInvokeEvent {
    window: BrowserWindow,
    scopes: Arc<dyn IServiceScopeFactory>,
    scope: OnceLock<Box<dyn IServiceScope>>,
}

impl IpcInvokeEvent {
    pub(crate) fn new(window: BrowserWindow, scopes: Arc<dyn IServiceScopeFactory>) -> Self {
        Self { window, scopes, scope: OnceLock::new() }
    }

    /// The window whose page made the call.
    pub fn window(&self) -> &BrowserWindow {
        &self.window
    }

    /// The call's own service scope, created on first use. Scoped services
    /// live until the handler is done with the event.
    pub fn services(&self) -> Result<&dyn IServiceProvider> {
        if self.scope.get().is_none() {
            let scope = self.scopes.create_scope()?;
            let _ = self.scope.set(scope);
        }
        Ok(self.scope.get().expect("it was just set").service_provider())
    }

    /// `GetRequiredService<T>()` from [`services`](Self::services).
    pub fn get_required_service<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.services()?.get_required_service::<T>()
    }

    /// Canceled when the window closes. The handler keeps running, so pass
    /// this to work that isn't worth finishing.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.window.closed()
    }
}

impl fmt::Debug for IpcInvokeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IpcInvokeEvent").field("window", &self.window).finish_non_exhaustive()
    }
}

/// What a handler answers, encoded.
pub(crate) type Reply = Result<Vec<u8>>;
type ReplyFuture = Pin<Box<dyn Future<Output = Reply> + Send>>;
type Handler = dyn Fn(IpcInvokeEvent, Vec<u8>) -> ReplyFuture + Send + Sync;

#[derive(Clone)]
pub(crate) struct Registration {
    pub handler: Arc<Handler>,
    pub binary: bool,
}

/// The handlers by channel. Pages can call these and nothing else.
pub(crate) struct IpcHandlers {
    json: Arc<JsonSerializerOptions>,
    handlers: RwLock<HashMap<String, Registration>>,
}

impl IpcHandlers {
    pub fn new(json: JsonSerializerOptions) -> Self {
        Self { json: Arc::new(json), handlers: RwLock::default() }
    }

    pub fn get(&self, channel: &str) -> Option<Registration> {
        self.handlers.read().get(channel).cloned()
    }

    pub fn add_json<T, R, F, Fut>(&self, channel: String, handler: F) -> Result<()>
    where
        T: DeserializeOwned + Send + 'static,
        R: Serialize + Send + 'static,
        F: Fn(IpcInvokeEvent, T) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R>> + Send + 'static,
    {
        let json = self.json.clone();
        let handler = Arc::new(handler);
        self.add(channel, false, move |event, body| {
            let (json, handler) = (json.clone(), handler.clone());
            Box::pin(async move {
                let arguments =
                    JsonSerializer::deserialize_utf8_bytes_with_options::<T>(&body, &json).map_err(|e| {
                        Exception::argument(
                            "arguments",
                            format!("The arguments don't fit the handler: {}", e.message()),
                        )
                        .with_inner(e)
                    })?;
                drop(body);
                let result = handler(event, arguments).await?;
                JsonSerializer::serialize_to_utf8_bytes_with_options(&result, &json)
            })
        })
    }

    pub fn add_bytes<F, Fut>(&self, channel: String, handler: F) -> Result<()>
    where
        F: Fn(IpcInvokeEvent, Vec<u8>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<u8>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(channel, true, move |event, body| {
            let handler = handler.clone();
            Box::pin(async move { handler(event, body).await })
        })
    }

    fn add(
        &self,
        channel: String,
        binary: bool,
        handler: impl Fn(IpcInvokeEvent, Vec<u8>) -> ReplyFuture + Send + Sync + 'static,
    ) -> Result<()> {
        if channel.is_empty() {
            return Err(Exception::argument("channel", "The channel must have a name."));
        }
        match self.handlers.write().entry(channel) {
            Entry::Occupied(entry) => {
                Err(Exception::invalid_operation(format!("The channel '{}' already has a handler.", entry.key())))
            }
            Entry::Vacant(entry) => {
                entry.insert(Registration { handler: Arc::new(handler), binary });
                Ok(())
            }
        }
    }

    pub fn remove(&self, channel: &str) -> bool {
        self.handlers.write().remove(channel).is_some()
    }
}

/// The kind of failure for a page: its .NET name and message, never the
/// inner exceptions.
pub(crate) fn error_body(exception: &Exception) -> Vec<u8> {
    #[derive(Serialize)]
    struct Error<'a> {
        r#type: &'a str,
        message: String,
    }
    let error = Error { r#type: exception.kind().full_name(), message: exception.message() };
    JsonSerializer::serialize_to_utf8_bytes(&error).unwrap_or_else(|_| b"{}".to_vec())
}

pub(crate) fn is_cancellation(exception: &Exception) -> bool {
    exception.is(&ExceptionKind::OperationCanceledException)
}
