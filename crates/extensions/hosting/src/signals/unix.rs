//! SIGINT, SIGTERM and SIGQUIT handlers that can be removed again, like
//! .NET's `PosixSignalRegistration`. `tokio::signal` cannot do this: its
//! handler stays installed for the life of the process, so the signals never
//! get their default effect back.
//!
//! The handler writes a byte to the socket of every active [`Slot`]. Slots
//! are never freed, only reused, so the handler can walk them without a lock
//! at any time, including while a registration is being dropped.

use std::ffi::{c_int, c_void};
use std::io::{self, Read};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::pin::Pin;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, ReadBuf};

const SIGNALS: [c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGQUIT];

/// The notification channel of one registration.
struct Slot {
    /// Whether the handler writes to it.
    active: AtomicBool,
    /// Whether a [`Lease`] exists.
    claimed: AtomicBool,
    writer: UnixStream,
    reader: UnixStream,
    next: Option<&'static Slot>,
}

/// The first of the linked slots. Only grows, under the [`STATE`] lock.
static SLOTS: AtomicPtr<Slot> = AtomicPtr::new(ptr::null_mut());

/// What the handler needs to call the handler that was there before it.
struct Chained {
    handler: libc::sighandler_t,
    takes_info: bool,
}

/// For each of [`SIGNALS`], the handler to pass the signal on to (null for
/// the default action and for ignored signals).
static CHAINED: [AtomicPtr<Chained>; 3] = [const { AtomicPtr::new(ptr::null_mut()) }; 3];

struct State {
    registrations: usize,
    /// For each of [`SIGNALS`] whose handler chain has ours in it, the
    /// action that ours replaced.
    replaced: [Option<libc::sigaction>; 3],
}

static STATE: Mutex<State> = Mutex::new(State { registrations: 0, replaced: [None; 3] });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn slots() -> impl Iterator<Item = &'static Slot> {
    // SAFETY: SLOTS is null or points to a leaked, never mutated Slot.
    std::iter::successors(unsafe { SLOTS.load(Ordering::Acquire).as_ref() }, |slot| slot.next)
}

/// The signal handler. Only does what is async-signal-safe: atomics,
/// `send`, and calling the previous handler.
extern "C" fn on_signal(signal: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    let errno = errno::errno();
    for slot in slots().filter(|slot| slot.active.load(Ordering::Acquire)) {
        // A full buffer means that a signal is already pending, so the
        // result does not matter.
        // SAFETY: the slot keeps its socket open forever, and the buffer is
        // one readable byte.
        unsafe { libc::send(slot.writer.as_raw_fd(), [1u8].as_ptr().cast(), 1, libc::MSG_DONTWAIT) };
    }
    if let Some(index) = SIGNALS.iter().position(|s| *s == signal) {
        // SAFETY: null or a leaked, never mutated Chained, whose handler was
        // installed for this signal with the signature `takes_info` tells.
        unsafe {
            if let Some(chained) = CHAINED[index].load(Ordering::Acquire).as_ref() {
                if chained.takes_info {
                    let handler: extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) =
                        std::mem::transmute(chained.handler);
                    handler(signal, info, context);
                } else {
                    let handler: extern "C" fn(c_int) = std::mem::transmute(chained.handler);
                    handler(signal);
                }
            }
        }
    }
    errno::set_errno(errno);
}

fn our_handler() -> libc::sighandler_t {
    on_signal as extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) as libc::sighandler_t
}

