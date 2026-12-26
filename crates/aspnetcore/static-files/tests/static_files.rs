//! Static files through the middleware pipeline, without a server.

use http::Request;
use http_body_util::BodyExt;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_aspnetcore_static_files::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_hosting_abstractions::IHostEnvironment;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_io::{MemoryStream, Stream};
use rustnet_system::{DateTimeOffset, Exception, ExceptionKind, Result};
use std::fs;
use std::path::Path;
use std::sync::Arc;

struct WebRoot(tempfile::TempDir);

impl IHostEnvironment for WebRoot {
    fn environment_name(&self) -> &str {
        "Production"
    }
    fn application_name(&self) -> &str {
        "tests"
    }
    fn content_root_path(&self) -> &Path {
        self.0.path()
    }
}

impl IWebHostEnvironment for WebRoot {
    fn web_root_path(&self) -> Option<&Path> {
        Some(self.0.path())
    }
    fn web_root_file_provider(&self) -> Arc<dyn IFileProvider> {
        Arc::new(PhysicalFileProvider::new(self.0.path()).unwrap())
    }
}

const BIG: usize = 300_000;

fn big() -> Vec<u8> {
    (0..BIG).map(|i| (i % 251) as u8).collect()
}

fn web_root() -> Arc<WebRoot> {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, content: &[u8]| fs::write(dir.path().join(path), content).unwrap();
    fs::create_dir_all(dir.path().join("docs/a b")).unwrap();
    fs::create_dir(dir.path().join("empty")).unwrap();
    write("index.html", b"<p>home");
    write("docs/index.html", b"<p>docs");
    write("docs/a b/default.htm", b"<p>space");
    write("0123456789.txt", b"0123456789");
    write("none.txt", b"");
    write("big.bin", &big());
    write("data.unknown", b"?");
    write(".env", b"KEY=1");
    Arc::new(WebRoot(dir))
}

struct App {
    app: HostingApplication,
    root: Arc<WebRoot>,
    _services: ServiceProvider,
}

fn app_with(
    services: impl FnOnce(&mut ServiceCollection),
    configure: impl FnOnce(&ApplicationBuilder, &EndpointRoutes),
) -> Result<App> {
    let root = web_root();
    let mut collection = ServiceCollection::new();
    collection.add_singleton_instance::<dyn IWebHostEnvironment>(root.clone());
    services(&mut collection);
    let services = collection.build_service_provider()?;
    let source = Arc::new(EndpointDataSource::new());
    let builder = ApplicationBuilder::new();
    builder.set_property(source.clone());
    builder.use_routing();
    configure(&builder, &EndpointRoutes::new(source));
    builder.use_endpoints();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
    Ok(App {
        app: HostingApplication::new(builder.build(&services)?, scopes, &NullLoggerFactory),
        root,
        _services: services,
    })
}

fn app(configure: impl FnOnce(&ApplicationBuilder)) -> App {
    app_with(|_| {}, |app, _| configure(app)).unwrap()
}

struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }
    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }
}

impl App {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Answer {
        let mut request = Request::builder().method(method).uri(path).header("Host", "example.com");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let (parts, body) = self.app.process_request(request, Arc::default(), 1).await.unwrap().into_parts();
        let body = body.collect().await.unwrap().to_bytes().to_vec();
        Answer { status: parts.status.as_u16(), headers: parts.headers, body }
    }

    async fn get(&self, path: &str) -> Answer {
        self.send("GET", path, &[]).await
    }
}

#[tokio::test]
async fn serves_files() {
    let app = app(|app| {
        app.use_static_files();
    });
    let answer = app.get("/index.html").await;
    assert_eq!((answer.status, answer.text()), (200, "<p>home"));
    assert_eq!((answer.header("content-type"), answer.header("content-length")), ("text/html", "7"));
    assert_eq!(answer.header("accept-ranges"), "bytes");
    assert!(answer.header("etag").starts_with('"') && answer.header("last-modified").ends_with(" GMT"));
    let head = app.send("HEAD", "/index.html", &[("Range", "bytes=0-1")]).await;
    assert_eq!((head.status, head.header("content-length"), head.body.len()), (200, "7", 0));
    assert_eq!(head.header("etag"), answer.header("etag"));
    let answer = app.get("/none.txt").await;
    assert_eq!((answer.status, answer.header("content-length"), answer.body.len()), (200, "0", 0));
    let answer = app.get("/docs/a%20b/default.htm").await;
    assert_eq!((answer.status, answer.text()), (200, "<p>space"));
    let answer = app.get("/big.bin").await;
    assert_eq!(answer.header("content-length"), BIG.to_string());
    assert!(answer.body == big(), "300 KB arrive in several pieces");
    for path in ["/", "/docs", "/docs/", "/missing.html", "/data.unknown", "/.env", "/../index.html.", "/index.html/"] {
        assert_eq!(app.get(path).await.status, 404, "{path}");
    }
    assert_eq!(app.send("POST", "/index.html", &[]).await.status, 404);
}

