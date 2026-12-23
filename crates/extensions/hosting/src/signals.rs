//! The process signals that request a shutdown. Each platform has:
//!
//! - `Registration`: keeps the operating system handlers in place until it
//!   is dropped, which gives the signals their previous effect back.
//! - `Source`: made by a registration, and turned into a `Receiver` on the
//!   Tokio runtime that will poll it.
//! - `Receiver`: polls for signals.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{Receiver, Registration};
#[cfg(not(any(unix, windows)))]
pub(crate) use unsupported::{Receiver, Registration};
#[cfg(windows)]
pub(crate) use windows::{Receiver, Registration};

#[cfg(windows)]
mod windows {
    use std::io;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::task::{Context, Poll};
    use tokio::signal::windows::{CtrlBreak, CtrlC, CtrlShutdown, ctrl_break, ctrl_c, ctrl_shutdown};

    /// Ctrl+C, Ctrl+Break and system shutdown.
    struct Events {
        c: CtrlC,
        brk: CtrlBreak,
        shutdown: CtrlShutdown,
    }

    /// Tokio's console handler passes an event on to the default handler when
    /// nothing receives it. So the receivers are shared, for the registration
    /// to drop them at once: the task that polls them may end much later.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Option<Events>>>);

    impl Shared {
        fn lock(&self) -> MutexGuard<'_, Option<Events>> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    pub(crate) struct Registration(Shared);

    impl Registration {
        pub(crate) fn new() -> io::Result<Self> {
            Ok(Self(Shared::default()))
        }

        pub(crate) fn source(&self) -> io::Result<Source> {
            Ok(Source(self.0.clone()))
        }
    }

    impl Drop for Registration {
        fn drop(&mut self) {
            *self.0.lock() = None;
        }
    }

    pub(crate) struct Source(Shared);

    impl Source {
        pub(crate) fn listen(self) -> io::Result<Receiver> {
            *self.0.lock() = Some(Events { c: ctrl_c()?, brk: ctrl_break()?, shutdown: ctrl_shutdown()? });
            Ok(Receiver(self.0))
        }
    }

    pub(crate) struct Receiver(Shared);

    impl Receiver {
        /// Whether a signal arrived; if not, wakes the task when one does.
        pub(crate) fn poll_signal(&mut self, cx: &mut Context<'_>) -> bool {
            let mut events = self.0.lock();
            let Some(events) = events.as_mut() else { return false };
            matches!(events.c.poll_recv(cx), Poll::Ready(Some(())))
                || matches!(events.brk.poll_recv(cx), Poll::Ready(Some(())))
                || matches!(events.shutdown.poll_recv(cx), Poll::Ready(Some(())))
        }
    }
}

/// No console signals on this platform: nothing to listen for.
#[cfg(not(any(unix, windows)))]
mod unsupported {
    use std::io;
    use std::task::Context;

    pub(crate) struct Registration;

    impl Registration {
        pub(crate) fn new() -> io::Result<Self> {
            Ok(Self)
        }

        pub(crate) fn source(&self) -> io::Result<Source> {
            Ok(Source)
        }
    }

    pub(crate) struct Source;

    impl Source {
        pub(crate) fn listen(self) -> io::Result<Receiver> {
            Ok(Receiver)
        }
    }

    pub(crate) struct Receiver;

    impl Receiver {
        pub(crate) fn poll_signal(&mut self, _cx: &mut Context<'_>) -> bool {
            false
        }
    }
}
