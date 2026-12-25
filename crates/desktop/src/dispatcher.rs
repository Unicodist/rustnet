//! Hands work to the thread that owns the windows.

use crate::BrowserWindowOptions;
use crate::protocol::WebResponse;
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tao::event_loop::EventLoopProxy;
use tokio::sync::oneshot;
use wry::RequestAsyncResponder;

pub(crate) type WindowId = u64;

pub(crate) enum Command {
    Create(WindowId, Box<BrowserWindowOptions>),
    Window(WindowId, WindowCommand),
    /// The answer to a page's request. Web views want it on their thread.
    Respond(WindowId, RequestAsyncResponder, WebResponse),
    Exit,
}

pub(crate) enum WindowCommand {
    /// A `["channel",value]` pair for the page's listeners.
    Send(String),
    Execute(Script),
    /// A page has replaced the one before it, and is loading.
    PageStarted(String),
    /// A load has ended.
    PageFinished,
    /// A script has waited too long. The load may never end, so that the
    /// next scripts shouldn't wait for it.
    StopWaiting,
    LoadUrl(String),
    Reload,
    SetTitle(String),
    SetSize(f64, f64),
    SetVisible(bool),
    Focus,
    SetMinimized(bool),
    SetMaximized(bool),
    SetFullScreen(bool),
    SetAlwaysOnTop(bool),
    Close,
}

/// JavaScript that somebody waits for.
pub(crate) struct Script {
    pub code: String,
    pub result: oneshot::Sender<String>,
    /// Set when it no longer waits for the page.
    pub running: Arc<AtomicBool>,
}

#[derive(Default)]
enum Loop {
    /// Commands wait until the event loop runs.
    #[default]
    NotRunning,
    Running(EventLoopProxy<()>),
    Stopped,
}

#[derive(Default)]
struct State {
    queue: Vec<Command>,
    event_loop: Loop,
}

/// A queue that wakes the event loop once for each batch of commands,
/// however many there are.
#[derive(Default)]
pub(crate) struct Dispatcher(Mutex<State>);

impl Dispatcher {
    /// Queues `command`, unless the application has stopped.
    pub fn send(&self, command: Command) {
        let mut state = self.0.lock();
        if matches!(state.event_loop, Loop::Stopped) {
            drop(state);
            discard(command);
            return;
        }
        state.queue.push(command);
        if state.queue.len() == 1 {
            if let Loop::Running(proxy) = &state.event_loop {
                // Fails only if the event loop is gone, and then so are the windows.
                let _ = proxy.send_event(());
            }
        }
    }

    pub fn attach(&self, proxy: EventLoopProxy<()>) {
        self.0.lock().event_loop = Loop::Running(proxy);
    }

    pub fn take(&self) -> Vec<Command> {
        std::mem::take(&mut self.0.lock().queue)
    }

    pub fn stop(&self) {
        let queue = {
            let mut state = self.0.lock();
            state.event_loop = Loop::Stopped;
            std::mem::take(&mut state.queue)
        };
        queue.into_iter().for_each(discard);
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self.0.lock().event_loop, Loop::Stopped)
    }
}

/// A responder holds objects of the web view, which must not be released on
/// another thread. The application is ending, so it is left as it is.
fn discard(command: Command) {
    if let Command::Respond(_, responder, _) = command {
        std::mem::forget(responder);
    }
}
