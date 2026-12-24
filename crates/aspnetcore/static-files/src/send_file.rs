//! `SendFileResponseExtensions`, and the reading of files behind it.

use bytes::Bytes;
use rustnet_aspnetcore_http::HttpResponse;
use rustnet_extensions_file_providers::IFileInfo;
use rustnet_system::{DateTimeOffset, Exception, Result};
use std::fs::File;
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// How much is read at a time. Reads go to the blocking thread pool, but for
/// what Linux has in memory already (see [`Reader::read_cached`]).
const CHUNK: u64 = 64 * 1024;

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

enum Source {
    Path(PathBuf),
    File(Arc<dyn IFileInfo>),
}

/// An open file and what to read of it.
struct Reader {
    file: Content,
    position: u64,
    remaining: u64,
    changed: bool,
}

enum Content {
    Disk(File),
    Stream(Box<dyn ReadSeek>),
}

impl Reader {
    /// `count` bytes from `offset`, or all of them.
    fn open_range(source: Source, offset: u64, count: Option<u64>) -> Result<Self> {
        let (file, length) = match source {
            Source::Path(path) => {
                let file = File::open(path)?;
                let length = file.metadata()?.len();
                (Content::Disk(file), length)
            }
            Source::File(file) if file.exists() => (open_stream(&*file, offset)?, file.length()),
            Source::File(file) => {
                return Err(Exception::file_not_found(format!("The file {} does not exist.", file.name())));
            }
        };
        let available = length.checked_sub(offset);
        let Some(length) = available.filter(|available| count.is_none_or(|count| count <= *available)) else {
            return Err(Exception::argument_out_of_range(
                if available.is_none() { "offset" } else { "count" },
                format!("The range is outside the file, which has {length} bytes."),
            ));
        };
        Ok(Self { file, position: offset, remaining: count.unwrap_or(length), changed: false })
    }

    /// Reads the next piece, which may block. Empty at the end of the file.
    fn read(&mut self) -> Result<Bytes> {
        let size = self.remaining.min(CHUNK);
        let mut chunk = Vec::with_capacity(size as usize);
        match &mut self.file {
            Content::Disk(file) => {
                file.seek(SeekFrom::Start(self.position))?;
                file.take(size).read_to_end(&mut chunk)?;
            }
            Content::Stream(stream) => _ = stream.take(size).read_to_end(&mut chunk)?,
        }
        Ok(self.advance(chunk))
    }

    /// Reads as much of the next piece as the page cache has, without
    /// blocking. `None` when that is nothing, which can mean anything: Linux
    /// 5.9 and 5.10 also say so (as "end of file") when they shouldn't.
    #[cfg(target_os = "linux")]
    fn read_cached(&mut self) -> Option<Bytes> {
        use rustix::io::{ReadWriteFlags, preadv2};
        let Content::Disk(file) = &self.file else { return None };
        let mut chunk = vec![0; self.remaining.min(CHUNK) as usize];
        let buffers = &mut [std::io::IoSliceMut::new(&mut chunk)];
        let read = preadv2(file, buffers, self.position, ReadWriteFlags::NOWAIT).ok().filter(|read| *read > 0)?;
        chunk.truncate(read);
        Some(self.advance(chunk))
    }

    #[cfg(not(target_os = "linux"))]
    fn read_cached(&mut self) -> Option<Bytes> {
        None
    }

    fn advance(&mut self, chunk: Vec<u8>) -> Bytes {
        self.position += chunk.len() as u64;
        self.remaining -= chunk.len() as u64;
        chunk.into()
    }

    /// The next piece, from memory if possible.
    async fn next(mut self) -> Result<(Self, Bytes)> {
        if let Some(chunk) = self.read_cached() {
            return Ok((self, chunk));
        }
        blocking(move || {
            let chunk = self.read()?;
            Ok((self, chunk))
        })
        .await
    }
}

fn open_stream(file: &dyn IFileInfo, start: u64) -> Result<Content> {
    let mut stream = file.create_read_stream()?;
    if start > 0 {
        stream.seek(SeekFrom::Start(start))?;
    }
    Ok(Content::Stream(Box::new(stream)))
}

/// Whether an open file is the one that `info` describes, not another that
/// has replaced it since.
fn is_same(file: &File, info: &dyn IFileInfo) -> Result<bool> {
    let metadata = file.metadata()?;
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let expected = info.last_modified().ticks() - DateTimeOffset::UNIX_EPOCH.ticks();
    Ok(metadata.len() == info.length()
        && modified.is_none_or(|modified| modified.as_nanos() / 100 == expected.max(0) as u128))
}

