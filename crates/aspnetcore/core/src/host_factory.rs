//! `HostFactoryResolver`: lets `WebApplicationFactory` change the
//! application that an entry point builds, and get hold of it.

use crate::{WebApplication, WebApplicationBuilder};
use rustnet_system::Result;
use std::cell::RefCell;

type Building = Box<dyn FnOnce(&mut WebApplicationBuilder) -> Result<()>>;

/// What to do with the next application built on this thread.
pub struct HostInterceptor {
    /// Added to the arguments of its builder.
    pub args: Vec<String>,
    /// Called when the application calls `build`.
    pub building: Building,
    /// Called with the application, before it has endpoints.
    pub built: Box<dyn FnOnce(&WebApplication)>,
}

thread_local! {
    static INTERCEPTOR: RefCell<Option<HostInterceptor>> = const { RefCell::new(None) };
}

/// Intercepts the next application built on this thread.
pub fn intercept(interceptor: HostInterceptor) {
    INTERCEPTOR.set(Some(interceptor));
}

pub(crate) fn take() -> Option<HostInterceptor> {
    INTERCEPTOR.take()
}

/// The arguments for a builder that was given `args`.
pub(crate) fn arguments(mut args: Vec<String>) -> Vec<String> {
    INTERCEPTOR.with_borrow(|interceptor| {
        if let Some(interceptor) = interceptor {
            // The process is the test runner: its arguments (`--exact`, a
            // test's name) are not for the application.
            if args == process_arguments() {
                args.clear();
            }
            args.extend_from_slice(&interceptor.args);
        }
    });
    args
}

fn process_arguments() -> Vec<String> {
    std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect()
}
