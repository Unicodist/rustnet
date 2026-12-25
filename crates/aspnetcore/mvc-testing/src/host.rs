//! Runs an entry point on a thread of its own.

use crate::WebHostBuilder;
use parking_lot::Mutex;
use rustnet_aspnetcore::host_factory::{HostInterceptor, intercept};
use rustnet_aspnetcore::{
    HostingFuture, IHostApplicationLifetime, IHostLifetime, IHostedLifecycleService, IHostedService, IServer,
    ServiceCollectionHostedServiceExtensions, ServiceProvider, ServiceProviderExt, WebApplication,
};
use rustnet_aspnetcore_test_host::{NoopHostLifetime, TestServer, WebHostBuilderExtensions};
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, CancellationTokenRegistration};
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use tokio::runtime::Handle;

/// How long an entry point may take to build its application
/// (`HostFactoryResolver`'s default).
const BUILD_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long an entry point may go on after its application has stopped.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long an entry point may take to react when its application is asked
/// to stop. `run` does at once; one that waits for something else, such as
/// Ctrl+C, never does.
const REACTION_TIMEOUT: Duration = Duration::from_millis(500);

pub(crate) type Entry = Arc<dyn Fn() -> Result<()> + Send + Sync>;

enum Event {
    Built(Box<Built>),
    /// The application has started, on this runtime.
    Started(Option<Handle>),
    Stopping,
    Stopped,
    /// The entry point returned.
    Ended(Result<()>),
}

/// An application that has been built.
struct Built {
    services: ServiceProvider,
    lifetime: Arc<dyn IHostApplicationLifetime>,
    stop: HostingFuture<'static>,
    _registrations: [CancellationTokenRegistration; 2],
}

/// An application that has started.
pub(crate) struct RunningHost {
    pub services: ServiceProvider,
    /// `None` when it runs on Kestrel.
    pub test_server: Option<Arc<TestServer>>,
    /// Where Kestrel listens.
    pub addresses: Vec<String>,
    lifetime: Arc<dyn IHostApplicationLifetime>,
    /// What only stopping needs: nothing else has to lock it.
    stop: Mutex<Stop>,
    _registrations: [CancellationTokenRegistration; 2],
}

struct Stop {
    events: Receiver<Event>,
    /// `StopAsync()` of the application, not started, and where to run it.
    future: HostingFuture<'static>,
    runtime: Option<Handle>,
}

impl RunningHost {
    /// Calls `entry` and waits until its application has started. With
    /// `kestrel`, that listens on this port, else it is on a `TestServer`.
    pub fn start(entry: Entry, web_host: WebHostBuilder, kestrel: Option<u16>) -> Result<Self> {
        let (sender, events) = channel();
        std::thread::Builder::new().name("web application".into()).spawn(move || {
            intercept(interceptor(web_host, kestrel, sender.clone()));
            let result = catch_unwind(AssertUnwindSafe(|| entry())).unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("Box<dyn Any>");
                Err(Exception::new(format!("The entry point panicked: {message}")))
            });
            let _ = sender.send(Event::Ended(result));
        })?;

        let mut built = None;
        let runtime = loop {
            let event = match built {
                None => events.recv_timeout(BUILD_TIMEOUT),
                Some(_) => events.recv().map_err(RecvTimeoutError::from),
            };
            match event {
                Ok(Event::Built(application)) => built = Some(application),
                Ok(Event::Started(runtime)) => break runtime,
                Ok(Event::Stopping | Event::Stopped) => {}
                Ok(Event::Ended(Err(exception))) => return Err(exception),
                Ok(Event::Ended(Ok(()))) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(Exception::invalid_operation(match built {
                        None => {
                            "The entry point exited without ever building a WebApplication. It must build it on the \
                             thread it is called on."
                        }
                        Some(_) => "The entry point exited without running the WebApplication it built.",
                    }));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(Exception::invalid_operation(
                        "Timed out waiting for the entry point to build the WebApplication after 00:05:00.",
                    ));
                }
            }
        };
        let built =
            built.ok_or_else(|| Exception::invalid_operation("The application started before it was built."))?;
        let Built { services, lifetime, stop: future, _registrations } = *built;
        let test_server = if kestrel.is_none() { services.get_service::<TestServer>()? } else { None };
        let addresses = services.get_required_service::<dyn IServer>()?.addresses();
        let stop = Mutex::new(Stop { events, future, runtime });
        Ok(Self { services, test_server, addresses, lifetime, stop, _registrations })
    }

    /// Stops the application and waits for its entry point to return.
    /// Returns what that returned.
    pub fn stop(self) -> Result<()> {
        let Self { services, test_server, lifetime, stop, .. } = self;
        let Stop { events, future, runtime } = stop.into_inner();
        lifetime.stop_application();
        // The application's own references should be the last ones, so that
        // its services are released on its runtime.
        drop((services, test_server, lifetime));
        let mut stopped = false;
        loop {
            match events.recv_timeout(REACTION_TIMEOUT) {
                Ok(Event::Ended(result)) => return result,
                Ok(Event::Stopping) => break,
                Ok(Event::Stopped) => {
                    stopped = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => return stop_host(&events, future, runtime),
            }
        }
        drop(future);
        loop {
            // For as long as the host's `ShutdownTimeout` lets it take.
            let event = if stopped { events.recv_timeout(EXIT_TIMEOUT).ok() } else { events.recv().ok() };
            match event {
                Some(Event::Ended(result)) => return result,
                Some(Event::Stopped) => stopped = true,
                Some(_) => {}
                None => return Ok(()),
            }
        }
    }
}

