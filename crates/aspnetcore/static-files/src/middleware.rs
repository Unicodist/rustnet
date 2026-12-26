//! `StaticFileMiddleware` and `DefaultFilesMiddleware`.

use crate::conditional::{Precondition, RangeRequest, Validators, precondition, range};
use crate::send_file::FileContent;
use crate::{
    DefaultFilesOptions, FileExtensionContentTypeProvider, FileServerOptions, IContentTypeProvider,
    IWebHostEnvironment, StaticFileOptions, StaticFileResponseContext,
};
use http::Method;
use rustnet_aspnetcore_http::{
    HttpContext, HttpResponse, HttpTask, IApplicationBuilder, PathString, RequestDelegate, StatusCodes,
    select_encoding, vary_by_accept_encoding,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_file_providers::{IFileInfo, IFileProvider};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, NullLogger, log_debug, log_information, log_warning,
};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, ExceptionKind, Result};
use std::sync::Arc;

/// `StaticFileExtensions`, `DefaultFilesExtensions` and
/// `FileServerExtensions`.
///
/// Place these before middleware that shouldn't run for static files, such
/// as authorization.
pub trait StaticFilesApplicationBuilderExtensions: IApplicationBuilder {
    /// `UseStaticFiles()`: serves the files of the web root. Options come
    /// from `services.configure::<StaticFileOptions>(...)`, if any.
    fn use_static_files(&self) -> &Self {
        add_static_files(self, None);
        self
    }

    /// `UseStaticFiles(requestPath)`: serves the web root under a path.
    fn use_static_files_at(&self, request_path: &str) -> &Self {
        self.use_static_files_with(StaticFileOptions { request_path: request_path.into(), ..Default::default() })
    }

    /// `UseStaticFiles(options)`
    fn use_static_files_with(&self, options: StaticFileOptions) -> &Self {
        add_static_files(self, Some(options));
        self
    }

    /// `UseDefaultFiles()`: makes a request for a directory one for the
    /// `index.html` (or other [default file](DefaultFilesOptions)) in it. It
    /// only changes the path, so call it before
    /// [`use_static_files`](Self::use_static_files).
    fn use_default_files(&self) -> &Self {
        add_default_files(self, None);
        self
    }

    /// `UseDefaultFiles(requestPath)`
    fn use_default_files_at(&self, request_path: &str) -> &Self {
        self.use_default_files_with(DefaultFilesOptions { request_path: request_path.into(), ..Default::default() })
    }

    /// `UseDefaultFiles(options)`
    fn use_default_files_with(&self, options: DefaultFilesOptions) -> &Self {
        add_default_files(self, Some(options));
        self
    }

    /// `UseFileServer()`: default files and static files together.
    fn use_file_server(&self) -> &Self {
        self.use_file_server_with(FileServerOptions::default())
    }

    /// `UseFileServer(requestPath)`
    fn use_file_server_at(&self, request_path: &str) -> &Self {
        self.use_file_server_with(FileServerOptions { request_path: request_path.into(), ..Default::default() })
    }

    /// `UseFileServer(options)`
    fn use_file_server_with(&self, options: FileServerOptions) -> &Self {
        let FileServerOptions {
            request_path,
            file_provider,
            enable_default_files,
            default_files_options,
            static_file_options,
        } = options;
        if enable_default_files {
            self.use_default_files_with(DefaultFilesOptions {
                request_path: request_path.clone(),
                file_provider: file_provider.clone(),
                ..default_files_options
            });
        }
        self.use_static_files_with(StaticFileOptions { request_path, file_provider, ..static_file_options })
    }
}

impl<T: IApplicationBuilder + ?Sized> StaticFilesApplicationBuilderExtensions for T {}

fn add_static_files(app: &(impl IApplicationBuilder + ?Sized), options: Option<StaticFileOptions>) {
    app.application_builder().add(Box::new(move |next, services| {
        let files = Arc::new(StaticFiles::new(resolve_options(options.map(Arc::new), services)?, services)?);
        Ok(RequestDelegate::from_boxed(move |context| files.invoke(context, &next)))
    }));
}

fn add_default_files(app: &(impl IApplicationBuilder + ?Sized), options: Option<DefaultFilesOptions>) {
    app.application_builder().add(Box::new(move |next, services| {
        let options = resolve_options(options.map(Arc::new), services)?;
        check_request_path(&options.request_path)?;
        let provider = match &options.file_provider {
            Some(provider) => provider.clone(),
            None => web_root(services)?.web_root_file_provider(),
        };
        Ok(RequestDelegate::from_boxed(move |context| match find_default_file(&options, &*provider, &context) {
            Ok(true) => next.invoke(context),
            Ok(false) => Box::pin(std::future::ready(Ok(()))),
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }))
    }));
}

