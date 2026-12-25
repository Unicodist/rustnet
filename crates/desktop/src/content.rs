//! Where the application's pages come from.

use rustnet_system::Result;
use rustnet_threading::Task;
use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

/// The future of [`IContentProvider::get_content`].
pub type ContentFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<Cow<'static, [u8]>>>> + Send + 'a>>;

/// Finds the files of the application's pages. Set one with
/// [`DesktopApplicationBuilder::use_content`](crate::DesktopApplicationBuilder::use_content).
pub trait IContentProvider: Send + Sync + 'static {
    /// The file at `path`, such as `images/logo.png`, or `None` if there is
    /// none. The path is decoded and relative, and has no empty segments, no
    /// segment that starts with a dot, and no `\` or `:`.
    fn get_content<'a>(&'a self, path: &'a str) -> ContentFuture<'a>;

    /// The part of the file that `range` asks for, which is how players read
    /// audio and video. By default it is taken from the whole file; override
    /// it if a provider can read parts.
    fn get_content_range<'a>(&'a self, path: &'a str, range: ContentRange) -> ContentRangeFuture<'a> {
        Box::pin(async move {
            let Some(bytes) = self.get_content(path).await? else { return Ok(None) };
            let total_length = bytes.len() as u64;
            let Some((start, end)) = range.resolve(total_length) else {
                return Ok(Some(PartialContent { bytes: Cow::Borrowed(&[]), start: 0, total_length }));
            };
            // They are at most the length, which is a `usize`.
            let part = start as usize..end as usize;
            let bytes = match bytes {
                Cow::Borrowed(bytes) => Cow::Borrowed(&bytes[part]),
                Cow::Owned(bytes) => Cow::Owned(bytes[part].to_vec()),
            };
            Ok(Some(PartialContent { bytes, start, total_length }))
        })
    }
}

/// The future of [`IContentProvider::get_content_range`].
pub type ContentRangeFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<PartialContent>>> + Send + 'a>>;

/// A part of a file, for [`IContentProvider::get_content_range`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialContent {
    /// The bytes. Empty if the file ends before the range starts.
    pub bytes: Cow<'static, [u8]>,
    /// Where they are in the file.
    pub start: u64,
    /// The length of the whole file.
    pub total_length: u64,
}

/// Which bytes of a file a player asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContentRange {
    /// From a position, up to and including another one if there is one.
    From(u64, Option<u64>),
    /// The last bytes.
    Last(u64),
}

impl ContentRange {
    /// Longer parts are cut off, so that reading a video doesn't fill the
    /// memory. The player asks for the rest when it gets there.
    const MAX_LENGTH: u64 = 1024 * 1024;

    /// The start and the end (exclusive) in a file of `length` bytes, or
    /// `None` if the range is outside it.
    pub fn resolve(self, length: u64) -> Option<(u64, u64)> {
        let (start, end) = match self {
            Self::From(start, last) => (start, last.map_or(length, |last| last.saturating_add(1).min(length))),
            Self::Last(count) => (length.saturating_sub(count), length),
        };
        (start < end).then(|| (start, end.min(start + Self::MAX_LENGTH)))
    }

    /// Reads a `Range` header. Several ranges at once, which players don't
    /// use, count as none.
    pub(crate) fn parse(header: &str) -> Option<Self> {
        // `parse` would accept a plus sign.
        let number = |text: &str| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok()).flatten();
        let (first, last) = header.strip_prefix("bytes=")?.split_once('-')?;
        match (first, last) {
            ("", count) => number(count).map(Self::Last),
            (first, "") => number(first).map(|first| Self::From(first, None)),
            (first, last) => {
                let (first, last) = (number(first)?, number(last)?);
                (first <= last).then_some(Self::From(first, Some(last)))
            }
        }
    }
}

