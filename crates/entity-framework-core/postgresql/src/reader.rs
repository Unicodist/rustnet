//! `NpgsqlDataReader`: rows that are read while the query runs.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustnet_entity_framework_core::DbValue;
use rustnet_entity_framework_core::storage::{DatabaseFuture, IRowReader};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationTokenRegistration;
use tokio::sync::mpsc::{Receiver, Sender};

use crate::pool::Lease;
use crate::session::Cancellation;

type Rows = Vec<Vec<DbValue>>;

/// What the task of the connection sends: rows, and `None` at the end.
pub(crate) type Message = Result<Option<Rows>>;

/// How many messages wait for the reader. The task reads no more from the
/// server until it has read one.
pub(crate) const CAPACITY: usize = 2;

const ROWS_PER_MESSAGE: usize = 128;

/// Where the task of the connection puts the rows.
pub(crate) struct RowSender {
    messages: Sender<Message>,
    rows: Rows,
    has_sent: bool,
}

impl RowSender {
    pub(crate) fn new(messages: Sender<Message>) -> Self {
        Self { messages, rows: Vec::new(), has_sent: false }
    }

    /// Whether the reader has got no rows, so that the query can start again.
    pub(crate) fn restart(&mut self) -> bool {
        self.rows.clear();
        !self.has_sent
    }

    /// Whether the reader is gone, so that the rows are only read to get to
    /// what comes after them.
    pub(crate) fn is_closed(&self) -> bool {
        self.messages.is_closed()
    }

    /// Adds a row, and may wait for the reader.
    pub(crate) async fn push(&mut self, row: Vec<DbValue>) {
        self.rows.push(row);
        if self.rows.len() >= ROWS_PER_MESSAGE {
            self.flush().await;
        }
    }

    /// Sends the rows so far. Called before waiting for the server.
    pub(crate) async fn flush(&mut self) {
        if !self.rows.is_empty() {
            let rows = std::mem::take(&mut self.rows);
            // An error means that the reader is gone.
            let _ = self.messages.send(Ok(Some(rows))).await;
            self.has_sent = true;
        }
    }

    /// Sends the last rows and how the query has ended.
    pub(crate) async fn finish(mut self, error: Option<Exception>) {
        self.flush().await;
        let _ = self.messages.send(error.map_or(Ok(None), Err)).await;
    }
}

/// Marks a connection as used by a reader.
pub(crate) struct ReaderGuard(pub(crate) Arc<Lease>);

impl ReaderGuard {
    /// `None` if there is a reader already.
    pub(crate) fn new(lease: Arc<Lease>) -> Option<Self> {
        let was_open = lease.session.has_reader.swap(true, Ordering::Acquire);
        (!was_open).then(|| Self(lease))
    }
}

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.0.session.has_reader.store(false, Ordering::Release);
    }
}

pub(crate) struct NpgsqlDataReader {
    pub(crate) messages: Receiver<Message>,
    pub(crate) cancellation: Arc<Cancellation>,
    /// A canceled statement ends the transaction. So in one, the rest of the
    /// rows is read and thrown away, as Npgsql does.
    pub(crate) is_in_transaction: bool,
    pub(crate) _registration: CancellationTokenRegistration,
    pub(crate) guard: ReaderGuard,
}

impl Drop for NpgsqlDataReader {
    fn drop(&mut self) {
        // Before the guard, so that the task doesn't wait for this reader when
        // the connection is used again.
        self.messages.close();
        if !self.is_in_transaction {
            self.cancellation.cancel();
        }
    }
}

impl IRowReader for NpgsqlDataReader {
    fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>> {
        Box::pin(async {
            let message = self.messages.recv().await;
            if self.cancellation.is_canceled() {
                return Err(match message {
                    Some(Err(error)) => error,
                    _ => Exception::operation_canceled(),
                });
            }
            message.unwrap_or_else(|| Err(self.guard.0.session.lost()))
        })
    }
}
