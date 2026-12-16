//! `System.Threading.Channels`: async producer/consumer queues.

use crate::cancellation::CancellationToken;
use crate::race::Race;
use crate::task::{Task, TaskSource, TaskStatus};
use crate::waiters::{Key, WaiterList, WakeList};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

/// `System.Threading.Channels.BoundedChannelFullMode`: what a write does when
/// a bounded channel is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BoundedChannelFullMode {
    /// `Wait`: `write_async` waits for space; `try_write` fails.
    #[default]
    Wait,
    /// `DropNewest`: removes the most recently written item to make room.
    DropNewest,
    /// `DropOldest`: removes the oldest item to make room.
    DropOldest,
    /// `DropWrite`: drops the item being written; the write still succeeds.
    DropWrite,
}

/// `System.Threading.Channels.BoundedChannelOptions`
///
/// `single_reader`, `single_writer` and `allow_synchronous_continuations`
/// are accepted for API compatibility. They are hints in .NET too; rustnet's
/// channels are always safe for any number of readers and writers, and
/// never run continuations inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedChannelOptions {
    capacity: usize,
    /// `FullMode`
    pub full_mode: BoundedChannelFullMode,
    /// `SingleReader`
    pub single_reader: bool,
    /// `SingleWriter`
    pub single_writer: bool,
    /// `AllowSynchronousContinuations`
    pub allow_synchronous_continuations: bool,
}

fn check_capacity(capacity: usize) -> Result<()> {
    if capacity == 0 {
        return Err(Exception::argument_out_of_range("capacity", "Positive number required."));
    }
    Ok(())
}

impl BoundedChannelOptions {
    /// `new BoundedChannelOptions(capacity)`: fails with
    /// `ArgumentOutOfRangeException` if `capacity` is 0.
    pub fn new(capacity: usize) -> Result<Self> {
        check_capacity(capacity)?;
        Ok(Self {
            capacity,
            full_mode: BoundedChannelFullMode::Wait,
            single_reader: false,
            single_writer: false,
            allow_synchronous_continuations: false,
        })
    }

    /// `Capacity`
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Sets `Capacity`; fails with `ArgumentOutOfRangeException` if 0.
    pub fn set_capacity(&mut self, capacity: usize) -> Result<()> {
        check_capacity(capacity)?;
        self.capacity = capacity;
        Ok(())
    }

    /// Sets [`full_mode`](Self::full_mode), for chaining.
    pub fn with_full_mode(mut self, full_mode: BoundedChannelFullMode) -> Self {
        self.full_mode = full_mode;
        self
    }
}

/// `System.Threading.Channels.UnboundedChannelOptions`. The flags are
/// hints, as for [`BoundedChannelOptions`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnboundedChannelOptions {
    /// `SingleReader`
    pub single_reader: bool,
    /// `SingleWriter`
    pub single_writer: bool,
    /// `AllowSynchronousContinuations`
    pub allow_synchronous_continuations: bool,
}

type ItemDropped<T> = Box<dyn Fn(T) + Send + Sync>;

/// Wakers to run once the lock is released, plus an item to hand to the
/// `itemDropped` callback.
struct AfterUnlock<'a, T> {
    wake: WakeList,
    dropped: Option<T>,
    shared: &'a Shared<T>,
}

impl<T> Drop for AfterUnlock<'_, T> {
    fn drop(&mut self) {
        self.wake.wake_all();
        if let (Some(item), Some(callback)) = (self.dropped.take(), &self.shared.item_dropped) {
            callback(item);
        }
    }
}

struct WriterEntry<T> {
    item: T,
    waker: Waker,
}

enum Completion {
    Open,
    Completed(Option<Exception>),
}

