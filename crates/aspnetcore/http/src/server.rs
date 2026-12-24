//! `IServer`: what hosts an application.

use crate::{HostingApplication, HttpTask};
use rustnet_threading::CancellationToken;
use std::sync::Arc;

/// `IServer`: accepts requests and runs an application for each. Kestrel is
/// one; a test server that needs no network can be another.
pub trait IServer: Send + Sync {
    /// `StartAsync(application, cancellationToken)`: starts listening on
    /// `urls` (when the server uses addresses), and completes once requests
    /// can arrive.
    fn start_async(
        self: Arc<Self>,
        application: Arc<HostingApplication>,
        urls: Vec<String>,
        cancellation_token: CancellationToken,
    ) -> HttpTask;

    /// `StopAsync(cancellationToken)`: stops accepting requests and waits
    /// for the ones in progress, until `cancellation_token` is canceled.
    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HttpTask;

    /// `Features.Get<IServerAddressesFeature>().Addresses`: where the server
    /// listens, with the actual ports once it has started.
    fn addresses(&self) -> Vec<String>;
}
