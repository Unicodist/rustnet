//! The asynchronous stream members of `JsonSerializer`.

use crate::async_enumerable::{DeserializeAsyncEnumerable, READS_PER_TURN};
use crate::ser::ArrayWriter;
use crate::serializer::without_byte_order_mark;
use crate::{JsonSerializer, JsonSerializerOptions};
use futures_core::Stream as AsyncStream;
use rustnet_io::{IoFuture, Stream};
use rustnet_system::{Exception, Result};
use rustnet_threading::Task;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

/// Members for the streams of `rustnet-io`. They need the `threading`
/// feature. For the overloads with a `CancellationToken`, add
/// `.with_token(&token)`:
///
/// ```
/// use rustnet_io::MemoryStream;
/// use rustnet_text_json::JsonSerializer;
/// use rustnet_threading::{CancellationTokenSource, Task};
///
/// # Task::run(async {
/// let cts = CancellationTokenSource::new();
/// let mut stream = MemoryStream::new();
/// JsonSerializer::serialize_async(&mut stream, &[1, 2]).with_token(&cts.token()).await?;
/// assert_eq!(stream.to_array(), b"[1,2]");
/// # Ok(()) }).result().unwrap();
/// ```
impl JsonSerializer {
    /// `JsonSerializer.SerializeAsync(utf8Json, value)`
    ///
    /// The text is made at once, before the method returns, and held in
    /// memory until it has been written. For a sequence that is too long for
    /// that, use [`serialize_async_enumerable`](Self::serialize_async_enumerable).
    /// As in .NET, the stream isn't flushed.
    pub fn serialize_async<'a, T: Serialize + ?Sized>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        value: &T,
    ) -> IoFuture<'a, ()> {
        Self::serialize_async_with_options(utf8_json, value, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.SerializeAsync(utf8Json, value, options)`
    pub fn serialize_async_with_options<'a, T: Serialize + ?Sized>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        value: &T,
        options: &JsonSerializerOptions,
    ) -> IoFuture<'a, ()> {
        match options.check_buffer_size().and_then(|()| Self::serialize_with_options(value, options)) {
            Ok(json) => IoFuture::new(async move { utf8_json.write_async(json.as_bytes()).await }),
            Err(error) => IoFuture::from_exception(error),
        }
    }

    /// `JsonSerializer.SerializeAsync(utf8Json, value)` for a value that is an
    /// `IAsyncEnumerable<T>`: writes an array, element by element.
    ///
    /// Only as much text as
    /// [`default_buffer_size`](JsonSerializerOptions::default_buffer_size)
    /// and one more element is held in memory. What there is is also written
    /// when the next element isn't there yet, so that whoever reads the
    /// stream gets the elements as they come.
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_linq_async::prelude::*;
    /// use rustnet_text_json::JsonSerializer;
    ///
    /// # rustnet_threading::Task::run(async {
    /// let squares = AsyncEnumerable::range(1, 3).select(|n| n * n);
    /// let mut stream = MemoryStream::new();
    /// JsonSerializer::serialize_async_enumerable(&mut stream, squares).await?;
    /// assert_eq!(stream.to_array(), b"[1,4,9]");
    /// # Ok(()) }).result().unwrap();
    /// ```
    pub fn serialize_async_enumerable<'a, T: Serialize>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        values: impl AsyncStream<Item = T> + Send + 'a,
    ) -> IoFuture<'a, ()> {
        Self::serialize_async_enumerable_with_options(utf8_json, values, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.SerializeAsync(utf8Json, value, options)` for a value
    /// that is an `IAsyncEnumerable<T>`
    pub fn serialize_async_enumerable_with_options<'a, T: Serialize>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        values: impl AsyncStream<Item = T> + Send + 'a,
        options: &JsonSerializerOptions,
    ) -> IoFuture<'a, ()> {
        write_elements(utf8_json, values, |value, writer, options| write_element(&value, writer, options), options)
    }

    /// Like [`serialize_async_enumerable`](Self::serialize_async_enumerable),
    /// for a sequence that can fail, such as a database query. Its first
    /// error ends the array in the middle and is returned, like an exception
    /// that an `IAsyncEnumerable<T>` throws.
    pub fn try_serialize_async_enumerable<'a, T: Serialize>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        values: impl AsyncStream<Item = Result<T>> + Send + 'a,
    ) -> IoFuture<'a, ()> {
        Self::try_serialize_async_enumerable_with_options(utf8_json, values, &JsonSerializerOptions::new())
    }

    /// [`try_serialize_async_enumerable`](Self::try_serialize_async_enumerable)
    /// with options
    pub fn try_serialize_async_enumerable_with_options<'a, T: Serialize>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        values: impl AsyncStream<Item = Result<T>> + Send + 'a,
        options: &JsonSerializerOptions,
    ) -> IoFuture<'a, ()> {
        write_elements(utf8_json, values, |value, writer, options| write_element(&value?, writer, options), options)
    }

    /// `JsonSerializer.DeserializeAsync<T>(utf8Json)`: reads the stream to its
    /// end. A byte order mark is skipped.
    ///
    /// The text is held in memory until the value has been read. For a long
    /// array, use
    /// [`deserialize_async_enumerable`](Self::deserialize_async_enumerable).
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_text_json::JsonSerializer;
    ///
    /// # rustnet_threading::Task::run(async {
    /// let mut stream = MemoryStream::from(&b"[1, 2]"[..]);
    /// let numbers: Vec<i32> = JsonSerializer::deserialize_async(&mut stream).await?;
    /// assert_eq!(numbers, [1, 2]);
    /// # Ok(()) }).result().unwrap();
    /// ```
    pub fn deserialize_async<'a, T: DeserializeOwned + 'a>(
        utf8_json: &'a mut (impl Stream + ?Sized),
    ) -> IoFuture<'a, T> {
        Self::deserialize_async_with_options(utf8_json, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.DeserializeAsync<T>(utf8Json, options)`
    pub fn deserialize_async_with_options<'a, T: DeserializeOwned + 'a>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        options: &JsonSerializerOptions,
    ) -> IoFuture<'a, T> {
        if let Err(error) = options.check_for_reading() {
            return IoFuture::from_exception(error);
        }
        let options = options.clone();
        IoFuture::new(async move {
            let json = read_to_end(utf8_json, options.first_buffer_size()).await?;
            Self::read_utf8(without_byte_order_mark(&json), &options)
        })
    }

    /// `JsonSerializer.DeserializeAsyncEnumerable<T>(utf8Json)`: the elements
    /// of an array, as they come from the stream. Only the elements of the
    /// last piece that was read are held in memory.
    ///
    /// Takes the stream itself or a `&mut` to it.
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_linq_async::prelude::*;
    /// use rustnet_text_json::JsonSerializer;
    ///
    /// # rustnet_threading::Task::run(async {
    /// let stream = MemoryStream::from(&br#"["a", "b"]"#[..]);
    /// let mut names = JsonSerializer::deserialize_async_enumerable::<String>(stream);
    /// while let Some(name) = names.next_async().await {
    ///     println!("{}", name?);
    /// }
    /// # Ok(()) }).result().unwrap();
    /// ```
    pub fn deserialize_async_enumerable<'a, T: DeserializeOwned>(
        utf8_json: impl Stream + 'a,
    ) -> DeserializeAsyncEnumerable<'a, T> {
        Self::deserialize_async_enumerable_with_options(utf8_json, &JsonSerializerOptions::new())
    }

    /// `JsonSerializer.DeserializeAsyncEnumerable<T>(utf8Json, options)`
    pub fn deserialize_async_enumerable_with_options<'a, T: DeserializeOwned>(
        utf8_json: impl Stream + 'a,
        options: &JsonSerializerOptions,
    ) -> DeserializeAsyncEnumerable<'a, T> {
        DeserializeAsyncEnumerable::new(utf8_json, false, options)
    }

    /// `JsonSerializer.DeserializeAsyncEnumerable<T>(utf8Json, topLevelValues:
    /// true, options)`: the stream is not an array but one value after the
    /// other, with or without white space in between, such as JSON Lines.
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_linq_async::prelude::*;
    /// use rustnet_text_json::{JsonSerializer, JsonSerializerOptions};
    ///
    /// # rustnet_threading::Task::run(async {
    /// let lines = MemoryStream::from(&b"[1, 2]\n[3]\n"[..]);
    /// let options = JsonSerializerOptions::new();
    /// let rows = JsonSerializer::deserialize_async_enumerable_top_level_values::<Vec<i32>>(lines, &options);
    /// assert_eq!(rows.try_to_array_async().await?, [vec![1, 2], vec![3]]);
    /// # Ok(()) }).result().unwrap();
    /// ```
    pub fn deserialize_async_enumerable_top_level_values<'a, T: DeserializeOwned>(
        utf8_json: impl Stream + 'a,
        options: &JsonSerializerOptions,
    ) -> DeserializeAsyncEnumerable<'a, T> {
        DeserializeAsyncEnumerable::new(utf8_json, true, options)
    }
}

