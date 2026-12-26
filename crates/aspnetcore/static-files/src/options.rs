//! `StaticFileOptions`, `DefaultFilesOptions` and `FileServerOptions`.

use crate::IContentTypeProvider;
use rustnet_aspnetcore_http::{HttpContext, HttpTask, HttpsCompressionMode, PathString};
use rustnet_extensions_file_providers::{IFileInfo, IFileProvider};
use rustnet_system::Result;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// The type of [`StaticFileOptions::on_prepare_response`].
pub type PrepareResponse = Arc<dyn Fn(&StaticFileResponseContext) -> Result<()> + Send + Sync>;

/// The type of [`StaticFileOptions::on_prepare_response_async`].
pub type PrepareResponseAsync = Arc<dyn Fn(StaticFileResponseContext) -> HttpTask + Send + Sync>;

/// `StaticFileResponseContext`: a file that is about to be served.
#[derive(Clone)]
pub struct StaticFileResponseContext {
    /// `Context`
    pub context: HttpContext,
    /// `File`: the one that was asked for, also if a precompressed one is
    /// served for it.
    pub file: Arc<dyn IFileInfo>,
}

impl fmt::Debug for StaticFileResponseContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticFileResponseContext")
            .field("context", &self.context)
            .field("file", &self.file.name())
            .finish()
    }
}

/// `StaticFileOptions`: options of
/// [`use_static_files_with`](crate::StaticFilesApplicationBuilderExtensions::use_static_files_with).
///
/// ```no_run
/// use rustnet_aspnetcore_http::IApplicationBuilder;
/// use rustnet_aspnetcore_static_files::*;
/// use std::sync::Arc;
///
/// fn configure(app: &impl IApplicationBuilder) -> rustnet_system::Result<()> {
///     let mut options = StaticFileOptions {
///         request_path: "/downloads".into(),
///         file_provider: Some(Arc::new(PhysicalFileProvider::new("/srv/downloads")?)),
///         serve_unknown_file_types: true,
///         default_content_type: Some("application/octet-stream".into()),
///         ..Default::default()
///     };
///     options.set_on_prepare_response(|response| {
///         response.context.response().headers().set("Cache-Control", "public, max-age=604800")
///     });
///     app.use_static_files_with(options);
///     Ok(())
/// }
/// ```
#[derive(Clone)]
pub struct StaticFileOptions {
    /// `RequestPath`: the path the files are served under. Doesn't end in
    /// a slash.
    pub request_path: PathString,
    /// `FileProvider`: where the files are. Defaults to the web root.
    pub file_provider: Option<Arc<dyn IFileProvider>>,
    /// `ContentTypeProvider`: defaults to a
    /// [`FileExtensionContentTypeProvider`](crate::FileExtensionContentTypeProvider).
    pub content_type_provider: Option<Arc<dyn IContentTypeProvider>>,
    /// `ServeUnknownFileTypes`: also serve files the content type provider
    /// doesn't know. Off by default, so that a stray file isn't published.
    pub serve_unknown_file_types: bool,
    /// `DefaultContentType`: the content type of unknown files, if they are
    /// served.
    pub default_content_type: Option<String>,
    /// `HttpsCompression`: whether response compression, if the application
    /// uses it, may compress the files over HTTPS. `Compress` by default:
    /// files that are the same for everyone have no secrets to reveal.
    pub https_compression: HttpsCompressionMode,
    /// Serves `app.js.br`, `app.js.zst` or `app.js.gz` as `app.js`, with
    /// the right `Content-Encoding`, to clients that accept it. Such files
    /// are made once, when the application is published, so they can be
    /// compressed as well as possible and cost nothing to serve. Off by
    /// default.
    ///
    /// The original has to exist too. A compressed file that is older is
    /// left alone, as it was probably made from an earlier version; copy
    /// files with their times (`cp -p`, `rsync -t`).
    ///
    /// In .NET, `MapStaticAssets` does this.
    pub serve_precompressed_files: bool,
    /// `OnPrepareResponse`: called when the status code and headers have
    /// been set, to change them.
    pub on_prepare_response: Option<PrepareResponse>,
    /// `OnPrepareResponseAsync`: called after `on_prepare_response`.
    pub on_prepare_response_async: Option<PrepareResponseAsync>,
}

