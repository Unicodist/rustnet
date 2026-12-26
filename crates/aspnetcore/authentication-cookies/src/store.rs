//! `ITicketStore`

use rustnet_aspnetcore_authentication::{AuthenticationFuture, AuthenticationTicket};
use rustnet_aspnetcore_http::HttpContext;

/// `ITicketStore`: keeps who signed in on the server, so that the cookie only
/// holds a key. That keeps the cookie small, and makes it possible to sign a
/// user out everywhere by removing their tickets. Set
/// [`session_store`](crate::CookieAuthenticationOptions::session_store).
///
/// The key must be impossible to guess, such as a random `Guid`. To write a
/// ticket to a database, use
/// [`TicketSerializer`](rustnet_aspnetcore_authentication::TicketSerializer).
///
/// `context` is the request that needs the ticket. A method must not
/// authenticate it, or sign it in or out.
///
/// ```
/// use rustnet_aspnetcore_authentication::{AuthenticationFuture, AuthenticationTicket};
/// use rustnet_aspnetcore_authentication_cookies::ITicketStore;
/// use rustnet_aspnetcore_http::HttpContext;
/// use rustnet_system::Guid;
/// use std::collections::HashMap;
/// use std::sync::Mutex;
///
/// #[derive(Default)]
/// struct MemoryTicketStore(Mutex<HashMap<String, AuthenticationTicket>>);
///
/// impl ITicketStore for MemoryTicketStore {
///     fn store_async<'a>(
///         &'a self,
///         _: &'a HttpContext,
///         ticket: AuthenticationTicket,
///     ) -> AuthenticationFuture<'a, String> {
///         Box::pin(async move {
///             let key = Guid::new_guid().to_string();
///             self.0.lock().unwrap().insert(key.clone(), ticket);
///             Ok(key)
///         })
///     }
///
///     fn renew_async<'a>(
///         &'a self,
///         _: &'a HttpContext,
///         key: &'a str,
///         ticket: AuthenticationTicket,
///     ) -> AuthenticationFuture<'a, ()> {
///         Box::pin(async move {
///             // Not `insert`: the user may have been signed out meanwhile.
///             if let Some(stored) = self.0.lock().unwrap().get_mut(key) {
///                 *stored = ticket;
///             }
///             Ok(())
///         })
///     }
///
///     fn retrieve_async<'a>(
///         &'a self,
///         _: &'a HttpContext,
///         key: &'a str,
///     ) -> AuthenticationFuture<'a, Option<AuthenticationTicket>> {
///         Box::pin(async move { Ok(self.0.lock().unwrap().get(key).cloned()) })
///     }
///
///     fn remove_async<'a>(&'a self, _: &'a HttpContext, key: &'a str) -> AuthenticationFuture<'a, ()> {
///         Box::pin(async move {
///             self.0.lock().unwrap().remove(key);
///             Ok(())
///         })
///     }
/// }
/// ```
///
/// Tickets of users who don't come back stay in the store. Remove them some
/// time after their `expires_utc`.
pub trait ITicketStore: Send + Sync {
    /// `StoreAsync(ticket, httpContext, cancellationToken)`: keeps a ticket
    /// and returns its key.
    fn store_async<'a>(
        &'a self,
        context: &'a HttpContext,
        ticket: AuthenticationTicket,
    ) -> AuthenticationFuture<'a, String>;

    /// `RenewAsync(key, ticket, httpContext, cancellationToken)`: replaces
    /// the ticket. Must do nothing if there is none, or a user who was signed
    /// out while one of their requests ran would be signed in again.
    fn renew_async<'a>(
        &'a self,
        context: &'a HttpContext,
        key: &'a str,
        ticket: AuthenticationTicket,
    ) -> AuthenticationFuture<'a, ()>;

    /// `RetrieveAsync(key, httpContext, cancellationToken)`: `None` if there
    /// is no such ticket.
    fn retrieve_async<'a>(
        &'a self,
        context: &'a HttpContext,
        key: &'a str,
    ) -> AuthenticationFuture<'a, Option<AuthenticationTicket>>;

    /// `RemoveAsync(key, httpContext, cancellationToken)`
    fn remove_async<'a>(&'a self, context: &'a HttpContext, key: &'a str) -> AuthenticationFuture<'a, ()>;
}
