//! What a `WebApplicationFactory` can start.

use rustnet_aspnetcore::WebApplication;
use rustnet_system::{Exception, Result};
use std::any::Any;
use std::error::Error;
use std::fmt::Display;
use std::future::Future;
use std::process::ExitCode;
use tokio::runtime::{Builder, Runtime};

/// A function that builds and runs a web application, such as `main`.
///
/// It can be `async` or not, take no arguments, and return an
/// [`EntryPointResult`]. An `async` one runs on a multi-threaded Tokio
/// runtime, as under `#[tokio::main]`; others are called outside of a
/// runtime, as `main` is.
///
/// `Marker` tells the kinds of functions apart, and is always inferred.
pub trait EntryPoint<Marker>: Send + Sync + 'static {
    /// Runs the application to its end.
    #[doc(hidden)]
    fn run(&self) -> Result<()>;
}

/// What an [`EntryPoint`] can return: nothing, a `Result` with any error, an
/// `ExitCode`, or a [`WebApplication`] that is yet to run.
pub trait EntryPointResult {
    /// The application to run, if there still is one.
    #[doc(hidden)]
    fn into_application(self) -> Result<Option<WebApplication>>;
}

impl EntryPointResult for () {
    fn into_application(self) -> Result<Option<WebApplication>> {
        Ok(None)
    }
}

impl EntryPointResult for ExitCode {
    fn into_application(self) -> Result<Option<WebApplication>> {
        Ok(None)
    }
}

impl EntryPointResult for WebApplication {
    fn into_application(self) -> Result<Option<WebApplication>> {
        Ok(Some(self))
    }
}

impl<E: Display + 'static> EntryPointResult for std::result::Result<(), E> {
    fn into_application(self) -> Result<Option<WebApplication>> {
        self.map(|()| None).map_err(to_exception)
    }
}

impl<E: Display + 'static> EntryPointResult for std::result::Result<WebApplication, E> {
    fn into_application(self) -> Result<Option<WebApplication>> {
        self.map(Some).map_err(to_exception)
    }
}

impl<F, R> EntryPoint<fn() -> R> for F
where
    F: Fn() -> R + Send + Sync + 'static,
    R: EntryPointResult,
{
    fn run(&self) -> Result<()> {
        match self().into_application()? {
            Some(application) => runtime()?.block_on(application.run_async()),
            None => Ok(()),
        }
    }
}

/// Marks an `async` [`EntryPoint`].
#[doc(hidden)]
pub struct Async<T>(T);

impl<F, T> EntryPoint<Async<T>> for F
where
    F: Fn() -> T + Send + Sync + 'static,
    T: Future<Output: EntryPointResult>,
{
    fn run(&self) -> Result<()> {
        runtime()?.block_on(async {
            match self().await.into_application()? {
                Some(application) => application.run_async().await,
                None => Ok(()),
            }
        })
    }
}

/// A runtime like that of `#[tokio::main]`, but with few threads: a test run
/// may have many applications.
fn runtime() -> Result<Runtime> {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4));
    Ok(Builder::new_multi_thread().worker_threads(threads).enable_all().build()?)
}

/// The exception in `error`, or else one with its message.
fn to_exception<E: Display + 'static>(error: E) -> Exception {
    let any: &dyn Any = &error;
    if let Some(exception) = any.downcast_ref::<Exception>() {
        return exception.clone();
    }
    let boxed = any
        .downcast_ref::<Box<dyn Error>>()
        .and_then(|error| error.downcast_ref::<Exception>())
        .or_else(|| any.downcast_ref::<Box<dyn Error + Send + Sync>>()?.downcast_ref::<Exception>());
    match boxed {
        Some(exception) => exception.clone(),
        // `{:#}` has the causes too, for errors like anyhow's.
        None => Exception::new(format!("{error:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn exceptions_are_kept_whatever_boxes_them() {
        let exception = || Exception::argument("name", "Bad name.");
        let boxed: Box<dyn Error> = exception().into();
        let shared: Box<dyn Error + Send + Sync> = exception().into();
        for converted in [to_exception(exception()), to_exception(boxed), to_exception(shared)] {
            assert!(converted.is(&ExceptionKind::ArgumentException), "{converted:?}");
        }
        assert_eq!(to_exception("no port".to_owned()).message(), "no port");
    }
}