struct State<T> {
    items: VecDeque<T>,
    completion: Completion,
    /// Every reader handle was dropped: writes fail, but `complete` still works.
    readers_gone: bool,
    /// `read_async` callers; a write wakes one.
    readers: WaiterList<Waker>,
    /// `wait_to_read_async` callers; a write wakes all.
    read_waiters: WaiterList<Waker>,
    /// `write_async` callers blocked on a full channel, holding their item.
    /// A read moves the oldest one's item into the queue, so they never lose
    /// their turn. Non-empty only while the channel is full.
    writers: WaiterList<WriterEntry<T>>,
    /// `wait_to_write_async` callers; freed space wakes all.
    write_waiters: WaiterList<Waker>,
    /// `Completion` tasks, woken when the channel is completed and drained.
    completion_waiters: WaiterList<Waker>,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    capacity: Option<usize>,
    full_mode: BoundedChannelFullMode,
    item_dropped: Option<ItemDropped<T>>,
    reader_handles: AtomicUsize,
    writer_handles: AtomicUsize,
}

/// The exception a read or write sees on a completed channel, as in .NET:
/// a cancellation error as is, any other error wrapped as the inner
/// exception of a `ChannelClosedException`.
fn closed_exception(error: &Option<Exception>) -> Exception {
    match error {
        Some(e) if e.is(&ExceptionKind::OperationCanceledException) => e.clone(),
        Some(e) if e.kind() == &ExceptionKind::ChannelClosedException => e.clone(),
        Some(e) => Exception::channel_closed().with_inner(e.clone()),
        None => Exception::channel_closed(),
    }
}

impl<T> State<T> {
    /// Why writes fail now, if they do: the channel was completed, or nobody
    /// is left to read.
    fn write_closed(&self) -> Option<Exception> {
        match &self.completion {
            Completion::Completed(error) => Some(closed_exception(error)),
            Completion::Open if self.readers_gone => Some(Exception::channel_closed()),
            Completion::Open => None,
        }
    }
}

fn pop_all(list: &mut WaiterList<Waker>, wake: &mut WakeList) {
    while let Some(waker) = list.pop_front() {
        wake.push(waker);
    }
}