/// An open file, whose first piece has been read. Opening it fails before
/// anything has been sent, while the response can still be an error.
pub(crate) struct FileContent {
    reader: Reader,
    first: Bytes,
}

impl FileContent {
    /// Opens `length` bytes of `info` from `start`.
    pub async fn open(info: Arc<dyn IFileInfo>, start: u64, length: u64) -> Result<Self> {
        let source = match info.physical_path() {
            Some(path) => Source::Path(path.to_owned()),
            None => Source::File(info.clone()),
        };
        Self::open_source(source, move |source| {
            let (file, changed) = match source {
                Source::Path(path) => {
                    let file = File::open(path)?;
                    let changed = !is_same(&file, &*info)?;
                    (Content::Disk(file), changed)
                }
                Source::File(file) => (open_stream(&*file, start)?, false),
            };
            Ok(Reader { file, position: start, remaining: length, changed })
        })
        .await
    }

    /// Whether the file on disk isn't the one that was looked up any more.
    pub fn has_changed(&self) -> bool {
        self.reader.changed
    }

    async fn open_source(source: Source, open: impl FnOnce(Source) -> Result<Reader> + Send + 'static) -> Result<Self> {
        let (reader, first) = if cfg!(target_os = "linux") && matches!(source, Source::Path(_)) {
            // Opened here, as in .NET: it was looked up here a moment ago.
            open(source)?.next().await?
        } else {
            blocking(move || {
                let mut reader = open(source)?;
                let first = reader.read()?;
                Ok((reader, first))
            })
            .await?
        };
        Ok(Self { reader, first })
    }

    /// Writes it all to `response`. Stops early if the file ends early or
    /// the client disconnects.
    pub async fn send(self, response: &HttpResponse) -> Result<()> {
        let Self { mut reader, first } = self;
        let mut ended = first.is_empty();
        response.write_bytes_async(first).await?;
        while reader.remaining > 0 && !ended {
            if response.http_context().request_aborted().is_cancellation_requested() {
                return Ok(());
            }
            let chunk;
            (reader, chunk) = reader.next().await?;
            // Neither a read from memory nor a write that is discarded
            // (HEAD) waits for anything.
            tokio::task::yield_now().await;
            ended = chunk.is_empty();
            response.write_bytes_async(chunk).await?;
        }
        Ok(())
    }
}

/// Runs `work` where it may block.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) => match error.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(Exception::operation_canceled()),
        },
    }
}

/// `SendFileResponseExtensions`: writes files to a response body.
///
/// ```
/// use rustnet_aspnetcore_http::HttpContext;
/// use rustnet_aspnetcore_static_files::*;
///
/// async fn report(context: HttpContext) -> rustnet_system::Result<()> {
///     context.response().set_content_type("application/pdf")?;
///     context.response().send_file_async("/srv/reports/latest.pdf").await
/// }
/// ```
///
/// The file is opened before the response starts, so a missing file is an
/// error the pipeline can still handle. The response has no `Content-Length`
/// unless you set it.
pub trait SendFileResponseExtensions {
    /// `SendFileAsync(fileName)`: writes the file at a path on disk. Don't
    /// build the path from the request.
    fn send_file_async(&self, path: impl AsRef<Path> + Send) -> impl Future<Output = Result<()>> + Send {
        self.send_file_range_async(path, 0, None)
    }

    /// `SendFileAsync(fileName, offset, count)`: writes `count` bytes, or
    /// the rest of the file, from `offset`.
    fn send_file_range_async(
        &self,
        path: impl AsRef<Path> + Send,
        offset: u64,
        count: Option<u64>,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `SendFileAsync(file, offset, count)`: writes a file of an
    /// [`IFileProvider`](crate::IFileProvider).
    fn send_file_info_async(
        &self,
        file: Arc<dyn IFileInfo>,
        offset: u64,
        count: Option<u64>,
    ) -> impl Future<Output = Result<()>> + Send;
}

impl SendFileResponseExtensions for HttpResponse {
    fn send_file_range_async(
        &self,
        path: impl AsRef<Path> + Send,
        offset: u64,
        count: Option<u64>,
    ) -> impl Future<Output = Result<()>> + Send {
        send(self, Source::Path(path.as_ref().to_owned()), offset, count)
    }

    fn send_file_info_async(
        &self,
        file: Arc<dyn IFileInfo>,
        offset: u64,
        count: Option<u64>,
    ) -> impl Future<Output = Result<()>> + Send {
        send(self, Source::File(file), offset, count)
    }
}

async fn send(response: &HttpResponse, source: Source, offset: u64, count: Option<u64>) -> Result<()> {
    FileContent::open_source(source, move |source| Reader::open_range(source, offset, count))
        .await?
        .send(response)
        .await
}