#[tokio::test]
async fn conditional_requests() {
    let app = app(|app| {
        app.use_static_files();
    });
    let first = app.get("/index.html").await;
    let (etag, date) = (first.header("etag"), first.header("last-modified"));
    for headers in [[("If-None-Match", etag)], [("If-Modified-Since", date)]] {
        for method in ["GET", "HEAD"] {
            let answer = app.send(method, "/index.html", &headers).await;
            assert_eq!((answer.status, answer.body.len()), (304, 0), "{headers:?}");
            assert_eq!((answer.header("etag"), answer.header("last-modified")), (etag, date));
            assert!(!answer.headers.contains_key("content-length"));
        }
    }
    let answer = app.send("GET", "/index.html", &[("If-Match", "\"other\"")]).await;
    assert_eq!((answer.status, answer.body.len()), (412, 0));
    assert!(!answer.headers.contains_key("etag"));
    // A changed file has another tag.
    fs::write(app.root.0.path().join("index.html"), "<p>changed").unwrap();
    let answer = app.send("GET", "/index.html", &[("If-None-Match", etag)]).await;
    assert_eq!((answer.status, answer.text()), (200, "<p>changed"));
}

#[tokio::test]
async fn ranges() {
    let app = app(|app| {
        app.use_static_files();
    });
    let path = "/0123456789.txt";
    for (range, status, content_range, body) in [
        ("bytes=2-4", 206, "bytes 2-4/10", "234"),
        ("bytes=7-", 206, "bytes 7-9/10", "789"),
        ("bytes=-2", 206, "bytes 8-9/10", "89"),
        ("bytes=10-", 416, "bytes */10", ""),
        ("bytes=0-1,4-5", 200, "", "0123456789"),
    ] {
        let answer = app.send("GET", path, &[("Range", range)]).await;
        assert_eq!((answer.status, answer.header("content-range"), answer.text()), (status, content_range, body));
        assert!(status == 416 || answer.header("content-length") == body.len().to_string(), "{range}");
    }
    let etag = app.get(path).await.header("etag").to_owned();
    let answer = app.send("GET", path, &[("Range", "bytes=1-2"), ("If-Range", &etag)]).await;
    assert_eq!(answer.text(), "12");
    let answer = app.send("GET", path, &[("Range", "bytes=1-2"), ("If-Range", "\"old\"")]).await;
    assert_eq!((answer.status, answer.text()), (200, "0123456789"));
    let answer = app.send("GET", "/big.bin", &[("Range", "bytes=1000-250000")]).await;
    assert!(answer.status == 206 && answer.body == big()[1000..=250_000]);
}

#[tokio::test]
async fn options() {
    let app = app_with(
        |_| {},
        |app, _| {
            let mut options = StaticFileOptions {
                request_path: "/files".into(),
                serve_unknown_file_types: true,
                default_content_type: Some("application/x-thing".into()),
                ..Default::default()
            };
            options.set_on_prepare_response(|response| {
                response.context.response().headers().set("X-Name", response.file.name())
            });
            options.set_on_prepare_response_async(|response| async move {
                response.context.response().headers().set("X-Async", "yes")
            });
            app.use_static_files_with(options);
        },
    )
    .unwrap();
    let answer = app.get("/FILES/data.unknown").await;
    assert_eq!((answer.status, answer.header("content-type")), (200, "application/x-thing"));
    assert_eq!((answer.header("x-name"), answer.header("x-async")), ("data.unknown", "yes"));
    assert_eq!(app.get("/index.html").await.status, 404);
    assert_eq!(app.get("/files").await.status, 404);

    let error = app_with(|_| {}, |app, _| _ = app.use_static_files_at("/files/")).err().unwrap();
    assert!(error.message().starts_with("Request path must not end in a slash"), "{error}");
}