impl<T> Shared<T> {
    fn new(capacity: Option<usize>, full_mode: BoundedChannelFullMode, item_dropped: Option<ItemDropped<T>>) -> Self {
        Self {
            state: Mutex::new(State {
                items: VecDeque::new(),
                completion: Completion::Open,
                readers_gone: false,
                readers: WaiterList::new(),
                read_waiters: WaiterList::new(),
                writers: WaiterList::new(),
                write_waiters: WaiterList::new(),
                completion_waiters: WaiterList::new(),
            }),
            capacity,
            full_mode,
            item_dropped,
            reader_handles: AtomicUsize::new(1),
            writer_handles: AtomicUsize::new(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn after_unlock(&self) -> AfterUnlock<'_, T> {
        AfterUnlock { wake: WakeList::new(), dropped: None, shared: self }
    }

    fn is_full(&self, state: &State<T>) -> bool {
        self.capacity.is_some_and(|c| state.items.len() >= c)
    }

    /// Adds an item to the queue and wakes one reader plus every read waiter.
    fn enqueue(state: &mut State<T>, item: T, wake: &mut WakeList) {
        state.items.push_back(item);
        if let Some(reader) = state.readers.pop_front() {
            wake.push(reader);
        }
        pop_all(&mut state.read_waiters, wake);
    }

    /// `TryWrite` under the lock. Gives the item back if the channel is
    /// completed, or full in `Wait` mode.
    fn try_write_locked(&self, state: &mut State<T>, item: T, after: &mut AfterUnlock<'_, T>) -> Result<(), T> {
        if state.write_closed().is_some() {
            return Err(item);
        }
        if self.is_full(state) {
            match self.full_mode {
                BoundedChannelFullMode::Wait => return Err(item),
                BoundedChannelFullMode::DropWrite => {
                    after.dropped = Some(item);
                    return Ok(());
                }
                BoundedChannelFullMode::DropNewest => after.dropped = state.items.pop_back(),
                BoundedChannelFullMode::DropOldest => after.dropped = state.items.pop_front(),
            }
        }
        Self::enqueue(state, item, &mut after.wake);
        Ok(())
    }

    /// Takes the next item, refilling from the oldest blocked writer.
    fn take_locked(&self, state: &mut State<T>, wake: &mut WakeList) -> Option<T> {
        let item = state.items.pop_front()?;
        // Writers still blocked after completion fail on their next poll;
        // their items must not slip in.
        let open = matches!(state.completion, Completion::Open);
        match state.writers.pop_front_if(|_| open) {
            Some(writer) => {
                state.items.push_back(writer.item);
                wake.push(writer.waker);
            }
            None => pop_all(&mut state.write_waiters, wake),
        }
        if state.items.is_empty() && matches!(state.completion, Completion::Completed(_)) {
            pop_all(&mut state.completion_waiters, wake);
        }
        Some(item)
    }

    fn try_complete(&self, error: Option<Exception>) -> bool {
        let mut after = self.after_unlock();
        let mut state = self.lock();
        if !matches!(state.completion, Completion::Open) {
            return false;
        }
        state.completion = Completion::Completed(error);
        let wake = &mut after.wake;
        pop_all(&mut state.readers, wake);
        pop_all(&mut state.read_waiters, wake);
        pop_all(&mut state.write_waiters, wake);
        // Blocked writers stay queued with their items; they see the
        // completion on their next poll and fail.
        for_each_writer(&mut state.writers, |w| wake.push(w.waker.clone()));
        if state.items.is_empty() {
            pop_all(&mut state.completion_waiters, wake);
        }
        true
    }

    /// The last reader handle went away: nobody can drain the queue, so
    /// discard it, fail writers, and let a pending `Completion` finish once
    /// the channel is completed.
    fn readers_gone(&self) {
        let mut after = self.after_unlock();
        let mut state = self.lock();
        state.readers_gone = true;
        let discarded = std::mem::take(&mut state.items);
        let wake = &mut after.wake;
        pop_all(&mut state.write_waiters, wake);
        for_each_writer(&mut state.writers, |w| wake.push(w.waker.clone()));
        if matches!(state.completion, Completion::Completed(_)) {
            pop_all(&mut state.completion_waiters, wake);
        }
        drop(state);
        drop(discarded);
    }

    // --- reading -----------------------------------------------------------

    fn poll_read(&self, key: &mut Option<Key>, cx: &mut Context<'_>) -> Poll<Result<T, Option<Exception>>> {
        let mut after = self.after_unlock();
        let mut guard = self.lock();
        let state = &mut *guard;
        if let Some(k) = *key {
            if let Some(waker) = state.readers.get_mut(k) {
                if state.items.is_empty() && matches!(state.completion, Completion::Open) {
                    waker.clone_from(cx.waker());
                    return Poll::Pending;
                }
                state.readers.remove(k);
            }
            *key = None;
        }
        if let Some(item) = self.take_locked(state, &mut after.wake) {
            return Poll::Ready(Ok(item));
        }
        if let Completion::Completed(error) = &state.completion {
            return Poll::Ready(Err(error.clone()));
        }
        *key = Some(state.readers.push_back(cx.waker().clone()));
        Poll::Pending
    }

    /// A read future went away. If a write woke it but it never took the
    /// item, pass the wake-up to the next reader.
    fn cancel_read(&self, key: Option<Key>) {
        let Some(key) = key else { return };
        let mut after = self.after_unlock();
        let mut state = self.lock();
        if state.readers.remove(key).is_none() && !state.items.is_empty() {
            if let Some(next) = state.readers.pop_front() {
                after.wake.push(next);
            }
        }
    }

    fn poll_wait_to_read(&self, key: &mut Option<Key>, cx: &mut Context<'_>) -> Poll<Result<bool>> {
        let mut state = self.lock();
        if let Some(k) = key.take() {
            state.read_waiters.remove(k);
        }
        if !state.items.is_empty() {
            return Poll::Ready(Ok(true));
        }
        match &state.completion {
            Completion::Completed(None) => Poll::Ready(Ok(false)),
            Completion::Completed(Some(error)) => Poll::Ready(Err(error.clone())),
            Completion::Open => {
                *key = Some(state.read_waiters.push_back(cx.waker().clone()));
                Poll::Pending
            }
        }
    }

    // --- writing -----------------------------------------------------------

    fn poll_write(&self, item: &mut Option<T>, key: &mut Option<Key>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        // Declared before the guard, so an item that is not written is
        // dropped after the lock is released.
        let mut _discard: Option<T> = None;
        let mut after = self.after_unlock();
        let mut state = self.lock();
        if let Some(k) = *key {
            let closed = state.write_closed();
            match (state.writers.get_mut(k), closed) {
                (Some(entry), None) => {
                    entry.waker.clone_from(cx.waker());
                    return Poll::Pending;
                }
                (Some(_), Some(error)) => {
                    // Closed while we waited: the item is not written.
                    _discard = state.writers.remove(k).map(|entry| entry.item);
                    *key = None;
                    return Poll::Ready(Err(error));
                }
                (None, _) => {
                    // A reader moved our item into the queue.
                    *key = None;
                    return Poll::Ready(Ok(()));
                }
            }
        }
        let value = item.take().expect("write_async polled after completion");
        match self.try_write_locked(&mut state, value, &mut after) {
            Ok(()) => Poll::Ready(Ok(())),
            Err(value) => {
                if let Some(error) = state.write_closed() {
                    _discard = Some(value);
                    return Poll::Ready(Err(error));
                }
                *key = Some(state.writers.push_back(WriterEntry { item: value, waker: cx.waker().clone() }));
                Poll::Pending
            }
        }
    }

    /// Gives up a pending write because its token was canceled. Reports
    /// success if a reader already took the item, so a write is never both
    /// delivered and reported as canceled.
    fn withdraw_write(&self, key: &mut Option<Key>) -> Result<()> {
        let Some(k) = key.take() else { return Err(Exception::operation_canceled()) };
        let entry = self.lock().writers.remove(k);
        match entry {
            Some(entry) => {
                drop(entry);
                Err(Exception::operation_canceled())
            }
            None => Ok(()),
        }
    }

    fn cancel_write(&self, key: Option<Key>) {
        if let Some(key) = key {
            // The queued item is dropped with its entry, outside the lock.
            let entry = self.lock().writers.remove(key);
            drop(entry);
        }
    }

    fn poll_wait_to_write(&self, key: &mut Option<Key>, cx: &mut Context<'_>) -> Poll<Result<bool>> {
        let mut state = self.lock();
        if let Some(k) = key.take() {
            state.write_waiters.remove(k);
        }
        match &state.completion {
            Completion::Completed(None) => return Poll::Ready(Ok(false)),
            Completion::Completed(Some(error)) => return Poll::Ready(Err(error.clone())),
            Completion::Open if state.readers_gone => return Poll::Ready(Ok(false)),
            Completion::Open => {}
        }
        if self.full_mode != BoundedChannelFullMode::Wait || !self.is_full(&state) {
            return Poll::Ready(Ok(true));
        }
        *key = Some(state.write_waiters.push_back(cx.waker().clone()));
        Poll::Pending
    }
}

fn for_each_writer<T>(list: &mut WaiterList<WriterEntry<T>>, mut f: impl FnMut(&mut WriterEntry<T>)) {
    list.retain(|entry| {
        f(entry);
        true
    });
}

// ---------------------------------------------------------------------------
// Channel, ChannelReader, ChannelWriter
// ---------------------------------------------------------------------------

/// `System.Threading.Channels.Channel<T>`: a queue with an async
/// [`ChannelReader`] end and an async [`ChannelWriter`] end.
///
/// ```
/// use rustnet_threading::{Channel, Task};
///
/// let Channel { reader, writer } = Channel::create_bounded(16)?;
/// let producer = Task::run(async move {
///     for i in 0..100 {
///         writer.write_async(i).await?;
///     }
///     writer.complete()
/// });
/// let consumer = Task::run(async move {
///     let mut sum = 0;
///     while reader.wait_to_read_async().await? {
///         while let Some(item) = reader.try_read() {
///             sum += item;
///         }
///     }
///     Ok(sum)
/// });
/// producer.result()?;
/// assert_eq!(consumer.result()?, 4950);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// Readers and writers are cheap to clone. Beyond .NET: when the last
/// writer handle is dropped the channel completes, so readers finish instead
/// of waiting forever; when the last reader handle is dropped, queued items
/// are discarded and writes fail with `ChannelClosedException`, so writers
/// stop instead of filling a queue nobody reads (`complete` still succeeds).
pub struct Channel<T> {
    /// The `Reader` property.
    pub reader: ChannelReader<T>,
    /// The `Writer` property.
    pub writer: ChannelWriter<T>,
}

impl<T> Channel<T> {
    fn from_shared(shared: Shared<T>) -> Self {
        let shared = Arc::new(shared);
        Self { reader: ChannelReader { shared: shared.clone() }, writer: ChannelWriter { shared } }
    }

    /// `Channel.CreateUnbounded<T>()`: writes never wait.
    pub fn create_unbounded() -> Self {
        Self::from_shared(Shared::new(None, BoundedChannelFullMode::Wait, None))
    }

    /// `Channel.CreateUnbounded<T>(options)`
    pub fn create_unbounded_with_options(_options: UnboundedChannelOptions) -> Self {
        Self::create_unbounded()
    }

    /// `Channel.CreateBounded<T>(capacity)`: holds at most `capacity` items;
    /// `write_async` waits for space. Fails with
    /// `ArgumentOutOfRangeException` if `capacity` is 0.
    pub fn create_bounded(capacity: usize) -> Result<Self> {
        Ok(Self::create_bounded_with_options(BoundedChannelOptions::new(capacity)?))
    }

    /// `Channel.CreateBounded<T>(options)`
    pub fn create_bounded_with_options(options: BoundedChannelOptions) -> Self {
        Self::from_shared(Shared::new(Some(options.capacity), options.full_mode, None))
    }

    /// `Channel.CreateBounded<T>(options, itemDropped)`: `item_dropped`
    /// receives every item a `Drop*` full mode discards.
    pub fn create_bounded_with_item_dropped(
        options: BoundedChannelOptions,
        item_dropped: impl Fn(T) + Send + Sync + 'static,
    ) -> Self {
        Self::from_shared(Shared::new(Some(options.capacity), options.full_mode, Some(Box::new(item_dropped))))
    }

    /// Splits into the reader and the writer.
    pub fn into_parts(self) -> (ChannelReader<T>, ChannelWriter<T>) {
        (self.reader, self.writer)
    }
}

impl<T> fmt::Debug for Channel<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel").field("reader", &self.reader).field("writer", &self.writer).finish()
    }
}

