//! What a connection may wait for, and how long.

use crate::options::KestrelServerLimits;
use atomic_waker::AtomicWaker;
use parking_lot::Mutex;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::time::{Instant, Sleep};

/// How long an HTTP/2 client has to close the connection when asked to.
const CLOSING: Duration = Duration::from_secs(5);

/// A write this large is more than answers to pings and settings.
const RESPONSE_DATA: usize = 512;

/// What a connection is waiting for, and until when.
#[derive(Clone, Copy)]
enum Phase {
    /// For a request to begin.
    Idle(Option<Instant>),
    /// For the rest of a request's headers (HTTP/1.1).
    Headers(Option<Instant>),
    /// For the application, which has no time limit.
    Busy,
    /// For the client to take the end of a response (HTTP/1.1). Limited by
    /// [`State::stalled`].
    Sending,
}

struct State {
    phase: Phase,
    /// How long the connection may be idle.
    idle: Duration,
    /// When a client that takes nothing from the socket is given up on. Set
    /// while a write waits.
    stalled: Option<Instant>,
    /// Requests in progress.
    requests: usize,
    /// HTTP/2: what the client has yet to take, or to make room for, and
    /// when to give up on it.
    waiting: Vec<(u64, Instant)>,
    /// How many `waiting` has ever had.
    waits: u64,
    /// When the connection's timer wakes it, if it will.
    timer: Option<Instant>,
}

pub(crate) struct Timeouts {
    state: Mutex<State>,
    keep_alive: Duration,
    headers: Duration,
    /// HTTP/2 requests end on tasks of their own.
    connection: AtomicWaker,
}

impl Timeouts {
    pub fn new(limits: &KestrelServerLimits) -> Self {
        Self {
            state: Mutex::new(State {
                phase: Phase::Busy,
                idle: limits.keep_alive_timeout,
                stalled: None,
                requests: 0,
                waiting: Vec::new(),
                waits: 0,
                timer: None,
            }),
            keep_alive: limits.keep_alive_timeout,
            headers: limits.request_headers_timeout,
            connection: AtomicWaker::new(),
        }
    }

    pub fn idle(&self) {
        self.state.lock().begin_idle();
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.state.lock().phase, Phase::Idle(_))
    }

    /// An HTTP/2 connection has been asked to close.
    pub fn closing(&self) {
        let mut state = self.state.lock();
        state.idle = state.idle.min(CLOSING);
        if matches!(state.phase, Phase::Idle(_)) {
            state.begin_idle();
        }
    }

    /// HTTP/1.1: everything written has been handed to the socket.
    pub fn flushed(&self) {
        let mut state = self.state.lock();
        if matches!(state.phase, Phase::Sending) {
            state.begin_idle();
        }
    }

    /// HTTP/1.1: something arrived.
    pub fn received(&self) {
        let mut state = self.state.lock();
        if matches!(state.phase, Phase::Idle(_)) {
            state.phase = Phase::Headers(Instant::now().checked_add(self.headers));
        }
    }

    pub fn request_started(&self) {
        let mut state = self.state.lock();
        state.requests += 1;
        state.phase = Phase::Busy;
    }

    /// HTTP/1.1: hyper has the whole response.
    pub fn sending(&self) {
        let mut state = self.state.lock();
        state.requests -= 1;
        state.phase = Phase::Sending;
    }

    /// HTTP/2: hyper has the whole response, or the client left.
    pub fn request_ended(&self) {
        let mut state = self.state.lock();
        state.requests -= 1;
        if state.requests == 0 {
            state.begin_idle();
            drop(state);
            // Its timer must notice.
            self.connection.wake();
        }
    }

    /// HTTP/2: something waits for the client, which is given up on when it
    /// lets the keep-alive timeout pass after `due`. Until the result is
    /// dropped.
    pub fn waiting(self: &Arc<Self>, due: Instant) -> Option<Waiting> {
        let deadline = due.checked_add(self.keep_alive)?;
        let mut state = self.state.lock();
        state.waits += 1;
        let number = state.waits;
        state.waiting.push((number, deadline));
        if state.timer.is_none_or(|timer| timer > deadline) {
            drop(state);
            // This is another task, and nothing else may wake that one.
            self.connection.wake();
        }
        Some(Waiting { timeouts: self.clone(), number })
    }

    /// The socket took this many bytes, or has no room (`None`).
    pub fn wrote(&self, taken: Option<usize>) {
        let mut state = self.state.lock();
        if let Some(taken) = taken {
            state.stalled = None;
            // HTTP/2: the ends of responses that hyper already has.
            if taken >= RESPONSE_DATA && matches!(state.phase, Phase::Idle(_)) {
                state.begin_idle();
            }
        } else if state.stalled.is_none() {
            state.stalled = Instant::now().checked_add(self.keep_alive);
        }
    }

    /// Wakes the connection when there is an earlier deadline.
    pub fn register(&self, cx: &Context<'_>) {
        self.connection.register(cx.waker());
    }

    /// When to set the timer to at first.
    pub fn first_deadline(&self) -> Instant {
        self.state.lock().deadline().unwrap_or_else(Instant::now)
    }

    /// Ready once something has lasted too long. The timer moves only when
    /// it would fire late, so a busy connection seldom touches it.
    pub fn poll_expired(&self, mut timer: Pin<&mut Sleep>, cx: &mut Context<'_>) -> Poll<()> {
        // `waiting` must see the timer as it is left here.
        let mut state = self.state.lock();
        let Some(deadline) = state.deadline() else {
            if timer.is_elapsed() {
                state.timer = None;
            }
            return Poll::Pending;
        };
        if deadline < timer.deadline() {
            timer.as_mut().reset(deadline);
        }
        while timer.as_mut().poll(cx).is_ready() {
            if timer.deadline() >= deadline {
                return Poll::Ready(());
            }
            timer.as_mut().reset(deadline);
        }
        state.timer = Some(timer.deadline());
        Poll::Pending
    }
}

/// Something the client is being waited for.
pub(crate) struct Waiting {
    timeouts: Arc<Timeouts>,
    number: u64,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let waiting = &mut self.timeouts.state.lock().waiting;
        if let Some(i) = waiting.iter().position(|(number, _)| *number == self.number) {
            waiting.swap_remove(i);
        }
    }
}

impl State {
    fn deadline(&self) -> Option<Instant> {
        let phase = match self.phase {
            Phase::Idle(deadline) | Phase::Headers(deadline) => deadline,
            Phase::Busy | Phase::Sending => None,
        };
        let waiting = self.waiting.iter().map(|(_, deadline)| *deadline).min();
        phase.into_iter().chain(self.stalled).chain(waiting).min()
    }

    fn begin_idle(&mut self) {
        self.phase = Phase::Idle(Instant::now().checked_add(self.idle));
    }
}