/// Stops an application whose entry point doesn't. That may go on forever.
fn stop_host(events: &Receiver<Event>, stop: HostingFuture<'static>, runtime: Option<Handle>) -> Result<()> {
    let Some(runtime) = runtime else { return Ok(()) };
    let (sender, stopped) = channel();
    runtime.spawn(async move { sender.send(stop.await) });
    // Nothing comes if the runtime is gone.
    let result = stopped.recv().unwrap_or(Ok(()));
    while let Ok(event) = events.recv_timeout(REACTION_TIMEOUT) {
        if let Event::Ended(ended) = event {
            return ended.and(result);
        }
    }
    result
}

/// Tells when the host begins to stop.
struct StopWatcher(Sender<Event>);

impl IHostedService for StopWatcher {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn as_lifecycle_service(self: Arc<Self>) -> Option<Arc<dyn IHostedLifecycleService>> {
        Some(self)
    }
}

impl IHostedLifecycleService for StopWatcher {
    fn stopping_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        let _ = self.0.send(Event::Stopping);
        Box::pin(std::future::ready(Ok(())))
    }
}

fn interceptor(web_host: WebHostBuilder, kestrel: Option<u16>, sender: Sender<Event>) -> HostInterceptor {
    let stopping = sender.clone();
    HostInterceptor {
        args: web_host.args(),
        building: Box::new(move |builder| {
            web_host.apply(builder)?;
            // Last, so that nothing replaces it.
            builder.services.add_hosted_service_factory(move |_| Ok(Arc::new(StopWatcher(stopping.clone()))));
            let web_host = builder.web_host();
            match kestrel {
                None => web_host.use_test_server(),
                Some(port) => web_host
                    .configure_kestrel(move |options| {
                        options.listen(Ipv4Addr::LOCALHOST, port);
                    })
                    .configure_services(|services| {
                        // Ctrl+C is for the test runner.
                        services.add_singleton_factory::<dyn IHostLifetime, _>(|_| Ok(Arc::new(NoopHostLifetime)));
                    }),
            };
            Ok(())
        }),
        built: Box::new(move |application: &WebApplication| {
            let lifetime = application.lifetime().clone();
            let (started, stopped) = (sender.clone(), sender.clone());
            let registrations = [
                lifetime
                    .application_started()
                    .register(move || drop(started.send(Event::Started(Handle::try_current().ok())))),
                lifetime.application_stopped().register(move || drop(stopped.send(Event::Stopped))),
            ];
            let services = application.services().clone();
            let stop = application.stop_async();
            let built = Built { services, lifetime, stop, _registrations: registrations };
            let _ = sender.send(Event::Built(Box::new(built)));
        }),
    }
}
