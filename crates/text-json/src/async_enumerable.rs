//! `JsonSerializer.DeserializeAsyncEnumerable`.

use crate::JsonSerializerOptions;
use crate::de::Deserializer;
use crate::error::{Code, Error, Segment, line_and_byte_after};
use crate::reader::Reader;
use crate::serializer::BYTE_ORDER_MARK;
use crate::value_scanner::ValueScanner;
use futures_core::Stream as AsyncStream;
use rustnet_io::Stream;
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, WhenCanceled};
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// After so many reads without waiting, other tasks get a turn.
pub(crate) const READS_PER_TURN: u32 = 32;

/// The elements of a JSON array in a stream, read as they come: the
/// `IAsyncEnumerable<T>` of
/// [`JsonSerializer::deserialize_async_enumerable`](crate::JsonSerializer::deserialize_async_enumerable).
///
/// It ends after the first error. The stream is read to its end, because
/// anything after the array is an error.
#[must_use = "nothing is read until it is polled"]
pub struct DeserializeAsyncEnumerable<'a, T> {
    input: Input<'a>,
    parser: Parser,
    /// What has been read, but not been asked for.
    elements: VecDeque<T>,
    error: Option<Exception>,
    token: CancellationToken,
    canceled: Option<WhenCanceled>,
}

enum Input<'a> {
    Idle(Source<'a>),
    Reading(Pin<Box<dyn Future<Output = (Source<'a>, Result<usize>)> + Send + 'a>>),
    /// The stream has ended or failed.
    Done,
}

struct Source<'a> {
    stream: Box<dyn Stream + 'a>,
    buffer: Vec<u8>,
    /// How much of the buffer has been read from the stream.
    len: usize,
    /// Nothing but a part of a byte order mark has been read.
    is_at_start: bool,
}

impl<'a> Source<'a> {
    async fn read(mut self) -> (Source<'a>, Result<usize>) {
        let result = self.stream.read_async(&mut self.buffer[self.len..]).await;
        (self, result)
    }

    /// Takes a byte order mark out. `false` if more bytes are needed to know
    /// whether there is one.
    fn skip_byte_order_mark(&mut self, is_final: bool) -> bool {
        if self.is_at_start {
            let bytes = &self.buffer[..self.len];
            if !is_final && bytes.len() < BYTE_ORDER_MARK.len() && BYTE_ORDER_MARK.starts_with(bytes) {
                return false;
            }
            if bytes.starts_with(BYTE_ORDER_MARK) {
                self.buffer.copy_within(BYTE_ORDER_MARK.len()..self.len, 0);
                self.len -= BYTE_ORDER_MARK.len();
            }
            self.is_at_start = false;
        }
        true
    }
}

impl<'a, T> DeserializeAsyncEnumerable<'a, T> {
    pub(crate) fn new(stream: impl Stream + 'a, top_level_values: bool, options: &JsonSerializerOptions) -> Self {
        let error = options.check_buffer_size().err();
        Self {
            input: match error {
                Some(_) => Input::Done,
                None => Input::Idle(Source {
                    stream: Box::new(stream),
                    buffer: vec![0; options.first_buffer_size()],
                    len: 0,
                    is_at_start: true,
                }),
            },
            parser: Parser::new(top_level_values, options),
            elements: VecDeque::new(),
            error,
            token: CancellationToken::none(),
            canceled: None,
        }
    }

    /// `DeserializeAsyncEnumerable(..., cancellationToken)`: once `token` is
    /// canceled, the next element is a `TaskCanceledException`, and the last
    /// one. Replaces an earlier token.
    pub fn with_token(mut self, token: &CancellationToken) -> Self {
        self.canceled = token.can_be_canceled().then(|| token.when_canceled());
        self.token = token.clone();
        self
    }

    fn fail(&mut self, error: Exception) {
        self.input = Input::Done;
        self.error = Some(error);
    }
}

// The future is boxed, and elements are only moved.
impl<T> Unpin for DeserializeAsyncEnumerable<'_, T> {}

