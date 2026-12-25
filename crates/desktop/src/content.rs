//! Where the application's pages come from.

use rustnet_system::Result;
use rustnet_threading::Task;
use std::borrow::Cow;
use std::fmt;
use std::future::Future;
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

    fn read(root: &Path, path: &str) -> std::io::Result<Vec<u8>> {
        let root = root.canonicalize()?;
        let file = path.split('/').fold(root.clone(), |file, segment| file.join(segment)).canonicalize()?;
        if !file.starts_with(&root) || !file.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        std::fs::read(file)
    }
}

impl IContentProvider for DirectoryContent {
    fn get_content<'a>(&'a self, path: &'a str) -> ContentFuture<'a> {
        let (root, path) = (self.root.clone(), path.to_owned());
        Box::pin(Task::run_blocking(move || match Self::read(&root, &path) {
            Ok(bytes) => Ok(Some(Cow::Owned(bytes))),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(error.into()),
        }))
    }
}

fn is_missing(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    matches!(error.kind(), NotFound | NotADirectory)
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