/// `System.Threading.Channels.ChannelReader<T>`
pub struct ChannelReader<T> {
    shared: Arc<Shared<T>>,
}

impl<T> ChannelReader<T> {
    /// `TryRead(out item)`: the next item, if one is available now.
    pub fn try_read(&self) -> Option<T> {
        let mut after = self.shared.after_unlock();
        let mut state = self.shared.lock();
        self.shared.take_locked(&mut state, &mut after.wake)
    }

    /// `TryPeek(out item)`: a copy of the next item, without removing it.
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        self.shared.lock().items.front().cloned()
    }

    /// `Count`: how many items are queued.
    pub fn count(&self) -> usize {
        self.shared.lock().items.len()
    }

    /// `CanCount`: always `true`.
    pub fn can_count(&self) -> bool {
        true
    }

    /// `CanPeek`: always `true`.
    pub fn can_peek(&self) -> bool {
        true
    }

    /// `ReadAsync()`: waits for the next item. Once the channel is completed
    /// and drained, fails with `ChannelClosedException` (whose inner
    /// exception is the completion error, if any).
    pub fn read_async(&self) -> ReadAsync<'_, T> {
        ReadAsync { shared: &self.shared, key: None }
    }

    /// `ReadAsync(cancellationToken)`: like [`read_async`](Self::read_async),
    /// or `OperationCanceledException` if `token` is canceled first.
    pub async fn read_async_with_token(&self, token: &CancellationToken) -> Result<T> {
        token.throw_if_cancellation_requested()?;
        Race::new(self.read_async(), None, token).await?.expect("no timeout")
    }

    /// `WaitToReadAsync()`: `Ok(true)` once an item is available, `Ok(false)`
    /// once the channel is completed and drained, or the completion error.
    pub fn wait_to_read_async(&self) -> WaitToReadAsync<'_, T> {
        WaitToReadAsync { shared: &self.shared, key: None }
    }

    /// `WaitToReadAsync(cancellationToken)`
    pub async fn wait_to_read_async_with_token(&self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        Race::new(self.wait_to_read_async(), None, token).await?.expect("no timeout")
    }

    /// `ReadAllAsync()`: a stream of every item until the channel is
    /// completed and drained, ending with the completion error (if any) as
    /// a final `Err` item.
    pub fn read_all_async(&self) -> ReadAllAsync<T> {
        ReadAllAsync { reader: self.clone(), key: None, done: false }
    }

    /// The `Completion` property: a task that completes when the channel is
    /// completed and every item has been read, faulted with the completion
    /// error if there was one.
    pub fn completion(&self) -> Task<()>
    where
        T: Send + 'static,
    {
        Task::from_source(CompletionSource { shared: self.shared.clone(), key: None })
    }
}

