//! Response compression through the middleware pipeline, without a server.

use http::Request;
use http_body_util::BodyExt;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_response_compression::*;
use rustnet_aspnetcore_static_files::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{Exception, Result};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

struct App {
    app: HostingApplication,
    _services: ServiceProvider,
}

fn try_app(services: impl FnOnce(&mut ServiceCollection), configure: impl FnOnce(&ApplicationBuilder)) -> Result<App> {
    let mut collection = ServiceCollection::new();
    services(&mut collection);
    let services = collection.build_service_provider()?;
    let builder = ApplicationBuilder::new();
    builder.use_response_compression();
    configure(&builder);
    let pipeline = builder.build(&services)?;
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
    Ok(App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
}

fn app_with(configure: impl Fn(&mut ResponseCompressionOptions) + Send + Sync + 'static) -> App {
    try_app(|services| _ = services.add_response_compression_with(configure), endpoints).unwrap()
}

fn text() -> String {
    (0..500).map(|i| format!("line {i} of the text\n")).collect()
}

/// Writes `text()`; the query says with which headers.
fn endpoints(app: &ApplicationBuilder) {
    app.run_terminal(|context| async move {
        let response = context.response();
        let query = context.request().query();
        response.set_content_type(query.get("type").unwrap_or("text/plain; charset=utf-8"))?;
        if let Some(status) = query.get("status") {
            response.set_status_code(status.parse().unwrap())?;
        }
        if let Some(header) = query.get("header") {
            let (name, value) = header.split_once(':').unwrap();
            response.headers().set(name, value)?;
        }
        match &*context.request().path() {
            "/length" => response.set_content_length(Some(text().len() as u64))?,
            "/short" => response.set_content_length(Some(text().len() as u64 + 1))?,
            "/empty" => return Ok(()),
            "/no-bytes" => return response.write_async("").await,
            "/secret" => context.features().set(HttpsCompressionMode::DoNotCompress),
            "/public" => context.features().set(HttpsCompressionMode::Compress),
            "/large" => return response.write_async(text().repeat(200)).await,
            "/starting" => {
                let response = response.clone();
                response.clone().on_starting(move || async move { response.set_content_type("image/png") })?;
            }
            "/fail" => {
                response.write_async(text()).await?;
                return Err(Exception::new("fails"));
            }
            _ => {}
        }
        response.write_async(text()).await
    });
}

struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> String {
        let lines: Vec<_> = self.headers.get_all(name).iter().map(|value| value.to_str().unwrap()).collect();
        lines.join("|")
    }

    fn encoding(&self) -> String {
        self.header("content-encoding")
    }

    /// Undoes the `Content-Encoding`.
    fn text(&self) -> String {
        decode(&self.encoding(), &self.body)
    }
}

fn decode(encoding: &str, body: &[u8]) -> String {
    let mut text = String::new();
    match encoding {
        "" => text = String::from_utf8(body.to_vec()).unwrap(),
        "gzip" => _ = flate2::read::GzDecoder::new(body).read_to_string(&mut text).unwrap(),
        "br" => _ = brotli::Decompressor::new(body, 4096).read_to_string(&mut text).unwrap(),
        #[cfg(feature = "zstd")]
        "zstd" => _ = zstd::Decoder::new(body).unwrap().read_to_string(&mut text).unwrap(),
        other => panic!("{other}"),
    }
    text
}

impl App {
    fn process(&self, method: &str, uri: &str, headers: &[(&str, &str)]) -> ProcessRequest {
        let mut request = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.app.process_request(request.body(RequestBody::empty()).unwrap(), Arc::default(), 1)
    }

    async fn send(&self, method: &str, uri: &str, headers: &[(&str, &str)]) -> Answer {
        let (parts, body) = self.process(method, uri, headers).await.unwrap().into_parts();
        let body = body.collect().await.unwrap().to_bytes().to_vec();
        Answer { status: parts.status.as_u16(), headers: parts.headers, body }
    }

    async fn get(&self, uri: &str, accept: &str) -> Answer {
        self.send("GET", uri, &[("Accept-Encoding", accept)]).await
    }
}

#[tokio::test]
async fn compresses_with_what_the_client_prefers() {
    let app = app_with(|_| {});
    let first = if cfg!(feature = "zstd") { "zstd" } else { "br" };
    for (accept, encoding) in [
        ("gzip, deflate, br, zstd", first),
        ("gzip, br", "br"),
        ("gzip", "gzip"),
        ("br;q=0.5, gzip", "gzip"),
        ("br;q=0, zstd;q=0, *", "gzip"),
        ("identity", ""),
        ("deflate", ""),
        ("", ""),
    ] {
        for path in ["/", "/length", "/large"] {
            let answer = app.get(path, accept).await;
            assert_eq!((answer.status, &*answer.encoding()), (200, encoding), "{path} {accept}");
            let expected = if path == "/large" { text().repeat(200) } else { text() };
            assert!(answer.text() == expected, "{path} {accept}");
            assert_eq!(answer.header("vary"), "Accept-Encoding");
            if !encoding.is_empty() {
                assert!(answer.body.len() * 3 < expected.len());
                assert!(!answer.headers.contains_key("content-length"), "the server adds the real one");
            }
        }
    }
    assert_eq!(app.send("GET", "/", &[]).await.header("vary"), "Accept-Encoding");
}