pub(crate) async fn read_to_end(stream: &mut (impl Stream + ?Sized), buffer_size: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0; buffer_size];
    let mut len = 0;
    let mut reads = 0;
    loop {
        if len == buffer.len() {
            buffer.resize(len * 2, 0);
        }
        match stream.read_async(&mut buffer[len..]).await? {
            0 => break,
            count => len += count,
        }
        reads += 1;
        if reads % READS_PER_TURN == 0 {
            Task::yield_().await;
        }
    }
    buffer.truncate(len);
    Ok(buffer)
}

fn write_element<T: Serialize>(value: &T, writer: &mut ArrayWriter, options: &JsonSerializerOptions) -> Result<()> {
    writer.element(value, options).map_err(|error| error.into_write_exception(options))
}

fn write_elements<'a, V>(
    stream: &'a mut (impl Stream + ?Sized),
    values: impl AsyncStream<Item = V> + Send + 'a,
    write: impl Fn(V, &mut ArrayWriter, &JsonSerializerOptions) -> Result<()> + Send + Sync + 'a,
    options: &JsonSerializerOptions,
) -> IoFuture<'a, ()> {
    let is_valid = options.check_buffer_size().and_then(|()| match options.write_indented {
        true => options.check_indentation(),
        false => Ok(()),
    });
    if let Err(error) = is_valid {
        return IoFuture::from_exception(error);
    }
    let options = options.clone();
    IoFuture::new(async move {
        let mut values = pin!(values);
        let mut writer = ArrayWriter::new();
        let mut turns = 0;
        loop {
            // Adds elements until there is something to write or the end.
            let is_end = poll_fn(|cx| {
                while writer.text().len() < options.default_buffer_size {
                    match values.as_mut().poll_next(cx) {
                        Poll::Ready(Some(value)) => {
                            if let Err(error) = write(value, &mut writer, &options) {
                                return Poll::Ready(Err(error));
                            }
                        }
                        Poll::Ready(None) => return Poll::Ready(Ok::<_, Exception>(true)),
                        Poll::Pending if writer.text().is_empty() => return Poll::Pending,
                        Poll::Pending => break,
                    }
                }
                Poll::Ready(Ok(false))
            })
            .await?;
            if is_end {
                writer.end(&options).map_err(|error| error.into_write_exception(&options))?;
            }
            stream.write_async(writer.text().as_bytes()).await?;
            if is_end {
                return Ok(());
            }
            writer.clear();
            turns += 1;
            if turns % READS_PER_TURN == 0 {
                Task::yield_().await;
            }
        }
    })
}
