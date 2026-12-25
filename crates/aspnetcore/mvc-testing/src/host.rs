//! Runs an entry point on a thread of its own.

use crate::WebHostBuilder;
use parking_lot::Mutex;
use rustnet_aspnetcore::host_factory::{HostInterceptor, intercept};
use rustnet_aspnetcore::{IHostApplicationLifetime, IServer, ServiceProvider, ServiceProviderExt, WebApplication};
use rustnet_aspnetcore_test_host::{TestServer, WebHostBuilderExtensions};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationTokenRegistration;
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// How long an entry point may take to build its application
/// (`HostFactoryResolver`'s default).
const BUILD_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long an entry point may go on after its application has stopped.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) type Entry = Arc<dyn Fn() -> Result<()> + Send + Sync>;

enum Event {
    Built(Box<Built>),
    Started,
    Stopped,
    /// The entry point returned.
    Ended(Result<()>),
}

/// An application that has been built.
struct Built {
    services: ServiceProvider,
    lifetime: Arc<dyn IHostApplicationLifetime>,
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
    events: Mutex<Receiver<Event>>,
    _registrations: [CancellationTokenRegistration; 2],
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
        loop {
            let event = match built {
                None => events.recv_timeout(BUILD_TIMEOUT),
                Some(_) => events.recv().map_err(RecvTimeoutError::from),
            };
            match event {
                Ok(Event::Built(application)) => built = Some(application),
                Ok(Event::Started) => break,
                Ok(Event::Stopped) => {}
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
        }
        let built =
            built.ok_or_else(|| Exception::invalid_operation("The application started before it was built."))?;
        let Built { services, lifetime, _registrations } = *built;
        let test_server = if kestrel.is_none() { services.get_service::<TestServer>()? } else { None };
        let addresses = services.get_required_service::<dyn IServer>()?.addresses();
        Ok(Self { services, test_server, addresses, lifetime, events: Mutex::new(events), _registrations })
    }

    /// Stops the application and waits for its entry point to return.
    /// Returns what that returned.
    pub fn stop(self) -> Result<()> {
        let Self { services, test_server, lifetime, events, .. } = self;
        lifetime.stop_application();
        // The application's own references should be the last ones, so that
        // its services are released on its runtime.
        drop((services, test_server, lifetime));
        let events = events.into_inner();
        // For as long as the host's `ShutdownTimeout` lets it take.
        let mut event = events.recv().ok();
        while let Some(received) = event {
            event = match received {
                Event::Ended(result) => return result,
                Event::Stopped => events.recv_timeout(EXIT_TIMEOUT).ok(),
                _ => events.recv().ok(),
            };
        }
        Ok(())
    }
}

fn interceptor(web_host: WebHostBuilder, kestrel: Option<u16>, sender: Sender<Event>) -> HostInterceptor {
    HostInterceptor {
        args: web_host.args(),
        building: Box::new(move |builder| {
            web_host.apply(builder)?;
            // Last, so that nothing replaces it.
            let web_host = builder.web_host();
            match kestrel {
                None => web_host.use_test_server(),
                Some(port) => web_host.configure_kestrel(move |options| {
                    options.listen(Ipv4Addr::LOCALHOST, port);
                }),
            };
            Ok(())
        }),
        built: Box::new(move |application: &WebApplication| {
            let lifetime = application.lifetime().clone();
            let (started, stopped) = (sender.clone(), sender.clone());
            let registrations = [
                lifetime.application_started().register(move || drop(started.send(Event::Started))),
                lifetime.application_stopped().register(move || drop(stopped.send(Event::Stopped))),
            ];
            let services = application.services().clone();
            let _ = sender.send(Event::Built(Box::new(Built { services, lifetime, _registrations: registrations })));
        }),
    }
}
