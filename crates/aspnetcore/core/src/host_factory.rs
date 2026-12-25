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
            if is_command_line(&args) {
                args.clear();
            }
            if ends_in_a_switch(&args) {
                // It has no value and is ignored, but must not take ours.
                args.pop();
            }
            args.extend_from_slice(&interceptor.args);
        }
    });
    args
}

/// Whether these are the process's arguments, with or without its name.
fn is_command_line(args: &[String]) -> bool {
    let process: Vec<String> = std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()).collect();
    args == process || args == process.get(1..).unwrap_or_default()
}

/// Whether the command line configuration would take one more argument as
/// the value of the last one.
fn ends_in_a_switch(args: &[String]) -> bool {
    let mut switch = false;
    for arg in args {
        switch = !switch && (arg.starts_with("--") || arg.starts_with('/')) && !arg.contains('=');
    }
    switch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_takes_the_next_argument_unless_it_has_a_value() {
        let check = |args: &[&str]| ends_in_a_switch(&args.iter().map(ToString::to_string).collect::<Vec<_>>());
        for args in [&["--verbose"][..], &["/verbose"], &["run", "--a", "--b", "--c"], &["--a=1", "--b"]] {
            assert!(check(args), "{args:?}");
        }
        for args in [&[][..], &["run"], &["-v"], &["--a", "1"], &["--a", "--b"], &["--a=1"], &["/a=1"]] {
            assert!(!check(args), "{args:?}");
        }
    }
}
