//! `SqliteDataReader`: rows that are read while the query runs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustnet_entity_framework_core::DbValue;
use rustnet_entity_framework_core::storage::{DatabaseFuture, IRowReader};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationTokenRegistration;
use tokio::sync::mpsc::{Receiver, Sender};

use crate::worker::{CancelOnDrop, Worker, connection_lost};

type Rows = Vec<Vec<DbValue>>;

/// What the thread of the connection sends: rows, and `None` at the end.
pub(crate) type Message = Result<Option<Rows>>;

/// How many messages wait for the reader. The query stops until it has read
/// one.
pub(crate) const CAPACITY: usize = 2;

const ROWS_PER_MESSAGE: usize = 128;

/// Rows aren't kept back for longer than this, if there are more.
const MAX_DELAY: Duration = Duration::from_millis(10);

/// Where the thread of the connection puts the rows.
pub(crate) struct RowSender {
    messages: Sender<Message>,
    rows: Rows,
    sent: Option<Instant>,
}

impl RowSender {
    pub(crate) fn new(messages: Sender<Message>) -> Self {
        Self { messages, rows: Vec::new(), sent: None }
    }

    /// Whether the reader has got no rows, so that the query can start again.
    pub(crate) fn restart(&mut self) -> bool {
        self.rows.clear();
        self.sent.is_none()
    }

    /// Returns false if the reader is gone. May wait for it.
    pub(crate) fn push(&mut self, row: Vec<DbValue>) -> bool {
        self.rows.push(row);
        let is_due = self.rows.len() >= ROWS_PER_MESSAGE || self.sent.is_none_or(|sent| sent.elapsed() >= MAX_DELAY);
        if !is_due {
            return true;
        }
        let rows = std::mem::replace(&mut self.rows, Vec::with_capacity(ROWS_PER_MESSAGE));
        let is_sent = self.messages.blocking_send(Ok(Some(rows))).is_ok();
        self.sent = Some(Instant::now());
        is_sent
    }

    /// Sends the last rows and how the query has ended. An error here means
    /// that the reader is gone.
    pub(crate) fn finish(mut self, error: Option<Exception>) {
        if !self.rows.is_empty() {
            let _ = self.messages.blocking_send(Ok(Some(std::mem::take(&mut self.rows))));
        }
        let _ = self.messages.blocking_send(error.map_or(Ok(None), Err));
    }
}

/// Marks a connection as used by a reader.
pub(crate) struct ReaderGuard(Arc<Worker>);

impl ReaderGuard {
    /// `None` if there is a reader already.
    pub(crate) fn new(worker: Arc<Worker>) -> Option<Self> {
        let was_open = worker.has_reader().swap(true, Ordering::Acquire);
        (!was_open).then(|| Self(worker))
    }

    pub(crate) fn worker(&self) -> &Worker {
        &self.0
    }
}

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        AtomicBool::store(self.0.has_reader(), false, Ordering::Release);
    }
}

pub(crate) struct SqliteDataReader {
    // Dropped in this order: the thread stops first, also if it waits for the
    // reader, and then the connection is free.
    pub(crate) cancellation: CancelOnDrop,
    pub(crate) messages: Receiver<Message>,
    pub(crate) _registration: CancellationTokenRegistration,
    pub(crate) _guard: ReaderGuard,
}

impl IRowReader for SqliteDataReader {
    fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>> {
        Box::pin(async {
            let message = self.messages.recv().await;
            if self.cancellation.0.is_canceled() {
                return Err(Exception::operation_canceled());
            }
            message.unwrap_or_else(|| Err(connection_lost()))
        })
    }
}