/// The options that were passed, else the application's, else the defaults.
pub(crate) fn resolve_options<T>(options: Option<Arc<T>>, services: &dyn IServiceProvider) -> Result<Arc<T>>
where
    T: Default + Send + Sync + 'static,
{
    match options {
        Some(options) => Ok(options),
        None => match services.get_service::<dyn IOptions<T>>()? {
            Some(options) => options.value(),
            None => Ok(Arc::default()),
        },
    }
}

fn check_request_path(path: &PathString) -> Result<()> {
    if path.ends_with('/') {
        return Err(Exception::argument("RequestPath", "Request path must not end in a slash"));
    }
    Ok(())
}

fn web_root(services: &dyn IServiceProvider) -> Result<Arc<dyn IWebHostEnvironment>> {
    services
        .get_service::<dyn IWebHostEnvironment>()?
        .ok_or_else(|| Exception::invalid_operation("There is no web root: set the options' file_provider."))
}

/// Whether the static file middleware may answer at all: the request reads,
/// and routing has not found an endpoint for it.
fn is_unmatched(context: &HttpContext) -> bool {
    context.get_endpoint().is_none_or(|endpoint| endpoint.request_delegate().is_none())
}

fn is_read(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
}

/// `DefaultFilesMiddleware.Invoke`: whether to run the rest of the pipeline;
/// otherwise the response is a redirect.
fn find_default_file(options: &DefaultFilesOptions, files: &dyn IFileProvider, context: &HttpContext) -> Result<bool> {
    let request = context.request();
    if !is_unmatched(context) || !is_read(&request.method()) {
        return Ok(true);
    }
    let path = request.path();
    let ends_in_slash = path.ends_with('/');
    let directory = if ends_in_slash { path.clone() } else { PathString::from(format!("{path}/")) };
    let Some(subpath) = directory.starts_with_segments(&options.request_path) else { return Ok(true) };
    if !files.get_directory_contents(&subpath).exists() {
        return Ok(true);
    }
    let Some(name) =
        options.default_file_names.iter().find(|name| files.get_file_info(&format!("{subpath}{name}")).exists())
    else {
        return Ok(true);
    };
    if options.redirect_to_append_trailing_slash && !ends_in_slash {
        // Without the scheme and host, which .NET takes from the request:
        // they are wrong behind a proxy, and the client chose the host.
        // `//name` would be another host.
        let path = format!("{}{}", request.path_base().to_uri_component(), directory.to_uri_component());
        let location = format!("/{}{}", path.trim_start_matches('/'), request.query_string());
        context.response().redirect_with(&location, true, false)?;
        return Ok(false);
    }
    request.set_path(format!("{directory}{name}"));
    Ok(true)
}

/// `StaticFileMiddleware`
pub(crate) struct StaticFiles {
    options: Arc<StaticFileOptions>,
    provider: Arc<dyn IFileProvider>,
    content_types: Arc<dyn IContentTypeProvider>,
    logger: Arc<dyn ILogger>,
}

