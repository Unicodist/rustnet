//! `ConsoleLoggerProcessor`: a bounded queue drained by one writer thread,
//! so logging never waits on console I/O unless the queue is full.

use crate::options::ConsoleLoggerQueueFullMode;
use arc_swap::ArcSwapOption;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Where messages go: stdout and stderr, or replacements.
pub(crate) struct Output {
    stdout: Mutex<Box<dyn Write + Send>>,
    stderr: Mutex<Box<dyn Write + Send>>,
}

impl Output {
    pub(crate) fn new(stdout: Box<dyn Write + Send>, stderr: Box<dyn Write + Send>) -> Self {
        Self { stdout: Mutex::new(stdout), stderr: Mutex::new(stderr) }
    }

    fn write(&self, text: &str, to_stderr: bool) {
        let stream = if to_stderr { &self.stderr } else { &self.stdout };
        let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
        // Console logging must never fail the caller; I/O errors are dropped as in .NET.
        let _ = stream.write_all(text.as_bytes());
    }

    fn flush(&self) {
        let _ = self.stdout.lock().unwrap_or_else(|e| e.into_inner()).flush();
        let _ = self.stderr.lock().unwrap_or_else(|e| e.into_inner()).flush();
    }
}

struct Item {
    text: String,
    to_stderr: bool,
}

pub(crate) struct Processor {
    /// Taken on shutdown. The channel disconnects once every in-flight
    /// `enqueue` has released its guard, and the writer drains it to the end,
    /// so nothing accepted into the queue is lost.
    sender: ArcSwapOption<SyncSender<Item>>,
    output: Arc<Output>,
    dropped: Arc<AtomicUsize>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

const DROPPED_WARNING: &str = "message(s) dropped because of queue size limit. Increase the queue size or decrease logging verbosity to avoid this. You may change `ConsoleLoggerQueueFullMode` to stop dropping messages.";

impl Processor {
    pub(crate) fn new(output: Output, max_queue_length: usize) -> Self {
        let (sender, receiver) = sync_channel(max_queue_length.max(1));
        let output = Arc::new(output);
        let dropped = Arc::new(AtomicUsize::new(0));
        let worker_output = output.clone();
        let worker_dropped = dropped.clone();
        let thread = std::thread::Builder::new()
            .name("Console logger queue processing thread".into())
            .spawn(move || process(receiver, &worker_output, &worker_dropped))
            .ok();
        Self { sender: ArcSwapOption::from_pointee(sender), output, dropped, thread: Mutex::new(thread) }
    }

    pub(crate) fn enqueue(&self, text: String, to_stderr: bool, mode: ConsoleLoggerQueueFullMode) {
        let item = Item { text, to_stderr };
        let sender = self.sender.load();
        let rejected = match (&*sender, mode) {
            (None, _) => Some(item),
            (Some(sender), ConsoleLoggerQueueFullMode::Wait) => sender.send(item).err().map(|e| e.0),
            (Some(sender), ConsoleLoggerQueueFullMode::DropWrite) => match sender.try_send(item) {
                Ok(()) => None,
                Err(TrySendError::Full(_)) => {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    None
                }
                Err(TrySendError::Disconnected(item)) => Some(item),
            },
        };
        drop(sender);
        // The writer thread is gone (provider disposed, or it could not be
        // started): write synchronously.
        if let Some(Item { text, to_stderr }) = rejected {
            self.output.write(&text, to_stderr);
            self.output.flush();
        }
    }

    /// Writes everything queued, then stops the writer thread.
    pub(crate) fn shutdown(&self) {
        self.sender.store(None);
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
        let lost = self.dropped.swap(0, Ordering::Relaxed);
        if lost > 0 {
            self.output.write(&format!("{lost} {DROPPED_WARNING}{}", crate::formatter::NEW_LINE), true);
        }
        self.output.flush();
    }
}

fn process(receiver: Receiver<Item>, output: &Output, dropped: &AtomicUsize) {
    // Ends when the processor drops its sender and every in-flight send is done.
    while let Ok(first) = receiver.recv() {
        let mut next = Some(first);
        // Write everything already queued before flushing once.
        while let Some(Item { text, to_stderr }) = next.take() {
            let lost = dropped.swap(0, Ordering::Relaxed);
            if lost > 0 {
                output.write(&format!("{lost} {DROPPED_WARNING}{}", crate::formatter::NEW_LINE), true);
            }
            output.write(&text, to_stderr);
            next = receiver.try_recv().ok();
        }
        output.flush();
    }
}