#[tokio::test]
async fn options_from_the_services() {
    use rustnet_extensions_options::OptionsServiceCollectionExtensions;
    let app = app_with(
        |services| {
            services.configure::<StaticFileOptions>(|options| {
                options.serve_unknown_file_types = true;
                options.set_on_prepare_response(|response| {
                    response.context.response().headers().set("Cache-Control", "no-cache")
                });
            });
        },
        |app, routes| {
            app.use_static_files();
            routes.map_fallback_to_file("index.html");
        },
    )
    .unwrap();
    let answer = app.get("/data.unknown").await;
    assert_eq!((answer.status, answer.header("content-type")), (200, ""));
    let answer = app.get("/page").await;
    assert_eq!((answer.text(), answer.header("cache-control")), ("<p>home", "no-cache"));
}

#[tokio::test]
async fn default_files() {
    let app = app(|app| {
        app.use_file_server();
    });
    assert_eq!(app.get("/").await.text(), "<p>home");
    assert_eq!(app.get("/docs/").await.text(), "<p>docs");
    let answer = app.get("/docs?x=1&y=%20").await;
    assert_eq!((answer.status, answer.header("location")), (301, "/docs/?x=1&y=%20"));
    assert_eq!(app.get("/docs/a%20b").await.header("location"), "/docs/a%20b/");
    assert_eq!(app.get("//docs").await.header("location"), "/docs/", "not another host");
    for path in ["/empty", "/empty/", "/missing/"] {
        assert_eq!(app.get(path).await.status, 404, "{path}");
    }
    assert_eq!(app.send("POST", "/", &[]).await.status, 404);

    let app = self::app(|app| {
        app.map_branch("/base", |app| {
            app.use_file_server_at("/static");
        });
    });
    assert_eq!(app.get("/base/static/").await.text(), "<p>home");
    assert_eq!(app.get("/base/static").await.header("location"), "/base/static/");
    assert_eq!(app.get("/").await.status, 404);
}

#[tokio::test]
async fn endpoints_come_first_and_fallback_last() {
    let app = app_with(
        |_| {},
        |app, routes| {
            app.use_static_files();
            routes.map_get("/index.html", || "endpoint");
            routes.map_fallback_to_file("/docs/index.html");
        },
    )
    .unwrap();
    assert_eq!(app.get("/index.html").await.text(), "endpoint");
    assert_eq!(app.get("/0123456789.txt").await.text(), "0123456789");
    for path in ["/", "/some/page"] {
        let answer = app.get(path).await;
        assert_eq!((answer.status, answer.text(), answer.header("content-type")), (200, "<p>docs", "text/html"));
    }
    assert_eq!(app.get("/missing.js").await.status, 404);
    assert_eq!(app.send("POST", "/some/page", &[]).await.status, 405);

    let app = app_with(|_| {}, |_, routes| drop(routes.map_fallback_to_file("missing.html"))).unwrap();
    assert_eq!(app.get("/page").await.status, 404);
}

#[tokio::test]
async fn an_error_page_keeps_its_status() {
    let app = app(|app| {
        app.use_(|context, next| async move {
            context.response().set_status_code(404)?;
            next.invoke(context).await
        });
        app.use_static_files();
    });
    let answer = app.get("/index.html").await;
    assert_eq!((answer.status, answer.text(), answer.header("content-length")), (404, "<p>home", "7"));
    assert_eq!(answer.header("etag"), "");
    for headers in [("If-None-Match", "*"), ("If-Match", "\"other\""), ("Range", "bytes=0-1")] {
        let answer = app.send("GET", "/index.html", &[headers]).await;
        assert_eq!((answer.status, answer.text()), (404, "<p>home"), "{headers:?}");
    }
}

/// Files in memory, one of which has just been deleted.
struct Memory;
struct MemoryFile(&'static str, &'static str);

impl IFileInfo for MemoryFile {
    fn exists(&self) -> bool {
        true
    }
    fn length(&self) -> u64 {
        self.1.len() as u64
    }
    fn name(&self) -> &str {
        self.0
    }
    fn last_modified(&self) -> DateTimeOffset {
        DateTimeOffset::MIN_VALUE // clamped to 1970
    }
    fn create_read_stream(&self) -> Result<Box<dyn Stream + Send>> {
        match self.0 {
            "gone.txt" => Err(Exception::file_not_found("gone")),
            "locked.txt" => Err(Exception::unauthorized_access("locked")),
            _ => Ok(Box::new(MemoryStream::from_buffer(self.1.into()))),
        }
    }
}