impl StaticFiles {
    pub fn new(options: Arc<StaticFileOptions>, services: &dyn IServiceProvider) -> Result<Self> {
        check_request_path(&options.request_path)?;
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => loggers.create_logger("Microsoft.AspNetCore.StaticFiles.StaticFileMiddleware"),
            None => NullLogger::instance(),
        };
        let provider = match &options.file_provider {
            Some(provider) => provider.clone(),
            None => {
                let environment = web_root(services)?;
                if environment.web_root_path().is_none() {
                    log_warning!(
                        logger,
                        event_id = 16,
                        "The WebRootPath was not found: {WebRootPath}. Static files may be unavailable.",
                        environment.content_root_path().join("wwwroot").display().to_string()
                    );
                }
                environment.web_root_file_provider()
            }
        };
        let content_types = match &options.content_type_provider {
            Some(provider) => provider.clone(),
            None => Arc::new(FileExtensionContentTypeProvider::new()),
        };
        Ok(Self { options, provider, content_types, logger })
    }

    /// Serves the file the request is for, else runs `next`.
    pub fn invoke(self: &Arc<Self>, context: HttpContext, next: &RequestDelegate) -> HttpTask {
        match self.find(&context) {
            Some(file) => file.respond(self.clone(), context, next.clone(), true),
            None => next.invoke(context),
        }
    }

    fn find(&self, context: &HttpContext) -> Option<StaticFile> {
        if !is_unmatched(context) {
            log_debug!(
                self.logger,
                event_id = 15,
                "Static files was skipped as the request already matched an endpoint."
            );
            return None;
        }
        let request = context.request();
        let method = request.method();
        if !is_read(&method) {
            log_debug!(self.logger, event_id = 1, "{Method} requests are not supported", method.as_str());
            return None;
        }
        let subpath = request.path().starts_with_segments(&self.options.request_path)?;
        let content_type = self.content_types.try_get_content_type(&subpath);
        if content_type.is_none() && !self.options.serve_unknown_file_types {
            log_debug!(
                self.logger,
                event_id = 4,
                "The request path {Path} does not match a supported file type",
                &*subpath
            );
            return None;
        }
        let info = self.provider.get_file_info(&subpath);
        if !info.exists() || info.is_directory() {
            log_debug!(self.logger, event_id = 5, "The request path {Path} does not match an existing file", &*subpath);
            return None;
        }
        let content_type = content_type.or_else(|| self.options.default_content_type.clone());
        let mut file = StaticFile {
            content: info.clone(),
            info,
            encoding: None,
            has_encodings: false,
            subpath,
            content_type,
            head: method == Method::HEAD,
        };
        if self.options.serve_precompressed_files {
            self.find_precompressed(context, &mut file);
        }
        Some(file)
    }

    /// Replaces the content of `file` by a compressed one that the client
    /// accepts, if there is one.
    fn find_precompressed(&self, context: &HttpContext, file: &mut StaticFile) {
        let last_modified = file.info.last_modified().to_unix_time_seconds();
        let mut found = Vec::new();
        for (encoding, extension) in PRECOMPRESSED {
            let compressed = self.provider.get_file_info(&format!("{}{extension}", &*file.subpath));
            if compressed.exists()
                && !compressed.is_directory()
                && compressed.last_modified().to_unix_time_seconds() >= last_modified
            {
                found.push((encoding, compressed));
            }
        }
        if found.is_empty() {
            return;
        }
        file.has_encodings = true;
        let names = found.iter().map(|(encoding, _)| *encoding);
        let selected = context.request().headers().with_map(|headers| select_encoding(headers, names));
        if let Some(index) = selected {
            let (encoding, compressed) = found.swap_remove(index);
            file.content = compressed;
            file.encoding = Some(encoding);
        }
    }
}

/// Whether earlier middleware chose another status than 200, which the
/// response keeps. Such a response is always the whole file: conditions and
/// ranges are about successful ones.
fn is_error_page(response: &HttpResponse) -> bool {
    response.status_code() != StatusCodes::STATUS_200_OK
}

/// The encodings of precompressed files and what is added to their names. The
/// one that is usually smallest is first.
const PRECOMPRESSED: [(&str, &str); 3] = [("br", ".br"), ("zstd", ".zst"), ("gzip", ".gz")];

/// `StaticFileContext`: a file that exists, for one request.
struct StaticFile {
    /// The file that was asked for.
    info: Arc<dyn IFileInfo>,
    /// The file to send: the same, or one that has it compressed.
    content: Arc<dyn IFileInfo>,
    /// The `Content-Encoding` of `content`.
    encoding: Option<&'static str>,
    /// Whether there are compressed files, so that others may get another.
    has_encodings: bool,
    subpath: PathString,
    content_type: Option<String>,
    head: bool,
}

impl StaticFile {
    /// A type of its own, since `serve` may start again.
    fn respond(self, files: Arc<StaticFiles>, context: HttpContext, next: RequestDelegate, retry: bool) -> HttpTask {
        Box::pin(self.serve(files, context, next, retry))
    }

