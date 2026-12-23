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

/// An action that ours replaced, in the form the handler needs.
struct Chained {
    handler: libc::sighandler_t,
    takes_info: bool,
}

/// How many times our handler can be in the chain of one signal.
///
/// When someone installs a handler over ours, ours cannot be removed: theirs
/// may call it. Nor can it be told whether theirs does, so the next host
/// cannot count on it, and installing the same function again could make the
/// two call each other forever. Instead it installs the next layer, a function
/// of its own that only calls what was there before it.
const LAYERS: usize = 8;

type Handler = extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void);

/// The handler of each layer. A static, so that each has one address.
static HANDLERS: [Handler; LAYERS] = [
    on_signal::<0>,
    on_signal::<1>,
    on_signal::<2>,
    on_signal::<3>,
    on_signal::<4>,
    on_signal::<5>,
    on_signal::<6>,
    on_signal::<7>,
];

fn address(layer: usize) -> libc::sighandler_t {
    HANDLERS[layer] as libc::sighandler_t
}

/// For each layer and each of [`SIGNALS`], the action to pass the signal on
/// to (null for the default action).
static CHAINED: [[AtomicPtr<Chained>; SIGNALS.len()]; LAYERS] =
    [const { [const { AtomicPtr::new(ptr::null_mut()) }; SIGNALS.len()] }; LAYERS];

struct State {
    registrations: usize,
    /// For each layer and each of [`SIGNALS`] that the layer's handler is
    /// installed for, the action it replaced.
    replaced: [[Option<libc::sigaction>; SIGNALS.len()]; LAYERS],
}

static STATE: Mutex<State> = Mutex::new(State { registrations: 0, replaced: [[None; SIGNALS.len()]; LAYERS] });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn slots() -> impl Iterator<Item = &'static Slot> {
    // SAFETY: SLOTS is null or points to a leaked, never mutated Slot.
    std::iter::successors(unsafe { SLOTS.load(Ordering::Acquire).as_ref() }, |slot| slot.next)
}

/// The signal handler. Only does what is async-signal-safe: atomics, `send`,
/// `sigaction`, `raise`, and calling the previous handler.
extern "C" fn on_signal<const LAYER: usize>(signal: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    let errno = errno::errno();
    let mut handled = false;
    for slot in slots().filter(|slot| slot.active.load(Ordering::Acquire)) {
        handled = true;
        // A full buffer means that a signal is already pending, so the
        // result does not matter.
        // SAFETY: the slot keeps its socket open forever, and the buffer is
        // one readable byte.
        unsafe { libc::send(slot.writer.as_raw_fd(), [1u8].as_ptr().cast(), 1, libc::MSG_DONTWAIT) };
    }
    if let Some(index) = SIGNALS.iter().position(|s| *s == signal) {
        // SAFETY: null or a leaked, never mutated Chained.
        match unsafe { CHAINED[LAYER][index].load(Ordering::Acquire).as_ref() } {
            Some(chained) if chained.handler == libc::SIG_IGN => {}
            // SAFETY: the handler was installed for this signal, with the
            // signature that `takes_info` tells.
            Some(chained) if chained.takes_info => unsafe {
                std::mem::transmute::<libc::sighandler_t, Handler>(chained.handler)(signal, info, context);
            },
            // SAFETY: as above.
            Some(chained) => unsafe {
                std::mem::transmute::<libc::sighandler_t, extern "C" fn(c_int)>(chained.handler)(signal);
            },
            None if handled => {}
            None => default_action(signal, address(LAYER)),
        }
    }
    errno::set_errno(errno);
}

/// Without a host, and with nothing to pass the signal on to: takes the
/// default action, unless `ours` was called by a handler that is installed
/// over it and has handled the signal. This happens when that handler is
/// removed after the last host, which puts ours back.
fn default_action(signal: c_int, ours: libc::sighandler_t) {
    if sigaction(signal, None).is_ok_and(|current| current.sa_sigaction == ours)
        && sigaction(signal, Some(&action(libc::SIG_DFL, 0))).is_ok()
    {
        // SAFETY: plain call. The signal is blocked until the handler
        // returns, and is delivered then.
        unsafe { libc::raise(signal) };
    }
}

fn action(handler: libc::sighandler_t, flags: c_int) -> libc::sigaction {
    // SAFETY: sigaction is a plain C struct, for which zero is valid.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler;
    action.sa_flags = flags;
    // SAFETY: a valid pointer to the mask to initialize.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    action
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

/// Makes the handler of `layer` pass the signal on to `action`.
fn chain_to(layer: usize, index: usize, action: &libc::sigaction) {
    let chained = &CHAINED[layer][index];
    if action.sa_sigaction == libc::SIG_DFL {
        chained.store(ptr::null_mut(), Ordering::Release);
        return;
    }
    let new = Chained { handler: action.sa_sigaction, takes_info: action.sa_flags & libc::SA_SIGINFO != 0 };
    // SAFETY: null or a leaked, never mutated Chained.
    let current = unsafe { chained.load(Ordering::Acquire).as_ref() };
    // The handler may be reading the current one, so it is never freed. It is
    // kept when it would not change, so starting hosts again and again does
    // not leak more.
    if current.is_none_or(|c| c.handler != new.handler || c.takes_info != new.takes_info) {
        chained.store(Box::into_raw(Box::new(new)), Ordering::Release);
    }
}

/// The layer whose handler `action` is, if it is one of ours.
fn layer_of(action: &libc::sigaction) -> Option<usize> {
    (0..LAYERS).find(|layer| action.sa_sigaction == address(*layer))
}

impl State {
    /// Installs a handler for the signals whose current one is not ours.
    fn install(&mut self) -> io::Result<()> {
        for (index, signal) in SIGNALS.into_iter().enumerate() {
            let current = sigaction(signal, None)?;
            if layer_of(&current).is_some() {
                continue;
            }
            let layer = self.replaced.iter().position(|replaced| replaced[index].is_none()).ok_or_else(|| {
                io::Error::other("other code has installed signal handlers over those of too many hosts.")
            })?;
            chain_to(layer, index, &current);
            let ours = action(address(layer), libc::SA_SIGINFO | libc::SA_RESTART | libc::SA_ONSTACK);
            let replaced = sigaction(signal, Some(&ours))?;
            chain_to(layer, index, &replaced); // in case it changed in between
            self.replaced[layer][index] = Some(replaced);
        }
        Ok(())
    }

    /// Puts back the actions that ours replaced. A handler that has another
    /// one installed over it stays, and then only passes the signal on.
    fn uninstall(&mut self) {
        for (index, signal) in SIGNALS.into_iter().enumerate() {
            let Some(layer) = sigaction(signal, None).ok().and_then(|current| layer_of(&current)) else { continue };
            if let Some(replaced) = &self.replaced[layer][index] {
                if sigaction(signal, Some(replaced)).is_ok() {
                    self.replaced[layer][index] = None;
                }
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