/// Files that are compiled into the executable, so that they load without
/// touching the disk and nobody can change them. Made with
/// [`embedded_content!`](crate::embedded_content).
#[derive(Clone, Copy)]
pub struct EmbeddedContent {
    files: &'static [(&'static str, &'static [u8])],
}

impl EmbeddedContent {
    /// Serves `files`, pairs of a path such as `images/logo.png` and its
    /// bytes.
    pub const fn new(files: &'static [(&'static str, &'static [u8])]) -> Self {
        Self { files }
    }
}

impl IContentProvider for EmbeddedContent {
    fn get_content<'a>(&'a self, path: &'a str) -> ContentFuture<'a> {
        let file = self.files.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes));
        Box::pin(std::future::ready(Ok(file)))
    }
}

impl fmt::Debug for EmbeddedContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.files.iter().map(|(name, _)| name)).finish()
    }
}

/// Compiles files of the crate into the executable, as an
/// [`EmbeddedContent`]: a folder next to `Cargo.toml`, and files in it.
///
/// ```ignore
/// builder.use_content(embedded_content!("wwwroot": "index.html", "app.js", "images/logo.png"));
/// ```
#[macro_export]
macro_rules! embedded_content {
    ($folder:literal : $($file:literal),+ $(,)?) => {
        $crate::EmbeddedContent::new(&[
            $(($file, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $folder, "/", $file)))),+
        ])
    };
}

/// The files in a folder. Anything outside it is not served, also not through
/// symbolic links.
#[derive(Debug, Clone)]
pub struct DirectoryContent {
    root: Arc<Path>,
}

impl DirectoryContent {
    /// Serves the files in `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into().into() }
    }

    fn find(root: &Path, path: &str) -> std::io::Result<PathBuf> {
        let root = root.canonicalize()?;
        let file = path.split('/').fold(root.clone(), |file, segment| file.join(segment)).canonicalize()?;
        if !file.starts_with(&root) || !file.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Ok(file)
    }

    fn read_range(root: &Path, path: &str, range: ContentRange) -> std::io::Result<PartialContent> {
        let mut file = File::open(Self::find(root, path)?)?;
        let total_length = file.metadata()?.len();
        let (start, end) = range.resolve(total_length).unwrap_or((0, 0));
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::with_capacity((end - start) as usize);
        file.take(end - start).read_to_end(&mut bytes)?;
        Ok(PartialContent { bytes: Cow::Owned(bytes), start, total_length })
    }
}

impl IContentProvider for DirectoryContent {
    fn get_content<'a>(&'a self, path: &'a str) -> ContentFuture<'a> {
        let (root, path) = (self.root.clone(), path.to_owned());
        Box::pin(Task::run_blocking(move || {
            found(Self::find(&root, &path).and_then(std::fs::read)).map(|bytes| bytes.map(Cow::Owned))
        }))
    }

    fn get_content_range<'a>(&'a self, path: &'a str, range: ContentRange) -> ContentRangeFuture<'a> {
        let (root, path) = (self.root.clone(), path.to_owned());
        Box::pin(Task::run_blocking(move || found(Self::read_range(&root, &path, range))))
    }
}

fn found<T>(result: std::io::Result<T>) -> Result<Option<T>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if matches!(error.kind(), NotFound | NotADirectory) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The path that a URL's path asks for, or `None` if it isn't one that a
/// provider should see.
pub(crate) fn content_path(url_path: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(url_path.strip_prefix('/')?).decode_utf8().ok()?;
    let mut path = decoded.into_owned();
    if path.is_empty() || path.ends_with('/') {
        path.push_str("index.html");
    }
    path.split('/').all(is_safe_segment).then_some(path)
}

fn is_safe_segment(segment: &str) -> bool {
    // A colon starts a drive or an alternate stream on Windows, which also
    // ignores dots and spaces at the end.
    !segment.is_empty()
        && !segment.starts_with('.')
        && !segment.ends_with(['.', ' '])
        && !segment.contains(['\\', ':'])
        && !segment.contains(char::is_control)
}