    /// With `retry`, looks the file up again if it is replaced meanwhile, so
    /// that the headers are those of the content.
    async fn serve(
        self,
        files: Arc<StaticFiles>,
        context: HttpContext,
        next: RequestDelegate,
        retry: bool,
    ) -> Result<()> {
        let length = self.content.length();
        let validators = Validators::new(&*self.content, self.encoding, self.has_encodings);
        let response = context.response();
        let (condition, range) = if is_error_page(&response) {
            (Precondition::Unspecified, RangeRequest::Whole)
        } else {
            context.request().headers().with_map(|headers| {
                let range = if self.head { RangeRequest::Whole } else { range(headers, &validators, length) };
                (precondition(headers, &validators), range)
            })
        };
        match condition {
            Precondition::NotModified => {
                log_information!(files.logger, event_id = 6, "The file {Path} was not modified", &*self.subpath);
                self.start(&files, &context, &validators, StatusCodes::STATUS_304_NOT_MODIFIED).await
            }
            Precondition::Failed => {
                log_information!(files.logger, event_id = 7, "Precondition for {Path} failed", &*self.subpath);
                self.start(&files, &context, &validators, StatusCodes::STATUS_412_PRECONDITION_FAILED).await
            }
            Precondition::Unspecified | Precondition::ShouldProcess => {
                let (status_code, start, count) = match range {
                    RangeRequest::NotSatisfiable => {
                        log_warning!(files.logger, event_id = 9, "Range not satisfiable for {Path}", &*self.subpath);
                        response.headers().set("Content-Range", &format!("bytes */{length}"))?;
                        let status_code = StatusCodes::STATUS_416_RANGE_NOT_SATISFIABLE;
                        return self.start(&files, &context, &validators, status_code).await;
                    }
                    RangeRequest::Whole => (StatusCodes::STATUS_200_OK, 0, length),
                    RangeRequest::Part { start, length } => (StatusCodes::STATUS_206_PARTIAL_CONTENT, start, length),
                };
                if self.head || count == 0 {
                    response.set_content_length(Some(count))?;
                    return self.start(&files, &context, &validators, status_code).await;
                }
                let content = match FileContent::open(self.content.clone(), start, count).await {
                    // The original can still be sent.
                    Err(error) if self.encoding.is_some() => {
                        log_warning!(
                            files.logger,
                            exception = &error,
                            "The {Encoding} file for {Path} can't be read",
                            self.encoding.unwrap_or_default(),
                            &*self.subpath
                        );
                        let original = Self { content: self.info.clone(), encoding: None, ..self };
                        return original.respond(files, context, next, retry).await;
                    }
                    // It was deleted since it was found.
                    Err(error) if error.is(&ExceptionKind::FileNotFoundException) => return next.invoke(context).await,
                    content => content?,
                };
                if retry && content.has_changed() {
                    return match files.find(&context) {
                        Some(file) => file.respond(files, context, next, false).await,
                        None => next.invoke(context).await,
                    };
                }
                if status_code == StatusCodes::STATUS_206_PARTIAL_CONTENT {
                    let content_range = format!("bytes {start}-{}/{length}", start + count - 1);
                    log_information!(
                        files.logger,
                        event_id = 10,
                        "Sending {Range} of file {Path}",
                        &content_range,
                        &*self.subpath
                    );
                    response.headers().set("Content-Range", &content_range)?;
                } else {
                    log_information!(
                        files.logger,
                        event_id = 2,
                        "Sending file. Request path: '{VirtualPath}'. Physical path: '{PhysicalPath}'",
                        &*self.subpath,
                        self.content.physical_path().map_or_else(|| "N/A".into(), |path| path.display().to_string())
                    );
                }
                response.set_content_length(Some(count))?;
                self.start(&files, &context, &validators, status_code).await?;
                content.send(&response).await
            }
        }
    }

    /// `ApplyResponseHeadersAsync`
    async fn start(
        &self,
        files: &StaticFiles,
        context: &HttpContext,
        validators: &Validators,
        status_code: u16,
    ) -> Result<()> {
        if status_code < 400 && context.request().is_https() {
            context.features().set(files.options.https_compression);
        }
        let response = context.response();
        let is_error_page = is_error_page(&response);
        if !is_error_page {
            response.set_status_code(status_code)?;
        }
        if status_code < 400 {
            let headers = response.headers();
            if let Some(content_type) = &self.content_type {
                headers.set("Content-Type", content_type)?;
            }
            if self.has_encodings {
                vary_by_accept_encoding(&response)?;
            }
            if let Some(encoding) = self.encoding.filter(|_| status_code < 300) {
                headers.set("Content-Encoding", encoding)?;
            }
            if !is_error_page {
                headers.set("Last-Modified", &validators.last_modified())?;
                headers.set("ETag", &validators.etag)?;
                // Without it, response compression knows that the tag of a
                // 304 is already that of a compressed file.
                if self.encoding.is_none() || status_code < 300 {
                    headers.set("Accept-Ranges", "bytes")?;
                }
            }
        }
        let (prepare, prepare_async) = (&files.options.on_prepare_response, &files.options.on_prepare_response_async);
        if prepare.is_some() || prepare_async.is_some() {
            let prepared = StaticFileResponseContext { context: context.clone(), file: self.info.clone() };
            if let Some(prepare) = prepare {
                prepare(&prepared)?;
            }
            if let Some(prepare) = prepare_async {
                prepare(prepared).await?;
            }
        }
        log_debug!(
            files.logger,
            event_id = 8,
            "Handled. Status code: {StatusCode} File: {Path}",
            status_code,
            &*self.subpath
        );
        Ok(())
    }
}