impl<T> Clone for ChannelReader<T> {
    fn clone(&self) -> Self {
        self.shared.reader_handles.fetch_add(1, Ordering::Relaxed);
        Self { shared: self.shared.clone() }
    }
}

impl<T> Drop for ChannelReader<T> {
    fn drop(&mut self) {
        if self.shared.reader_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.readers_gone();
        }
    }
}

impl<T> fmt::Debug for ChannelReader<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelReader").field("count", &self.count()).finish()
    }
}

/// `System.Threading.Channels.ChannelWriter<T>`
pub struct ChannelWriter<T> {
    shared: Arc<Shared<T>>,
}

impl<T> ChannelWriter<T> {
    /// `TryWrite(item)`: writes now if possible. Gives the item back if the
    /// channel is completed, or full with [`BoundedChannelFullMode::Wait`].
    pub fn try_write(&self, item: T) -> std::result::Result<(), T> {
        let mut after = self.shared.after_unlock();
        let mut state = self.shared.lock();
        self.shared.try_write_locked(&mut state, item, &mut after)
    }

    /// `WriteAsync(item)`: writes, waiting for space if the channel is full.
    /// Fails with `ChannelClosedException` if the channel is (or becomes)
    /// completed first; the item is then not written.
    pub fn write_async(&self, item: T) -> WriteAsync<'_, T> {
        WriteAsync { shared: &self.shared, item: Some(item), key: None }
    }

    /// `WriteAsync(item, cancellationToken)`
    pub async fn write_async_with_token(&self, item: T, token: &CancellationToken) -> Result<()> {
        token.throw_if_cancellation_requested()?;
        let mut write = self.write_async(item);
        let mut canceled = token.when_canceled();
        std::future::poll_fn(|cx| {
            if let Poll::Ready(result) = Pin::new(&mut write).poll(cx) {
                return Poll::Ready(result);
            }
            if Pin::new(&mut canceled).poll(cx).is_ready() {
                return Poll::Ready(write.shared.withdraw_write(&mut write.key));
            }
            Poll::Pending
        })
        .await
    }

    /// `WaitToWriteAsync()`: `Ok(true)` once there is space, `Ok(false)`
    /// once the channel is completed, or the completion error.
    pub fn wait_to_write_async(&self) -> WaitToWriteAsync<'_, T> {
        WaitToWriteAsync { shared: &self.shared, key: None }
    }

    /// `WaitToWriteAsync(cancellationToken)`
    pub async fn wait_to_write_async_with_token(&self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        Race::new(self.wait_to_write_async(), None, token).await?.expect("no timeout")
    }

    /// `Complete()`: no more items will be written. Fails with
    /// `ChannelClosedException` if the channel was already completed.
    pub fn complete(&self) -> Result<()> {
        if self.try_complete() { Ok(()) } else { Err(Exception::channel_closed()) }
    }

    /// `Complete(error)`: completes the channel with an error that readers
    /// observe once it is drained.
    pub fn complete_with_exception(&self, error: Exception) -> Result<()> {
        if self.try_complete_with_exception(error) { Ok(()) } else { Err(Exception::channel_closed()) }
    }

    /// `TryComplete()`: `false` if the channel was already completed.
    pub fn try_complete(&self) -> bool {
        self.shared.try_complete(None)
    }

    /// `TryComplete(error)`
    pub fn try_complete_with_exception(&self, error: Exception) -> bool {
        self.shared.try_complete(Some(error))
    }
}