impl IFileProvider for Memory {
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
        match subpath {
            "/a.txt" => Arc::new(MemoryFile("a.txt", "memory")),
            "/gone.txt" => Arc::new(MemoryFile("gone.txt", "gone")),
            "/locked.txt" | "/a.txt.br" => Arc::new(MemoryFile("locked.txt", "locked")),
            "/a.txt.gz" => Arc::new(MemoryFile("gone.txt", "gone")),
            _ => Arc::new(NotFoundFileInfo::new(subpath)),
        }
    }
    fn get_directory_contents(&self, _: &str) -> Arc<dyn IDirectoryContents> {
        Arc::new(NotFoundDirectoryContents)
    }
}

#[tokio::test]
async fn files_from_other_providers() {
    let app = app(|app| {
        app.use_static_files_with(StaticFileOptions { file_provider: Some(Arc::new(Memory)), ..Default::default() });
        app.run_terminal(|context| async move { context.response().write_async("next").await });
    });
    let answer = app.get("/a.txt").await;
    assert_eq!((answer.text(), answer.header("last-modified")), ("memory", "Thu, 01 Jan 1970 00:00:00 GMT"));
    assert_eq!(app.send("GET", "/a.txt", &[("Range", "bytes=3-")]).await.text(), "ory");
    let gone = app.get("/gone.txt").await;
    assert_eq!((gone.status, gone.text(), gone.header("etag")), (200, "next", ""));
    assert_eq!(app.get("/locked.txt").await.status, 500);
}

#[tokio::test]
async fn the_original_is_sent_if_the_compressed_file_cannot_be() {
    let app = app(|app| {
        app.use_static_files_with(StaticFileOptions {
            file_provider: Some(Arc::new(Memory)),
            serve_precompressed_files: true,
            ..Default::default()
        });
    });
    let original = app.get("/a.txt").await;
    for encoding in ["br", "gzip"] {
        let answer = app.send("GET", "/a.txt", &[("Accept-Encoding", encoding)]).await;
        assert_eq!((answer.status, answer.text(), answer.header("content-encoding")), (200, "memory", ""));
        assert_eq!((answer.header("etag"), answer.header("vary")), (original.header("etag"), "Accept-Encoding"));
        assert_eq!(answer.header("content-length"), "6");
    }
}

/// Replaces the file after the first time it is looked up.
struct Replaced(PhysicalFileProvider, std::sync::Once);

impl IFileProvider for Replaced {
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
        let file = self.0.get_file_info(subpath);
        self.1.call_once(|| fs::write(file.physical_path().unwrap(), "<p>a longer page").unwrap());
        file
    }
    fn get_directory_contents(&self, subpath: &str) -> Arc<dyn IDirectoryContents> {
        self.0.get_directory_contents(subpath)
    }
}

#[tokio::test]
async fn a_file_replaced_meanwhile_is_sent_whole() {
    let root = web_root();
    let files = Replaced(PhysicalFileProvider::new(root.0.path()).unwrap(), std::sync::Once::new());
    let app = app(|app| {
        app.use_static_files_with(StaticFileOptions { file_provider: Some(Arc::new(files)), ..Default::default() });
    });
    let first = app.get("/index.html").await;
    assert_eq!((first.text(), first.header("content-length")), ("<p>a longer page", "16"));
    assert_eq!(app.get("/index.html").await.header("etag"), first.header("etag"));
}

#[tokio::test]
async fn send_file() {
    let app = app(|app| {
        app.run_terminal(|context| async move {
            let environment = context.request_services().get_required_service::<dyn IWebHostEnvironment>()?;
            let path = environment.web_root_path().unwrap().join("0123456789.txt");
            let response = context.response();
            match &*context.request().path() {
                "/all" => response.send_file_async(path).await,
                "/part" => response.send_file_range_async(path, 3, Some(4)).await,
                "/rest" => response.send_file_range_async(path, 8, None).await,
                "/end" => response.send_file_range_async(path, 10, None).await,
                "/file" => {
                    let file = environment.web_root_file_provider().get_file_info("/big.bin");
                    response.send_file_info_async(file, 5, None).await
                }
                "/too-far" => {
                    let error = response.send_file_range_async(&path, 11, None).await.unwrap_err();
                    assert!(error.is(&ExceptionKind::ArgumentOutOfRangeException));
                    let error = response.send_file_range_async(&path, 5, Some(6)).await.unwrap_err();
                    assert!(error.is(&ExceptionKind::ArgumentOutOfRangeException));
                    response.write_async("refused").await
                }
                _ => {
                    let error = response.send_file_async(path.with_extension("no")).await.unwrap_err();
                    assert!(error.is(&ExceptionKind::FileNotFoundException), "{error}");
                    assert!(!response.has_started());
                    response.write_async("missing").await
                }
            }
        });
    });
    for (path, body) in [
        ("/all", "0123456789"),
        ("/part", "3456"),
        ("/rest", "89"),
        ("/end", ""),
        ("/too-far", "refused"),
        ("/missing", "missing"),
    ] {
        assert_eq!(app.get(path).await.text(), body, "{path}");
    }
    assert!(app.get("/file").await.body == big()[5..]);
}

