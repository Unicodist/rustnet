//! `MapFallbackToFile`.

use crate::StaticFileOptions;
use crate::middleware::{StaticFiles, resolve_options};
use rustnet_aspnetcore_http::{HttpContext, RequestDelegate, StatusCodes};
use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, IEndpointRouteBuilder, RouteHandlerBuilder};
use rustnet_system::Result;
use std::sync::{Arc, OnceLock};

/// `StaticFilesEndpointRouteBuilderExtensions`
pub trait StaticFilesEndpointRouteBuilderExtensions: IEndpointRouteBuilder {
    /// `MapFallbackToFile(filePath)`: answers `GET` and `HEAD` requests that
    /// no other endpoint matches, except those that look like files
    /// (`/app.js`), with one file of the web root. This is how a single-page
    /// application gets its `index.html` for every page. Options come from
    /// `services.configure::<StaticFileOptions>(...)`, if any:
    ///
    /// ```no_run
    /// use rustnet_aspnetcore_http::IApplicationBuilder;
    /// use rustnet_aspnetcore_routing::IEndpointRouteBuilder;
    /// use rustnet_aspnetcore_static_files::*;
    ///
    /// fn configure(app: &(impl IApplicationBuilder + IEndpointRouteBuilder)) {
    ///     app.use_static_files();
    ///     app.map_get("/api/time", || "12:00");
    ///     app.map_fallback_to_file("index.html");
    /// }
    /// ```
    fn map_fallback_to_file(&self, file_path: &str) -> RouteHandlerBuilder {
        map_fallback(self, "{*path:nonfile}", file_path, None)
    }

    /// `MapFallbackToFile(pattern, filePath, options)`: only for requests
    /// that match `pattern`, such as `/admin/{*path:nonfile}`.
    fn map_fallback_to_file_with(
        &self,
        pattern: &str,
        file_path: &str,
        options: StaticFileOptions,
    ) -> RouteHandlerBuilder {
        map_fallback(self, pattern, file_path, Some(options))
    }
}

impl<T: IEndpointRouteBuilder + ?Sized> StaticFilesEndpointRouteBuilderExtensions for T {}

fn map_fallback(
    routes: &(impl IEndpointRouteBuilder + ?Sized),
    pattern: &str,
    file_path: &str,
    options: Option<StaticFileOptions>,
) -> RouteHandlerBuilder {
    let path: Arc<str> = format!("/{}", file_path.trim_start_matches('/')).into();
    let options = options.map(Arc::new);
    // Created by the first request: mapping an endpoint has no services.
    let files = Arc::new(OnceLock::<Result<Arc<StaticFiles>>>::new());
    let builder = routes.map_methods(pattern, ["GET", "HEAD"], move |context: HttpContext| {
        let (path, options, files) = (path.clone(), options.clone(), files.clone());
        async move {
            let create = || {
                let services = context.request_services();
                StaticFiles::new(resolve_options(options, services)?, services).map(Arc::new)
            };
            let files = files.get_or_init(create).clone()?;
            context.request().set_path(&*path);
            // Static files leave requests alone that have an endpoint.
            context.set_endpoint(None);
            files.invoke(context, &RequestDelegate::new(not_found)).await
        }
    });
    builder.with_order(i32::MAX).with_display_name(format!("Fallback {pattern}"));
    builder
}

async fn not_found(context: HttpContext) -> Result<()> {
    context.response().set_status_code(StatusCodes::STATUS_404_NOT_FOUND)
}
