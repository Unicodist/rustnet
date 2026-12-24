//! The asynchronous members of `TextReader` and `TextWriter`.
//!
//! They are traits of their own because a [`StreamReader`](crate::StreamReader)
//! also works over plain `std::io::Read` values, which only block.

use crate::io_future::Cooperate;
use crate::{IoFuture, TextReader, TextWriter};
use rustnet_system::Result;
use rustnet_threading::CancellationToken;
use std::fmt::{self, Display};

/// The asynchronous members of `System.IO.TextReader`.
///
/// Implemented by [`StreamReader`](crate::StreamReader) over any
/// [`Stream`](crate::Stream), and by [`StringReader`](crate::StringReader).
///
/// Dropping (or canceling) a line read before it completes loses no text: the
/// next read starts at the same place. That makes `read_line_async` safe to
/// use in a `select`.
pub trait AsyncTextReader: TextReader {
    /// `ReadLineAsync()`: the next line without its terminator, or `None` at
    /// the end.
    fn read_line_async(&mut self) -> IoFuture<'_, Option<String>>
    where
        Self: Send,
    {
        IoFuture::new(async move {
            let mut line = String::new();
            Ok(self.read_line_into_async(&mut line).await?.then_some(line))
        })
    }

    /// `ReadLineAsync(cancellationToken)`
    fn read_line_async_with_token(&mut self, token: &CancellationToken) -> IoFuture<'_, Option<String>>
    where
        Self: Send,
    {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.read_line_async().with_token(token)
    }

    /// Appends the next line to `line`, returning `false` at the end. Lets a
    /// loop reuse one buffer, like [`read_line_into`](TextReader::read_line_into).
    fn read_line_into_async<'a>(&'a mut self, line: &'a mut String) -> IoFuture<'a, bool>;

    /// `ReadAsync(buffer)`: appends between 1 and `count` characters to
    /// `buffer`, whatever is available first, and returns how many. 0 means
    /// the end (or `count` is 0).
    fn read_async<'a>(&'a mut self, buffer: &'a mut String, count: usize) -> IoFuture<'a, usize>;

    /// `ReadAsync(buffer, cancellationToken)`
    fn read_async_with_token<'a>(
        &'a mut self,
        buffer: &'a mut String,
        count: usize,
        token: &CancellationToken,
    ) -> IoFuture<'a, usize> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.read_async(buffer, count).with_token(token)
    }

    /// `ReadBlockAsync(buffer)`: appends `count` characters to `buffer`,
    /// fewer only at the end, and returns how many. Characters appended
    /// before a cancellation stay in `buffer`.
    fn read_block_async<'a>(&'a mut self, buffer: &'a mut String, count: usize) -> IoFuture<'a, usize>
    where
        Self: Send,
    {
        IoFuture::new(async move {
            let mut total = 0;
            let mut cooperate = Cooperate::default();
            while total < count {
                cooperate.step().await;
                match self.read_async(buffer, count - total).await? {
                    0 => break,
                    n => total += n,
                }
            }
            Ok(total)
        })
    }

    /// `ReadBlockAsync(buffer, cancellationToken)`
    fn read_block_async_with_token<'a>(
        &'a mut self,
        buffer: &'a mut String,
        count: usize,
        token: &CancellationToken,
    ) -> IoFuture<'a, usize>
    where
        Self: Send,
    {
        self.read_block_async(buffer, count).with_token(token)
    }

    /// `ReadToEndAsync()`: everything that is left. If it is canceled or
    /// dropped, the text read so far is lost, as in .NET.
    fn read_to_end_async(&mut self) -> IoFuture<'_, String>;

    /// `ReadToEndAsync(cancellationToken)`
    fn read_to_end_async_with_token(&mut self, token: &CancellationToken) -> IoFuture<'_, String> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.read_to_end_async().with_token(token)
    }
}

/// The asynchronous members of `System.IO.TextWriter`.
///
/// Implemented by [`StreamWriter`](crate::StreamWriter) over any
/// [`Stream`](crate::Stream), and by [`StringWriter`](crate::StringWriter).
///
/// Values are formatted when the method is called, and awaiting it writes the
/// buffer out if it is full. End with [`flush_async`](Self::flush_async), or
/// with `dispose_async`, which ignores errors. Dropping a writer that still
/// has buffered text writes it synchronously.
///
/// Canceling or dropping a call that is writing the buffer out may lose
/// buffered text, as in .NET.
pub trait AsyncTextWriter: TextWriter {
    /// `WriteAsync(string)`: writes text as is.
    fn write_str_async<'a>(&'a mut self, value: &'a str) -> IoFuture<'a, ()>;