#[tokio::test]
async fn a_response_that_is_ready_has_a_length() {
    use http_body::Body;
    let app = app_with(|_| {});
    let body = app.process("GET", "/", &[("Accept-Encoding", "gzip")]).await.unwrap().into_body();
    let length = body.size_hint().exact().unwrap();
    assert_eq!(body.collect().await.unwrap().to_bytes().len() as u64, length);
}

#[tokio::test]
async fn every_level_works() {
    for level in [
        CompressionLevel::Optimal,
        CompressionLevel::Fastest,
        CompressionLevel::NoCompression,
        CompressionLevel::SmallestSize,
    ] {
        let app = try_app(
            |services| {
                services.add_response_compression();
                services.configure::<GzipCompressionProviderOptions>(move |options| options.level = level);
                services.configure::<BrotliCompressionProviderOptions>(move |options| options.level = level);
            },
            endpoints,
        )
        .unwrap();
        for encoding in ["gzip", "br"] {
            let answer = app.get("/", encoding).await;
            assert_eq!((answer.encoding(), answer.text()), (encoding.to_owned(), text()), "{level:?}");
        }
    }
}

#[cfg(feature = "zstd")]
#[tokio::test]
async fn zstandard_options() {
    let app = |quality, enable_long_distance_matching| {
        try_app(
            |services| {
                services.add_response_compression();
                services.configure::<ZstandardCompressionProviderOptions>(move |options| {
                    options.compression_options =
                        ZstandardCompressionOptions { quality, enable_long_distance_matching };
                });
            },
            endpoints,
        )
    };
    for (quality, long) in [(-5, false), (0, false), (1, true), (19, false), (22, false), (22, true)] {
        let answer = app(quality, long).unwrap().get("/large", "zstd").await;
        assert_eq!(answer.encoding(), "zstd");
        // What a browser does.
        let mut decoder = zstd::Decoder::new(&*answer.body).unwrap();
        decoder.window_log_max(23).unwrap();
        let mut decoded = String::new();
        decoder.read_to_string(&mut decoded).unwrap();
        assert!(decoded == text().repeat(200), "{quality}");
    }
    assert!(app(23, false).is_err());
}

#[tokio::test]
async fn only_some_content_types() {
    let types = |app: App, types: &'static [&'static str]| async move {
        let mut compressed = Vec::new();
        for name in types {
            let answer = app.get(&format!("/?type={}", name.replace('+', "%2B")), "gzip").await;
            assert!(answer.text() == text());
            assert_eq!(answer.encoding() == "gzip", answer.header("vary") == "Accept-Encoding");
            if answer.encoding() == "gzip" {
                compressed.push(*name);
            }
        }
        compressed
    };
    const ALL: &[&str] =
        &["TEXT/html", "text/csv", "application/json;x=y", "application/problem+json", "image/svg+xml", "image/png"];
    let default = types(app_with(|_| {}), ALL).await;
    assert_eq!(default, ["TEXT/html", "application/json;x=y"]);
    let more = app_with(|options| options.mime_types.push("image/SVG+xml".into()));
    assert_eq!(types(more, ALL).await, ["TEXT/html", "application/json;x=y", "image/svg+xml"]);
    let none = app_with(|options| options.mime_types.clear());
    assert_eq!(types(none, ALL).await, default);
    let wildcards = app_with(|options| {
        options.mime_types = vec!["*/*".into(), "image/svg+xml".into()];
        options.excluded_mime_types = vec!["image/*".into(), "text/csv".into()];
    });
    assert_eq!(types(wildcards, ALL).await, ["TEXT/html", ALL[2], ALL[3], ALL[4]]);
    let text_only = app_with(|options| {
        options.mime_types = vec!["text/*".into()];
        options.excluded_mime_types = vec!["text/html".into()];
    });
    assert_eq!(types(text_only, ALL).await, ["text/csv"]);
}