/// `sigaction(2)`: sets the action if there is a new one, and returns the
/// one before.
fn sigaction(signal: c_int, new: Option<&libc::sigaction>) -> io::Result<libc::sigaction> {
    let mut old = MaybeUninit::uninit();
    // SAFETY: both pointers are valid (or null, for `new`), and a new action
    // is either `on_signal` or one that sigaction returned before.
    unsafe {
        if libc::sigaction(signal, new.map_or(ptr::null(), ptr::from_ref), old.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(old.assume_init())
    }
}

fn is_default_or_ignored(action: &libc::sigaction) -> bool {
    action.sa_sigaction == libc::SIG_DFL || action.sa_sigaction == libc::SIG_IGN
}

/// Makes `on_signal` pass the signal on to `action`.
fn chain_to(index: usize, action: &libc::sigaction) {
    if is_default_or_ignored(action) {
        CHAINED[index].store(ptr::null_mut(), Ordering::Release);
        return;
    }
    let new = Chained { handler: action.sa_sigaction, takes_info: action.sa_flags & libc::SA_SIGINFO != 0 };
    // SAFETY: null or a leaked, never mutated Chained.
    let current = unsafe { CHAINED[index].load(Ordering::Acquire).as_ref() };
    // The handler may be reading the current one, so it is never freed. It is
    // kept when it would not change, so starting hosts again and again does
    // not leak more.
    if current.is_none_or(|c| c.handler != new.handler || c.takes_info != new.takes_info) {
        CHAINED[index].store(Box::into_raw(Box::new(new)), Ordering::Release);
    }
}

impl State {
    /// Installs the handler for the signals that do not have it.
    fn install(&mut self) -> io::Result<()> {
        for (index, signal) in SIGNALS.into_iter().enumerate() {
            let current = sigaction(signal, None)?;
            // Still in place, or called by a handler that was installed over
            // it (see `uninstall`). A default action calls nothing, so then
            // someone has reset the signal since.
            if self.replaced[index].is_some() && !is_default_or_ignored(&current) {
                continue;
            }
            chain_to(index, &current);
            // SAFETY: sigaction is a plain C struct, for which zero is valid.
            let mut ours: libc::sigaction = unsafe { std::mem::zeroed() };
            ours.sa_sigaction = our_handler();
            ours.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART | libc::SA_ONSTACK;
            // SAFETY: a valid pointer to the mask to initialize.
            unsafe { libc::sigemptyset(&mut ours.sa_mask) };
            let replaced = sigaction(signal, Some(&ours))?;
            chain_to(index, &replaced); // in case it changed in between
            self.replaced[index] = Some(replaced);
        }
        Ok(())
    }

    /// Puts back the actions that the handler replaced.
    fn uninstall(&mut self) {
        for (index, signal) in SIGNALS.into_iter().enumerate() {
            let Some(replaced) = &self.replaced[index] else { continue };
            // A handler installed over ours (by `tokio::signal`, say) calls
            // ours in turn. It must stay, and ours with it: without active
            // slots, ours only passes the signal on.
            if sigaction(signal, None).is_ok_and(|current| current.sa_sigaction == our_handler())
                && sigaction(signal, Some(replaced)).is_ok()
            {
                self.replaced[index] = None;
            }
        }
    }
}

/// Keeps a slot from being reused. Held by the registration and by its
/// receiver, whose task can outlive the registration for a moment and must
/// not read the signals of the slot's next owner.
struct Lease(&'static Slot);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.claimed.store(false, Ordering::Release);
    }
}

/// Claims a free slot, or adds one. Call with the [`STATE`] lock held.
fn claim_slot() -> io::Result<Lease> {
    if let Some(slot) = slots().find(|slot| !slot.claimed.load(Ordering::Acquire)) {
        // Drop signals meant for the previous owner.
        while matches!((&slot.reader).read(&mut [0; 64]), Ok(n) if n > 0) {}
        slot.claimed.store(true, Ordering::Release);
        return Ok(Lease(slot));
    }
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let (active, claimed) = (AtomicBool::new(false), AtomicBool::new(true));
    let slot = Box::leak(Box::new(Slot { active, claimed, writer, reader, next: slots().next() }));
    SLOTS.store(slot, Ordering::Release);
    Ok(Lease(slot))
}

pub(crate) struct Registration {
    lease: Arc<Lease>,
}

impl Registration {
    pub(crate) fn new() -> io::Result<Self> {
        let mut state = state();
        let lease = Arc::new(claim_slot()?);
        // Active before the handler is in place, so no signal is swallowed.
        lease.0.active.store(true, Ordering::Release);
        if let Err(e) = state.install() {
            lease.0.active.store(false, Ordering::Release);
            if state.registrations == 0 {
                state.uninstall();
            }
            return Err(e);
        }
        state.registrations += 1;
        Ok(Self { lease })
    }

    pub(crate) fn source(&self) -> io::Result<Source> {
        Ok(Source { reader: self.lease.0.reader.try_clone()?, lease: self.lease.clone() })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut state = state();
        state.registrations -= 1;
        if state.registrations == 0 {
            state.uninstall();
        }
        self.lease.0.active.store(false, Ordering::Release);
    }
}

pub(crate) struct Source {
    reader: UnixStream,
    lease: Arc<Lease>,
}

impl Source {
    pub(crate) fn listen(self) -> io::Result<Receiver> {
        Ok(Receiver { reader: tokio::net::UnixStream::from_std(self.reader)?, _lease: self.lease })
    }
}

pub(crate) struct Receiver {
    reader: tokio::net::UnixStream,
    _lease: Arc<Lease>,
}

impl Receiver {
    /// Whether signals arrived; if not, wakes the task when one does.
    pub(crate) fn poll_signal(&mut self, cx: &mut Context<'_>) -> bool {
        let mut buffer = [0; 64];
        let mut buffer = ReadBuf::new(&mut buffer);
        matches!(Pin::new(&mut self.reader).poll_read(cx, &mut buffer), Poll::Ready(Ok(())) if !buffer.filled().is_empty())
    }
}