#[tokio::test]
async fn precompressed_files() {
    let app = app(|app| {
        app.use_static_files_with(StaticFileOptions {
            serve_precompressed_files: true,
            on_prepare_response: Some(Arc::new(|response| {
                response.context.response().headers().set("X-File", response.file.name())
            })),
            ..Default::default()
        });
    });
    let write = |name: &str, content: &str| fs::write(app.root.0.path().join(name), content).unwrap();
    write("app.js", "original");
    write("app.js.br", "brotli");
    write("app.js.gz", "gzip!");
    write("old.js", "new");
    write("old.js.br", "stale");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(100);
    fs::File::options().write(true).open(app.root.0.path().join("old.js.br")).unwrap().set_modified(old).unwrap();
    write("only.js.br", "no original");
    fs::create_dir(app.root.0.path().join("index.html.br")).unwrap();

    let get = |path, accept| {
        let app = &app;
        async move { app.send("GET", path, &[("Accept-Encoding", accept)]).await }
    };
    let mut tags = Vec::new();
    for (accept, encoding, body) in [
        ("gzip, deflate, br, zstd", "br", "brotli"),
        ("gzip", "gzip", "gzip!"),
        ("zstd", "", "original"),
        ("identity;q=1, *;q=0", "", "original"),
        // Any but the ones it names: there is no zstd file.
        ("br;q=0, gzip;q=0, *", "", "original"),
        ("br;q=0, *", "gzip", "gzip!"),
        (",", "", "original"),
    ] {
        let answer = get("/app.js", accept).await;
        assert_eq!((answer.header("content-encoding"), answer.text()), (encoding, body), "{accept}");
        assert_eq!(answer.header("content-length"), body.len().to_string());
        assert_eq!((answer.header("content-type"), answer.header("vary")), ("text/javascript", "Accept-Encoding"));
        assert_eq!(answer.header("x-file"), "app.js");
        let headers = [("Accept-Encoding", accept), ("If-None-Match", answer.header("etag"))];
        let same = app.send("GET", "/app.js", &headers).await;
        assert_eq!((same.status, same.header("vary"), same.header("etag")), (304, "Accept-Encoding", headers[1].1));
        assert!(!same.headers.contains_key("content-encoding"));
        let head = app.send("HEAD", "/app.js", &headers[..1]).await;
        assert_eq!(
            (head.header("content-encoding"), head.header("content-length")),
            (encoding, &*body.len().to_string())
        );
        tags.push(answer.header("etag").to_owned());
    }
    assert_ne!(tags[0], tags[1]);
    assert_ne!(tags[0], tags[2]);
    assert_eq!(tags[2], tags[3]);
    assert_eq!(app.get("/app.js").await.header("vary"), "Accept-Encoding");

    // A range is of what is sent, and only of the same version.
    let (br, original, date) = (&*tags[0], &*tags[2], app.get("/app.js").await.header("last-modified").to_owned());
    for (condition, status, body) in [(br, 206, "ro"), (original, 200, "brotli"), (&*date, 200, "brotli")] {
        let headers = [("Accept-Encoding", "br"), ("Range", "bytes=1-2"), ("If-Range", condition)];
        let answer = app.send("GET", "/app.js", &headers).await;
        assert_eq!((answer.status, answer.text(), answer.header("content-encoding")), (status, body, "br"));
    }

    let unmodified = [("Accept-Encoding", "br"), ("Range", "bytes=1-2"), ("If-Unmodified-Since", &date)];
    let answer = app.send("GET", "/app.js", &unmodified).await;
    assert_eq!((answer.status, answer.text()), (200, "brotli"));
    let answer = app.send("GET", "/app.js", &[unmodified[0], unmodified[1], unmodified[2], ("If-Match", br)]).await;
    assert_eq!((answer.status, answer.text()), (206, "ro"));

    let stale = get("/old.js", "br").await;
    assert_eq!((stale.text(), stale.header("vary")), ("new", ""));
    let directory = get("/index.html", "br").await;
    assert_eq!((directory.text(), directory.header("vary")), ("<p>home", ""));
    assert_eq!(get("/only.js", "br").await.status, 404);
    assert_eq!(get("/app.js.br", "br").await.status, 404);
}