impl<T: DeserializeOwned> AsyncStream for DeserializeAsyncEnumerable<'_, T> {
    type Item = Result<T>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<T>>> {
        let this = self.get_mut();
        let is_done = matches!(this.input, Input::Done) && this.elements.is_empty();
        if !is_done && this.token.is_cancellation_requested() {
            this.elements.clear();
            this.fail(Exception::task_canceled());
        }
        for _ in 0..READS_PER_TURN {
            if let Some(element) = this.elements.pop_front() {
                return Poll::Ready(Some(Ok(element)));
            }
            this.input = match std::mem::replace(&mut this.input, Input::Done) {
                Input::Done => return Poll::Ready(this.error.take().map(Err)),
                Input::Idle(mut source) => {
                    this.parser.make_room(&mut source);
                    Input::Reading(Box::pin(source.read()))
                }
                Input::Reading(mut reading) => match reading.as_mut().poll(cx) {
                    Poll::Pending => {
                        this.input = Input::Reading(reading);
                        if this.canceled.as_mut().is_some_and(|canceled| Pin::new(canceled).poll(cx).is_ready()) {
                            this.fail(Exception::task_canceled());
                            continue;
                        }
                        return Poll::Pending;
                    }
                    Poll::Ready((_, Err(error))) => {
                        this.fail(error);
                        continue;
                    }
                    Poll::Ready((mut source, Ok(count))) => {
                        source.len += count;
                        let is_final = count == 0;
                        if !source.skip_byte_order_mark(is_final) {
                            this.input = Input::Idle(source);
                            continue;
                        }
                        match this.parser.parse(&source.buffer[..source.len], is_final, &mut this.elements) {
                            Err(error) => {
                                this.fail(error);
                                continue;
                            }
                            Ok(()) if is_final => Input::Done,
                            Ok(()) => Input::Idle(source),
                        }
                    }
                },
            };
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let known = self.elements.len() + usize::from(self.error.is_some());
        (known, matches!(self.input, Input::Done).then_some(known))
    }
}

impl<T> fmt::Debug for DeserializeAsyncEnumerable<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeserializeAsyncEnumerable").field("elements_read", &self.parser.index).finish_non_exhaustive()
    }
}

/// Where in the text the parser is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Before the array.
    Start,
    Elements,
    /// After the array.
    End,
}

/// Reads the elements that a buffer has whole.
struct Parser {
    options: JsonSerializerOptions,
    top_level_values: bool,
    phase: Phase,
    scanner: ValueScanner,
    /// How much of the buffer is done with.
    position: usize,
    /// The line and byte at which the buffer begins.
    start: (usize, usize),
    /// How many elements have been read.
    index: usize,
}

impl Parser {
    fn new(top_level_values: bool, options: &JsonSerializerOptions) -> Self {
        Self {
            options: options.clone(),
            top_level_values,
            phase: if top_level_values { Phase::Elements } else { Phase::Start },
            scanner: ValueScanner::new(options, usize::from(!top_level_values)),
            position: 0,
            start: (0, 0),
            index: 0,
        }
    }

    /// Removes from the buffer what is done with. If the rest takes up more
    /// than half of the buffer, the buffer grows.
    fn make_room(&mut self, source: &mut Source<'_>) {
        self.start = line_and_byte_after(self.start, &source.buffer, self.position);
        source.buffer.copy_within(self.position..source.len, 0);
        source.len -= self.position;
        self.scanner.shift(self.position);
        self.position = 0;
        if source.len > source.buffer.len() / 2 {
            source.buffer.resize(source.buffer.len() * 2, 0);
        }
    }

    /// Adds the elements of `bytes` from `position` on to `elements`. If
    /// there is an error, it comes after them.
    fn parse<T: DeserializeOwned>(&mut self, bytes: &[u8], is_final: bool, elements: &mut VecDeque<T>) -> Result<()> {
        if self.is_ready(bytes) || is_final {
            self.read(bytes, is_final, elements)
                .map_err(|error| error.into_read_exception_after(self.start, bytes, &self.options))?;
        }
        if self.scanner.has_only_white_space() {
            self.position = self.scanner.offset();
        }
        Ok(())
    }

