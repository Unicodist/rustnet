//! `UseDeveloperExceptionPage`

use crate::{client_left, logger};
use rustnet_aspnetcore_http::{
    BadHttpRequestExceptionExt, HttpContext, IApplicationBuilder, IProblemDetailsService, ProblemDetails,
    ProblemDetailsContext, ReasonPhrases, RequestDelegate, StatusCodes, accepted_media_types, catch_panics,
    forget_https_compression,
};
use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
use rustnet_extensions_logging_abstractions::{log_error, log_warning};
use rustnet_system::{Exception, Result};
use serde_json::{Map, Value, json};
use std::fmt::{self, Write};

/// `DeveloperExceptionPageExtensions`
pub trait DeveloperExceptionPageExtensions: IApplicationBuilder {
    /// `UseDeveloperExceptionPage()`: answers failed requests with the
    /// details of the exception and the request: a page for browsers,
    /// [`ProblemDetails`] if `add_problem_details` was called and the client
    /// accepts it, else text.
    ///
    /// Only for the Development environment, because it tells the client
    /// about the application's internals. `WebApplication` adds it there by
    /// itself.
    fn use_developer_exception_page(&self) -> &Self {
        self.application_builder().add(Box::new(|next, services| {
            let logger = logger(services, "Microsoft.AspNetCore.Diagnostics.DeveloperExceptionPageMiddleware")?;
            let problem_details = services.get_service::<dyn IProblemDetailsService>()?;
            Ok(RequestDelegate::new(move |context: HttpContext| {
                let (next, logger, problem_details) = (next.clone(), logger.clone(), problem_details.clone());
                async move {
                    let Err(error) = next.invoke_catching_panics(context.clone()).await else { return Ok(()) };
                    if client_left(&context, &error, &*logger)? {
                        return Ok(());
                    }
                    log_error!(
                        logger,
                        exception = &error,
                        event_id = 1,
                        "An unhandled exception has occurred while executing the request."
                    );
                    if context.response().has_started() {
                        log_warning!(
                            logger,
                            event_id = 2,
                            "The response has already started, the error page middleware will not be executed."
                        );
                        return Err(error);
                    }
                    let page = Box::pin(display(&context, &error, problem_details.as_deref()));
                    if let Err(second) = catch_panics(page).await {
                        log_error!(
                            logger,
                            exception = &second,
                            event_id = 3,
                            "An exception was thrown attempting to display the error page."
                        );
                        return Err(error);
                    }
                    Ok(())
                }
            }))
        }));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> DeveloperExceptionPageExtensions for T {}

async fn display(
    context: &HttpContext,
    error: &Exception,
    problem_details: Option<&dyn IProblemDetailsService>,
) -> Result<()> {
    let response = context.response();
    response.clear()?;
    forget_https_compression(context);
    // The status the server would have used.
    let status_code = error.bad_request_status_code().unwrap_or(StatusCodes::STATUS_500_INTERNAL_SERVER_ERROR);
    response.set_status_code(status_code)?;
    if accepted_media_types(context).iter().any(|media_type| media_type == "text/html") {
        let page = html(context, error, status_code);
        response.set_content_type("text/html; charset=utf-8")?;
        return response.write_async(page).await;
    }
    if let Some(service) = problem_details {
        let mut problem = ProblemDetailsContext::new(context.clone(), problem(context, error, status_code));
        problem.additional_metadata = context.get_endpoint().map(|endpoint| endpoint.metadata().clone());
        problem.exception = Some(error.clone());
        if service.try_write_async(&mut problem).await? {
            return Ok(());
        }
    }
    let mut text = format!("{error}\n\nHEADERS\n=======\n");
    for (name, value) in context.request().headers().to_vec() {
        let _ = writeln!(text, "{name}: {value}");
    }
    response.set_content_type("text/plain; charset=utf-8")?;
    response.write_async(text).await
}

fn problem(context: &HttpContext, error: &Exception, status_code: u16) -> ProblemDetails {
    let request = context.request();
    let mut headers = Map::new();
    for (name, value) in request.headers().to_vec() {
        if let Value::Array(values) = headers.entry(name).or_insert_with(|| Value::Array(Vec::new())) {
            values.push(value.into());
        }
    }
    let route_values: Map<String, Value> =
        request.route_values().iter().map(|(name, value)| (name.to_owned(), value.into())).collect();
    ProblemDetails::new()
        .with_status(status_code)
        .with_title(error.kind().full_name())
        .with_detail(error.message())
        .with_extension(
            "exception",
            json!({
                "details": error.to_string(),
                "headers": headers,
                "path": request.path().value(),
                "endpoint": context.get_endpoint().map(|endpoint| endpoint.display_name().to_owned()),
                "routeValues": route_values,
            }),
        )
}

/// Text in an HTML document: everything on the page can come from the client.
struct Escaped<'a>(&'a str);

impl fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.0;
        while let Some(index) = rest.find(['&', '<', '>', '"', '\'']) {
            f.write_str(&rest[..index])?;
            f.write_str(match rest.as_bytes()[index] {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                b'"' => "&quot;",
                _ => "&#39;",
            })?;
            rest = &rest[index + 1..];
        }
        f.write_str(rest)
    }
}