impl Default for StaticFileOptions {
    fn default() -> Self {
        Self {
            request_path: PathString::default(),
            file_provider: None,
            content_type_provider: None,
            serve_unknown_file_types: false,
            default_content_type: None,
            https_compression: HttpsCompressionMode::Compress,
            serve_precompressed_files: false,
            on_prepare_response: None,
            on_prepare_response_async: None,
        }
    }
}

impl StaticFileOptions {
    /// `OnPrepareResponse = context => ...`
    pub fn set_on_prepare_response<F>(&mut self, callback: F)
    where
        F: Fn(&StaticFileResponseContext) -> Result<()> + Send + Sync + 'static,
    {
        self.on_prepare_response = Some(Arc::new(callback));
    }

    /// `OnPrepareResponseAsync = async context => ...`
    pub fn set_on_prepare_response_async<F, Fut>(&mut self, callback: F)
    where
        F: Fn(StaticFileResponseContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.on_prepare_response_async = Some(Arc::new(move |context| Box::pin(callback(context))));
    }
}

impl fmt::Debug for StaticFileOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticFileOptions")
            .field("request_path", &self.request_path)
            .field("serve_unknown_file_types", &self.serve_unknown_file_types)
            .field("default_content_type", &self.default_content_type)
            .field("https_compression", &self.https_compression)
            .field("serve_precompressed_files", &self.serve_precompressed_files)
            .finish_non_exhaustive()
    }
}

/// `DefaultFilesOptions`: options of
/// [`use_default_files_with`](crate::StaticFilesApplicationBuilderExtensions::use_default_files_with).
#[derive(Clone)]
pub struct DefaultFilesOptions {
    /// `RequestPath`: the path the files are served under. Doesn't end in
    /// a slash.
    pub request_path: PathString,
    /// `FileProvider`: where the files are. Defaults to the web root.
    pub file_provider: Option<Arc<dyn IFileProvider>>,
    /// `DefaultFileNames`: the names to try, in order: `default.htm`,
    /// `default.html`, `index.htm` and `index.html`.
    pub default_file_names: Vec<String>,
    /// `RedirectToAppendTrailingSlash`: redirect `/docs` to `/docs/`, so
    /// that relative links in the default file work. On by default.
    pub redirect_to_append_trailing_slash: bool,
}

impl Default for DefaultFilesOptions {
    fn default() -> Self {
        Self {
            request_path: PathString::default(),
            file_provider: None,
            default_file_names: ["default.htm", "default.html", "index.htm", "index.html"].map(Into::into).into(),
            redirect_to_append_trailing_slash: true,
        }
    }
}

impl fmt::Debug for DefaultFilesOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultFilesOptions")
            .field("request_path", &self.request_path)
            .field("default_file_names", &self.default_file_names)
            .field("redirect_to_append_trailing_slash", &self.redirect_to_append_trailing_slash)
            .finish_non_exhaustive()
    }
}

/// `FileServerOptions`: options of
/// [`use_file_server_with`](crate::StaticFilesApplicationBuilderExtensions::use_file_server_with),
/// which combines default files and static files. The first two fields
/// replace those of the parts, as in .NET.
#[derive(Clone)]
pub struct FileServerOptions {
    /// `RequestPath`: the path the files are served under. Doesn't end in
    /// a slash.
    pub request_path: PathString,
    /// `FileProvider`: where the files are. Defaults to the web root.
    pub file_provider: Option<Arc<dyn IFileProvider>>,
    /// `EnableDefaultFiles`: on by default.
    pub enable_default_files: bool,
    /// `DefaultFilesOptions`
    pub default_files_options: DefaultFilesOptions,
    /// `StaticFileOptions`
    pub static_file_options: StaticFileOptions,
}

impl Default for FileServerOptions {
    fn default() -> Self {
        Self {
            request_path: PathString::default(),
            file_provider: None,
            enable_default_files: true,
            default_files_options: DefaultFilesOptions::default(),
            static_file_options: StaticFileOptions::default(),
        }
    }
}

impl fmt::Debug for FileServerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileServerOptions")
            .field("request_path", &self.request_path)
            .field("enable_default_files", &self.enable_default_files)
            .field("default_files_options", &self.default_files_options)
            .field("static_file_options", &self.static_file_options)
            .finish_non_exhaustive()
    }
}