#[tokio::test]
async fn leaves_some_responses_alone() {
    let app = app_with(|_| {});
    for uri in [
        "/?header=Content-Encoding:identity",
        "/?header=Content-Encoding:custom",
        "/?header=Content-Range:bytes%200-1/9",
        "/starting",
    ] {
        let answer = app.get(uri, "gzip").await;
        assert_ne!(answer.encoding(), "gzip", "{uri}");
        assert_eq!((answer.header("vary"), answer.body), (String::new(), text().into_bytes()), "{uri}");
    }
    let answer = app.get("/empty", "gzip").await;
    assert_eq!((answer.encoding(), answer.body.len(), &*answer.header("vary")), (String::new(), 0, "Accept-Encoding"));
    let answer = app.get("/empty?status=304", "gzip").await;
    assert_eq!((answer.encoding(), &*answer.header("vary")), (String::new(), "Accept-Encoding"));
    let answer = app.get("/empty?status=204", "gzip").await;
    assert_eq!((answer.encoding(), answer.header("vary")), (String::new(), String::new()));
    // .NET sends no bytes here, which is not valid gzip.
    let answer = app.get("/no-bytes", "gzip").await;
    assert_eq!((&*answer.encoding(), &*answer.text()), ("gzip", ""));
}

#[tokio::test]
async fn headers() {
    let app = app_with(|_| {});
    for (header, name, expected) in [
        ("Vary:Origin", "vary", "Origin|Accept-Encoding"),
        ("Vary:Origin, accept-encoding", "vary", "Origin, accept-encoding"),
        ("Vary:*", "vary", "*"),
        ("Content-MD5:abc", "content-md5", ""),
        ("ETag:\"a\"", "etag", "\"a\""),
    ] {
        let answer = app.get(&format!("/?header={}", header.replace(' ', "%20").replace('"', "%22")), "gzip").await;
        assert_eq!((&*answer.encoding(), &*answer.header(name)), ("gzip", expected));
    }
    let head = app.send("HEAD", "/", &[("Accept-Encoding", "gzip")]).await;
    assert_eq!((&*head.encoding(), head.header("content-length"), head.body.len()), ("gzip", String::new(), 0));
}

#[tokio::test]
async fn failures_are_not_hidden() {
    let app = app_with(|_| {});
    for path in ["/fail", "/short"] {
        assert!(app.process("GET", path, &[("Accept-Encoding", "gzip")]).await.is_err(), "{path}");
    }
}

#[tokio::test]
async fn https_is_opt_in() {
    let encoding = |enable: bool, path: &'static str| async move {
        let app = app_with(move |options| options.enable_for_https = enable);
        app.get(&format!("https://localhost{path}"), "gzip").await.encoding()
    };
    for (enable, path, expected) in [
        (false, "/", ""),
        (false, "/public", "gzip"),
        (false, "/secret", ""),
        (true, "/", "gzip"),
        (true, "/public", "gzip"),
        (true, "/secret", ""),
    ] {
        assert_eq!(encoding(enable, path).await, expected, "{enable} {path}");
    }
}

/// Reads the chunks of a response as they come.
async fn next(body: &mut ResponseBody) -> Option<Vec<u8>> {
    Some(body.frame().await?.unwrap().into_data().unwrap().to_vec())
}

#[tokio::test]
async fn what_is_written_arrives_while_the_application_waits() {
    for encoding in if cfg!(feature = "zstd") { &["gzip", "br", "zstd"][..] } else { &["gzip", "br"] } {
        let (sender, receiver) = oneshot::channel::<()>();
        let receiver = Mutex::new(Some(receiver));
        let app = try_app(
            |services| _ = services.add_response_compression(),
            |app| {
                app.run_terminal(move |context| {
                    let receiver = receiver.lock().unwrap().take().unwrap();
                    async move {
                        let response = context.response();
                        response.set_content_type("text/plain")?;
                        response.write_async("first").await?;
                        receiver.await.unwrap();
                        response.write_async(" second").await
                    }
                });
            },
        )
        .unwrap();
        let mut body = app.process("GET", "/", &[("Accept-Encoding", encoding)]).await.unwrap().into_body();
        let mut received = next(&mut body).await.unwrap();
        let mut start = [0; 5];
        match *encoding {
            "gzip" => flate2::read::GzDecoder::new(&*received).read_exact(&mut start).unwrap(),
            "br" => brotli::Decompressor::new(&*received, 4096).read_exact(&mut start).unwrap(),
            #[cfg(feature = "zstd")]
            _ => zstd::Decoder::new(&*received).unwrap().read_exact(&mut start).unwrap(),
            #[cfg(not(feature = "zstd"))]
            _ => unreachable!(),
        }
        assert_eq!(&start, b"first", "{encoding}");
        sender.send(()).unwrap();
        while let Some(chunk) = next(&mut body).await {
            received.extend(chunk);
        }
        assert_eq!(decode(encoding, &received), "first second");
    }
}

struct Reverse {
    output: CompressionOutput,
    data: Vec<u8>,
}

struct ReverseProvider;