pub(crate) fn content_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "text/xml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_content() {
        assert_eq!(content_path("/").as_deref(), Some("index.html"));
        assert_eq!(content_path("/docs/").as_deref(), Some("docs/index.html"));
        assert_eq!(content_path("/a%20b/c%C3%A9.js").as_deref(), Some("a b/cé.js"));
        for path in [
            "",
            "a",
            "//etc/passwd",
            "/../x",
            "/a/../../x",
            "/%2e%2e/x",
            "/..%2fx",
            "/a%2f..%2f..%2fx",
            "/..%5cx",
            "/a\\b",
            "/C:/x",
            "/x.txt::$DATA",
            "/.env",
            "/a/.git/config",
            "/x%00.html",
            "/a//b",
            "/x.",
            "/x%20",
            "/%ff",
        ] {
            assert_eq!(content_path(path), None, "{path}");
        }
    }

    #[test]
    fn ranges_are_read_as_players_write_them() {
        use ContentRange::{From, Last};
        assert_eq!(ContentRange::parse("bytes=0-"), Some(From(0, None)));
        assert_eq!(ContentRange::parse("bytes=5-9"), Some(From(5, Some(9))));
        assert_eq!(ContentRange::parse("bytes=-3"), Some(Last(3)));
        for header in ["", "bytes", "bytes=", "bytes=x-", "bytes=9-5", "bytes=+1-2", "bytes=0-1,3-4", "items=0-1"] {
            assert_eq!(ContentRange::parse(header).and_then(|range| range.resolve(10)), None, "{header}");
        }
        assert_eq!(From(5, Some(u64::MAX)).resolve(10), Some((5, 10)));
        assert_eq!(From(10, None).resolve(10), None);
        assert_eq!(Last(20).resolve(10), Some((0, 10)));
        assert_eq!(Last(0).resolve(10), None);
        assert_eq!(From(0, None).resolve(0), None);
        assert_eq!(From(1, None).resolve(1 << 40), Some((1, 1 + ContentRange::MAX_LENGTH)));
    }

    #[test]
    fn providers_read_the_same_parts() {
        static FILES: &[(&str, &[u8])] = &[("a.txt", b"0123456789")];
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.txt"), "0123456789").unwrap();
        for range in [ContentRange::From(2, Some(4)), ContentRange::Last(3), ContentRange::From(10, None)] {
            let (directory, embedded) = (DirectoryContent::new(folder.path()), EmbeddedContent::new(FILES));
            let parts = Task::run(async move {
                Ok((
                    directory.get_content_range("a.txt", range).await?,
                    embedded.get_content_range("a.txt", range).await?,
                ))
            });
            let (directory, embedded) = parts.result().unwrap();
            assert_eq!(directory, embedded);
            let part = embedded.unwrap();
            assert_eq!(part.total_length, 10);
            let expected: &[u8] = match range {
                ContentRange::From(2, _) => b"234",
                ContentRange::Last(_) => b"789",
                _ => b"",
            };
            assert_eq!(&*part.bytes, expected);
        }
    }

    #[test]
    fn directories_serve_only_their_own_files() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("wwwroot");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.txt"), "a").unwrap();
        std::fs::write(folder.path().join("secret.txt"), "secret").unwrap();
        let content = DirectoryContent::new(&root);
        let get = |path: &'static str| {
            let content = content.clone();
            Task::run(async move { content.get_content(path).await }).result().unwrap()
        };
        assert_eq!(get("sub/a.txt").as_deref(), Some(&b"a"[..]));
        assert_eq!(get("sub"), None);
        assert_eq!(get("missing.txt"), None);
        assert_eq!(get("sub/a.txt/b"), None);
        // `content_path` refuses these; the provider doesn't rely on it.
        assert_eq!(get("../secret.txt"), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.path().join("secret.txt"), root.join("link.txt")).unwrap();
            assert_eq!(get("link.txt"), None);
        }
    }
}