const STYLE: &str = "\
:root{color-scheme:light dark;--line:#8884;--dim:#888;--accent:#b3261e}\
@media(prefers-color-scheme:dark){:root{--accent:#ff8a80}}\
body{font:15px/1.5 system-ui,sans-serif;margin:0 auto;max-width:70rem;padding:2rem 1.25rem}\
h1{font-size:1rem;font-weight:400;color:var(--dim);margin:0 0 1rem}\
h2{font-size:1rem;margin:2rem 0 .5rem}\
.error{font-size:1.35rem;margin:0 0 .75rem;overflow-wrap:anywhere;white-space:pre-wrap}\
.error b{color:var(--accent)}\
.cause{color:var(--dim)}\
pre,td,th{font:13px/1.5 ui-monospace,Consolas,monospace}\
pre{border:1px solid var(--line);border-radius:6px;padding:.75rem 1rem;overflow-x:auto;white-space:pre-wrap;overflow-wrap:anywhere}\
table{border-collapse:collapse;width:100%}\
td,th{border-bottom:1px solid var(--line);padding:.35rem .75rem .35rem 0;text-align:left;vertical-align:top;overflow-wrap:anywhere}\
th{width:16rem;font-weight:600}\
.none{color:var(--dim)}";

fn html(context: &HttpContext, error: &Exception, status_code: u16) -> String {
    let request = context.request();
    let mut page = String::with_capacity(4096);
    // Writing to a string doesn't fail.
    let _ = write!(
        page,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{}</title>\n<style>{STYLE}</style>\n</head>\n\
         <body>\n<h1>An unhandled exception occurred while processing the request.</h1>\n",
        Escaped(match ReasonPhrases::get_reason_phrase(status_code) {
            "" => "Error",
            phrase => phrase,
        })
    );
    let (mut current, mut cause) = (Some(error), "");
    while let Some(exception) = current {
        let _ = writeln!(
            page,
            "<p class=\"error\">{cause}<b>{}</b>: {}</p>",
            Escaped(exception.kind().name()),
            Escaped(&exception.message())
        );
        (current, cause) = (exception.inner_exception(), "<span class=\"cause\">caused by </span>");
    }
    let _ = writeln!(page, "<h2>Exception details</h2>\n<pre>{}</pre>", Escaped(&error.to_string()));
    if !error.data().is_empty() {
        table(&mut page, "Exception data", error.data().iter().map(|(name, value)| (name.as_str(), value.as_str())));
    }

    let endpoint = context.get_endpoint();
    let (method, path) = (request.method(), request.path_base().value().to_owned() + request.path().value());
    let mut routing = vec![("Request", format!("{method} {path}"))];
    if let Some(endpoint) = &endpoint {
        routing.push(("Endpoint", endpoint.display_name().to_owned()));
    }
    table(&mut page, "Request", routing.iter().map(|(name, value)| (*name, value.as_str())));
    table(&mut page, "Route values", request.route_values().iter());
    table(&mut page, "Query", request.query().iter());
    let cookies = request.headers().get("Cookie").unwrap_or_default();
    let cookies = cookies.split([';', ',']).map(|cookie| cookie.trim()).filter(|cookie| !cookie.is_empty());
    table(&mut page, "Cookies", cookies.map(|cookie| cookie.split_once('=').unwrap_or((cookie, ""))));
    let headers = request.headers().to_vec();
    table(&mut page, "Headers", headers.iter().map(|(name, value)| (name.as_str(), value.as_str())));
    page.push_str("</body>\n</html>\n");
    page
}

fn table<'a>(page: &mut String, title: &str, rows: impl Iterator<Item = (&'a str, &'a str)>) {
    let _ = writeln!(page, "<h2>{title}</h2>");
    let start = page.len();
    for (name, value) in rows {
        let _ = writeln!(page, "<tr><th>{}</th><td>{}</td></tr>", Escaped(name), Escaped(value));
    }
    if page.len() == start {
        page.push_str("<p class=\"none\">None</p>\n");
    } else {
        page.insert_str(start, "<table>\n");
        page.push_str("</table>\n");
    }
}