impl<T> Clone for ChannelWriter<T> {
    fn clone(&self) -> Self {
        self.shared.writer_handles.fetch_add(1, Ordering::Relaxed);
        Self { shared: self.shared.clone() }
    }
}

impl<T> Drop for ChannelWriter<T> {
    fn drop(&mut self) {
        if self.shared.writer_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.try_complete(None);
        }
    }
}

impl<T> fmt::Debug for ChannelWriter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let completed = !matches!(self.shared.lock().completion, Completion::Open);
        f.debug_struct("ChannelWriter").field("completed", &completed).finish()
    }
}

// ---------------------------------------------------------------------------
// Futures
// ---------------------------------------------------------------------------

/// The future returned by [`ChannelReader::read_async`].
#[must_use = "futures do nothing unless awaited"]
pub struct ReadAsync<'a, T> {
    shared: &'a Shared<T>,
    key: Option<Key>,
}

impl<T> Future for ReadAsync<'_, T> {
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        let this = self.get_mut();
        this.shared.poll_read(&mut this.key, cx).map(|r| r.map_err(|error| closed_exception(&error)))
    }
}

impl<T> Drop for ReadAsync<'_, T> {
    fn drop(&mut self) {
        self.shared.cancel_read(self.key.take());
    }
}

impl<T> fmt::Debug for ReadAsync<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadAsync").field("queued", &self.key.is_some()).finish()
    }
}