impl ICompressionProvider for ReverseProvider {
    fn encoding_name(&self) -> &str {
        "reverse"
    }
    fn supports_flush(&self) -> bool {
        false
    }
    fn create_stream(&self, output: CompressionOutput) -> Result<Box<dyn CompressionStream>> {
        Ok(Box::new(Reverse { output, data: Vec::new() }))
    }
}

impl Write for Reverse {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.data.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        panic!("not supported")
    }
}

impl CompressionStream for Reverse {
    fn finish(mut self: Box<Self>) -> std::io::Result<()> {
        self.data.reverse();
        self.output.write_all(&self.data)
    }
}

#[tokio::test]
async fn providers_of_ones_own() {
    let app = app_with(|options| {
        options.providers.add(ReverseProvider).add_typed::<GzipCompressionProvider>();
    });
    let answer = app.get("/large", "gzip, br, reverse").await;
    assert_eq!(answer.encoding(), "reverse");
    assert!(answer.body.iter().rev().eq(text().repeat(200).as_bytes()));
    assert_eq!(app.get("/", "gzip").await.encoding(), "gzip");
    assert_eq!(app.get("/", "br").await.encoding(), "", "adding a provider replaces the defaults");
}

#[test]
fn the_services_are_required() {
    let error = try_app(|_| {}, endpoints).err().unwrap();
    assert!(error.message().contains("add_response_compression()"));
}

#[tokio::test]
async fn static_files() {
    let directory = tempfile::tempdir().unwrap();
    let script = text().repeat(20);
    std::fs::write(directory.path().join("app.js"), &script).unwrap();
    std::fs::write(directory.path().join("ready.js"), &script).unwrap();
    std::fs::write(directory.path().join("ready.js.br"), "ready").unwrap();
    let provider = Arc::new(PhysicalFileProvider::new(directory.path()).unwrap());
    let app = try_app(
        |services| _ = services.add_response_compression(),
        |app| {
            app.use_static_files_with(StaticFileOptions {
                file_provider: Some(provider),
                serve_precompressed_files: true,
                ..Default::default()
            });
        },
    )
    .unwrap();

    let original = app.send("GET", "/app.js", &[]).await;
    assert_eq!((original.text() == script, &*original.header("accept-ranges")), (true, "bytes"));
    // Files are compressed over HTTPS too.
    for uri in ["/app.js", "https://localhost/app.js"] {
        let answer = app.get(uri, "gzip").await;
        assert_eq!((&*answer.encoding(), answer.text() == script), ("gzip", true));
        assert_eq!(answer.header("etag"), format!("W/{}", original.header("etag")));
        assert_eq!(answer.header("accept-ranges"), "");
        let head = app.send("HEAD", uri, &[("Accept-Encoding", "gzip")]).await;
        assert_eq!((&*head.encoding(), head.header("content-length")), ("gzip", String::new()));
        assert_eq!((head.header("etag"), head.header("vary")), (answer.header("etag"), answer.header("vary")));
        // The weak tag still saves a download, but doesn't resume one.
        let tag = answer.header("etag");
        let same = app.send("GET", uri, &[("Accept-Encoding", "gzip"), ("If-None-Match", &tag)]).await;
        assert_eq!((same.status, &*same.header("vary"), same.body.len()), (304, "Accept-Encoding", 0));
        assert_eq!((same.header("etag"), same.header("accept-ranges")), (tag.clone(), String::new()));
        let plain = app.send("GET", uri, &[("If-None-Match", &tag)]).await;
        assert_eq!((plain.status, plain.header("etag")), (304, original.header("etag")));
        let resume = [("Accept-Encoding", "gzip"), ("Range", "bytes=5-"), ("If-Range", &tag)];
        let whole = app.send("GET", uri, &resume).await;
        assert_eq!((whole.status, &*whole.encoding(), whole.text() == script), (200, "gzip", true));
    }
    let part = app.send("GET", "/app.js", &[("Accept-Encoding", "gzip"), ("Range", "bytes=0-3")]).await;
    assert_eq!((part.status, &*part.encoding(), &*part.body), (206, "", &b"line"[..]));

    let ready = app.get("/ready.js", "gzip, br").await;
    assert_eq!((&*ready.encoding(), &*ready.body, &*ready.header("vary")), ("br", &b"ready"[..], "Accept-Encoding"));
    assert_eq!(ready.header("accept-ranges"), "bytes");
    let tag = ready.header("etag");
    let same = app.send("GET", "/ready.js", &[("Accept-Encoding", "gzip, br"), ("If-None-Match", &tag)]).await;
    assert_eq!((same.status, same.header("etag")), (304, tag));
    let other = app.get("/ready.js", "gzip").await;
    assert_eq!((&*other.encoding(), other.text() == script, &*other.header("vary")), ("gzip", true, "Accept-Encoding"));
}