    /// `WriteAsync(ReadOnlyMemory<char>, cancellationToken)`
    fn write_str_async_with_token<'a>(&'a mut self, value: &'a str, token: &CancellationToken) -> IoFuture<'a, ()> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.write_str_async(value).with_token(token)
    }

    /// `WriteAsync(format, args)`: the target of [`write_async!`](crate::write_async).
    fn write_fmt_async(&mut self, args: fmt::Arguments<'_>) -> IoFuture<'_, ()>;

    /// `WriteAsync(char)`
    fn write_char_async(&mut self, value: char) -> IoFuture<'_, ()> {
        self.write_fmt_async(format_args!("{value}"))
    }

    /// `WriteAsync(value)`: writes the `Display` form of any value.
    fn write_async<T: Display>(&mut self, value: T) -> IoFuture<'_, ()>
    where
        Self: Sized,
    {
        self.write_fmt_async(format_args!("{value}"))
    }

    /// `WriteLineAsync(value)`: writes the value and then
    /// [`new_line`](TextWriter::new_line).
    fn write_line_async<T: Display>(&mut self, value: T) -> IoFuture<'_, ()>
    where
        Self: Sized,
    {
        let new_line = self.new_line().to_owned();
        self.write_fmt_async(format_args!("{value}{new_line}"))
    }

    /// `WriteLineAsync(ReadOnlyMemory<char>, cancellationToken)`
    fn write_line_async_with_token<T: Display>(&mut self, value: T, token: &CancellationToken) -> IoFuture<'_, ()>
    where
        Self: Sized,
    {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.write_line_async(value).with_token(token)
    }

    /// `WriteLineAsync()`: writes just the line terminator.
    fn write_line_empty_async(&mut self) -> IoFuture<'_, ()>;

    /// `FlushAsync()`: pushes buffered text to the underlying device.
    fn flush_async(&mut self) -> IoFuture<'_, ()>;

    /// `FlushAsync(cancellationToken)`. After a cancellation, the buffered
    /// text may have been written in part, as in .NET.
    fn flush_async_with_token(&mut self, token: &CancellationToken) -> IoFuture<'_, ()> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.flush_async().with_token(token)
    }
}

/// `await writer.WriteAsync($"...")`: formats like `write!`, asynchronously.
///
/// Prefer this (and [`write_line_async!`](crate::write_line_async)) to passing `format_args!(...)` to
/// a method: a `format_args!` value lives until the end of the `await`, and
/// because it is not `Send`, the surrounding code could then not run in a
/// `Task`. The [`AsyncTextWriter`] trait must be in scope.
///
/// ```
/// use rustnet_io::{AsyncTextWriter, StringWriter, write_async, write_line_async};
/// use rustnet_threading::Task;
///
/// # Task::run(async {
/// let mut writer = StringWriter::new();
/// let (id, name) = (7, "Ada");
/// write_async!(writer, "{id}: ").await?;
/// write_line_async!(writer, "{name:>5}").await?;
/// assert_eq!(writer.as_str(), format!("7:   Ada{}", rustnet_io::NEW_LINE));
/// # Ok(()) }).result().unwrap();
/// ```
#[macro_export]
macro_rules! write_async {
    ($writer:expr, $($arg:tt)+) => {{
        let future = $writer.write_fmt_async(::core::format_args!($($arg)+));
        future
    }};
}

/// `await writer.WriteLineAsync($"...")`: like [`write_async!`](crate::write_async), followed by
/// the writer's [`new_line`](TextWriter::new_line).
#[macro_export]
macro_rules! write_line_async {
    ($writer:expr) => {
        $writer.write_line_empty_async()
    };
    ($writer:expr, $($arg:tt)+) => {{
        let future = $writer.write_line_async(::core::format_args!($($arg)+));
        future
    }};
}

// Both traits work as `dyn`, like the .NET base classes.
const _: fn(&mut (dyn AsyncTextReader + Send)) -> IoFuture<'_, Option<String>> = |r| r.read_line_async();
const _: fn(&mut dyn AsyncTextWriter) -> Result<()> = |w| w.flush();