/// The future returned by [`ChannelReader::wait_to_read_async`].
#[must_use = "futures do nothing unless awaited"]
pub struct WaitToReadAsync<'a, T> {
    shared: &'a Shared<T>,
    key: Option<Key>,
}

impl<T> Future for WaitToReadAsync<'_, T> {
    type Output = Result<bool>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<bool>> {
        let this = self.get_mut();
        this.shared.poll_wait_to_read(&mut this.key, cx)
    }
}

impl<T> Drop for WaitToReadAsync<'_, T> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.shared.lock().read_waiters.remove(key);
        }
    }
}

impl<T> fmt::Debug for WaitToReadAsync<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitToReadAsync").finish_non_exhaustive()
    }
}

/// The future returned by [`ChannelWriter::write_async`]. Dropping it
/// before it completes withdraws the item.
#[must_use = "futures do nothing unless awaited"]
pub struct WriteAsync<'a, T> {
    shared: &'a Shared<T>,
    item: Option<T>,
    key: Option<Key>,
}

impl<T> Unpin for WriteAsync<'_, T> {}

impl<T> Future for WriteAsync<'_, T> {
    type Output = Result<()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        let this = self.get_mut();
        this.shared.poll_write(&mut this.item, &mut this.key, cx)
    }
}

impl<T> Drop for WriteAsync<'_, T> {
    fn drop(&mut self) {
        self.shared.cancel_write(self.key.take());
    }
}

impl<T> fmt::Debug for WriteAsync<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteAsync").field("queued", &self.key.is_some()).finish()
    }
}