    /// Whether the reader can go on without coming to the end of the buffer.
    fn is_ready(&mut self, bytes: &[u8]) -> bool {
        match self.phase {
            Phase::Start => match self.scanner.skip_trivia(bytes) {
                // The bracket says if it is an array.
                Some(b'[' | b'{') => true,
                Some(_) => self.scanner.scan(bytes),
                None => false,
            },
            Phase::Elements => self.scanner.scan(bytes),
            Phase::End => self.scanner.skip_trivia(bytes).is_some(),
        }
    }

    /// Reads on until the buffer has no whole element anymore. The next one
    /// has to be ready.
    fn read<T: DeserializeOwned>(
        &mut self,
        bytes: &[u8],
        is_final: bool,
        elements: &mut VecDeque<T>,
    ) -> Result<(), Error> {
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            // An incomplete character at the end is no problem yet.
            Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
        };
        let options = self.options.clone();
        let depth = usize::from(!self.top_level_values && self.phase == Phase::Elements);
        let mut deserializer = Deserializer::resume(Reader::resume(text, self.position, depth, &options), &options);
        loop {
            // Between values, the scanner stops before the byte it found.
            let needed = self.scanner.offset() + usize::from(self.phase != Phase::Elements);
            if needed > text.len() && text.len() < bytes.len() {
                let error = Error::at(Code::Message("The JSON text is not valid UTF-8".into()), text.len());
                return Err(if self.phase == Phase::Elements { self.in_element(error) } else { error });
            }
            let is_end = self.read_next(&mut deserializer, is_final, elements).map_err(|error| {
                let error = error.or_at(deserializer.reader().position());
                if self.phase == Phase::Elements { self.in_element(error) } else { error }
            })?;
            self.position = deserializer.reader().position();
            self.scanner.restart(self.position, !self.top_level_values && self.index > 0);
            if is_end || !(self.is_ready(bytes) || is_final) {
                return Ok(());
            }
        }
    }

    fn in_element(&self, error: Error) -> Error {
        error.inside(Segment::Index(self.index))
    }

    /// Reads an element or what is around the elements. `true` at the end of
    /// the data.
    fn read_next<T: DeserializeOwned>(
        &mut self,
        deserializer: &mut Deserializer<'_, '_>,
        is_final: bool,
        elements: &mut VecDeque<T>,
    ) -> Result<bool, Error> {
        match self.phase {
            Phase::Start => match deserializer.reader().value_start()? {
                b'[' => {
                    deserializer.reader().begin("array")?;
                    self.phase = Phase::Elements;
                }
                // As in .NET, there are no elements.
                b'n' => {
                    deserializer.reader().literal("null")?;
                    self.phase = Phase::End;
                }
                _ => return Err(deserializer.not_an_array::<T>()),
            },
            Phase::Elements if self.top_level_values => {
                if deserializer.reader().peek()?.is_none() {
                    return Ok(true);
                }
                let start = deserializer.reader().position();
                let element = T::deserialize(&mut *deserializer)?;
                if deserializer.reader().position() == start {
                    // The type doesn't read anything: it would never end.
                    deserializer.reader().end_of_document()?;
                }
                elements.push_back(element);
                self.index += 1;
            }
            Phase::Elements => {
                if !deserializer.reader().next_element(self.index == 0)? {
                    self.phase = Phase::End;
                    return Ok(false);
                }
                let element = T::deserialize(&mut *deserializer)?;
                if is_final && deserializer.reader().is_at_cut_number() {
                    // The data ends where more digits could follow. Fails.
                    deserializer.reader().next_element(false)?;
                }
                elements.push_back(element);
                self.index += 1;
            }
            Phase::End => {
                deserializer.reader().end_of_document()?;
                return Ok(is_final);
            }
        }
        Ok(false)
    }
}