/// The future returned by [`ChannelWriter::wait_to_write_async`].
#[must_use = "futures do nothing unless awaited"]
pub struct WaitToWriteAsync<'a, T> {
    shared: &'a Shared<T>,
    key: Option<Key>,
}

impl<T> Future for WaitToWriteAsync<'_, T> {
    type Output = Result<bool>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<bool>> {
        let this = self.get_mut();
        this.shared.poll_wait_to_write(&mut this.key, cx)
    }
}

impl<T> Drop for WaitToWriteAsync<'_, T> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.shared.lock().write_waiters.remove(key);
        }
    }
}

impl<T> fmt::Debug for WaitToWriteAsync<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitToWriteAsync").finish_non_exhaustive()
    }
}

/// The stream returned by [`ChannelReader::read_all_async`]: yields
/// `Ok(item)` for each item, then `Err(error)` once if the channel was
/// completed with an error, then ends.
#[must_use = "streams do nothing unless polled"]
pub struct ReadAllAsync<T> {
    reader: ChannelReader<T>,
    key: Option<Key>,
    done: bool,
}

impl<T> futures_core::Stream for ReadAllAsync<T> {
    type Item = Result<T>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<T>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        // Like .NET's ReadAllAsync: wait-to-read (every waiter is woken) then
        // try-read, so a stream that stops being polled never holds on to a
        // wake-up another reader needs.
        let shared = &this.reader.shared;
        let mut after = shared.after_unlock();
        let mut state = shared.lock();
        if let Some(k) = this.key.take() {
            state.read_waiters.remove(k);
        }
        if let Some(item) = shared.take_locked(&mut state, &mut after.wake) {
            return Poll::Ready(Some(Ok(item)));
        }
        match &state.completion {
            Completion::Completed(error) => {
                this.done = true;
                Poll::Ready(error.clone().map(Err))
            }
            Completion::Open => {
                this.key = Some(state.read_waiters.push_back(cx.waker().clone()));
                Poll::Pending
            }
        }
    }
}

impl<T> futures_core::FusedStream for ReadAllAsync<T> {
    fn is_terminated(&self) -> bool {
        self.done
    }
}

impl<T> Drop for ReadAllAsync<T> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.reader.shared.lock().read_waiters.remove(key);
        }
    }
}

impl<T> fmt::Debug for ReadAllAsync<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadAllAsync").field("done", &self.done).finish()
    }
}

/// Backs [`ChannelReader::completion`].
struct CompletionSource<T> {
    shared: Arc<Shared<T>>,
    key: Option<Key>,
}

impl<T> CompletionSource<T> {
    fn status_locked(state: &State<T>) -> TaskStatus {
        match &state.completion {
            Completion::Completed(_) if !state.items.is_empty() => TaskStatus::WaitingForActivation,
            Completion::Open => TaskStatus::WaitingForActivation,
            Completion::Completed(None) => TaskStatus::RanToCompletion,
            Completion::Completed(Some(e)) if e.is(&ExceptionKind::OperationCanceledException) => TaskStatus::Canceled,
            Completion::Completed(Some(_)) => TaskStatus::Faulted,
        }
    }
}

impl<T: Send> TaskSource<()> for CompletionSource<T> {
    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let mut state = this.shared.lock();
        if let Some(k) = this.key.take() {
            state.completion_waiters.remove(k);
        }
        if Self::status_locked(&state).is_completed() {
            return Poll::Ready(());
        }
        this.key = Some(state.completion_waiters.push_back(cx.waker().clone()));
        Poll::Pending
    }

    fn status(&self) -> TaskStatus {
        Self::status_locked(&self.shared.lock())
    }

    fn take_result(self: Pin<&mut Self>) -> (TaskStatus, Result<()>) {
        let state = self.shared.lock();
        let status = Self::status_locked(&state);
        match &state.completion {
            Completion::Completed(Some(e)) => (status, Err(e.clone())),
            _ => (status, Ok(())),
        }
    }
}

impl<T> Drop for CompletionSource<T> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.shared.lock().completion_waiters.remove(key);
        }
    }
}
