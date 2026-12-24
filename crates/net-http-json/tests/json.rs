//! End-to-end tests against a small server on 127.0.0.1.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use rustnet_net_http::headers::MediaTypeHeaderValue;
use rustnet_net_http::*;
use rustnet_net_http_json::*;
use rustnet_system::{DateOnly, DateTimeOffset, Decimal, Encoding, Exception, ExceptionKind, Guid, decimal};
use rustnet_threading::CancellationTokenSource;
use rustnet_uri::Uri;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    first_name: String,
    age: u32,
}

fn ada() -> User {
    User { first_name: "Ada".into(), age: 36 }
}

const ADA: &str = r#"{"firstName":"Ada","age":36}"#;

/// Reads one request: its first line, headers and body.
async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buf = Vec::new();
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if stream.read_buf(&mut buf).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(buf[..end].to_vec()).unwrap().to_ascii_lowercase();
    let length = head.split("content-length: ").nth(1).map_or(0, |l| l.lines().next().unwrap().parse().unwrap());
    let mut body = buf[end + 4..].to_vec();
    while body.len() < length {
        stream.read_buf(&mut body).await.ok()?;
    }
    Some((head, String::from_utf8_lossy(&body).into_owned()))
}

async fn reply(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len());
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
}

async fn chunk(stream: &mut TcpStream, text: &str) {
    stream.write_all(format!("{:x}\r\n{text}\r\n", text.len()).as_bytes()).await.unwrap();
}

async fn connection(mut stream: TcpStream) {
    while let Some((head, body)) = read_request(&mut stream).await {
        let mut line = head.split(' ');
        let (method, path) = (line.next().unwrap(), line.next().unwrap());
        match path {
            "/user" => reply(&mut stream, "200 OK", ADA.as_bytes()).await,
            "/null" => reply(&mut stream, "200 OK", b"null").await,
            "/bad" => reply(&mut stream, "200 OK", b"{\n  \"firstName\": \"Ada\",\n  \"age\": \"x\"\n}").await,
            "/error" => reply(&mut stream, "500 Internal Server Error", b"[1]").await,
            "/echo" => {
                assert!(head.contains("content-type: application/json; charset=utf-8"), "{head}");
                reply(&mut stream, "200 OK", format!("[\"{method}\",{body}]").as_bytes()).await;
            }
            "/moved" => {
                stream.write_all(b"HTTP/1.1 307 Moved\r\nLocation: /echo\r\nContent-Length: 0\r\n\r\n").await.unwrap();
            }
            "/slow-array" => {
                stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
                chunk(&mut stream, "[{\"firstName\":\"A").await;
                chunk(&mut stream, "da\",\"age\":36},").await;
                // The rest only comes after the next request on another
                // connection would have timed out.
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            "/long-element" => {
                stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
                chunk(&mut stream, "[\"short\",\"").await;
                // Endless, unless the client hangs up.
                while stream.write_all(b"4\r\nabcd\r\n").await.is_ok() {}
                return;
            }
            "/numbers" => {
                stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
                chunk(&mut stream, "[").await;
                for i in 0..1000 {
                    chunk(&mut stream, &format!("{}{i}", if i > 0 { "," } else { "" })).await;
                }
                chunk(&mut stream, "]").await;
                stream.write_all(b"0\r\n\r\n").await.unwrap();
            }
            _ => reply(&mut stream, "404 Not Found", b"").await,
        }
    }
}

async fn serve() -> (HttpClient, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(connection(stream));
        }
    });
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    let mut client = HttpClient::with_handler(handler);
    client.set_base_address(Some(format!("http://{addr}/").parse().unwrap())).unwrap();
    (client, addr)
}

fn assert_kind(ex: &Exception, kind: ExceptionKind) {
    assert_eq!(ex.kind(), &kind, "{ex:?}");
}

fn content(text: &str) -> HttpContent {
    StringContent::new(text).into()
}

#[tokio::test]
async fn get_and_delete() {
    let (client, _) = serve().await;
    assert_eq!(client.get_from_json_async::<User>("user").await.unwrap(), ada());
    assert_eq!(client.delete_from_json_async::<User>("user").await.unwrap(), ada());
    let source = CancellationTokenSource::new();
    assert_eq!(client.get_from_json_with_token_async::<User>("user", &source.token()).await.unwrap(), ada());
    assert_eq!(client.get_from_json_async::<Option<User>>("null").await.unwrap(), None);
    assert_kind(&client.get_from_json_async::<User>("null").await.unwrap_err(), ExceptionKind::JsonException);
    source.cancel();
    let ex = client.delete_from_json_with_token_async::<User>("user", &source.token()).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::TaskCanceledException);
}

#[tokio::test]
async fn status_is_checked_before_the_body() {
    let (client, _) = serve().await;
    let ex = client.get_from_json_async::<Vec<i32>>("error").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.status_code(), Some(HttpStatusCode::INTERNAL_SERVER_ERROR));
    let mut items = client.get_from_json_as_async_enumerable::<i32>("error");
    assert_eq!(items.move_next_async().await.unwrap_err().status_code(), Some(HttpStatusCode::INTERNAL_SERVER_ERROR));
    assert!(items.move_next_async().await.unwrap().is_none());
}

#[tokio::test]
async fn send_json() {
    let (client, _) = serve().await;
    let token = CancellationTokenSource::new().token();
    for (method, response) in [
        ("post", client.post_as_json_async("echo", &ada()).await),
        ("put", client.put_as_json_async("echo", &ada()).await),
        ("patch", client.patch_as_json_async("echo", &ada()).await),
        ("post", client.post_as_json_with_token_async("echo", &ada(), &token).await),
        ("put", client.put_as_json_with_token_async("echo", &ada(), &token).await),
        ("patch", client.patch_as_json_with_token_async("echo", &ada(), &token).await),
        // The body is sent again after a 307.
        ("post", client.post_as_json_async("moved", &ada()).await),
    ] {
        let echoed: (String, User) = response.unwrap().content.read_from_json_async().await.unwrap();
        assert_eq!(echoed, (method.to_owned(), ada()));
    }
    // Unsized values, and one that isn't JSON.
    let mut response = client.post_as_json_async("echo", "text").await.unwrap();
    assert_eq!(response.content.read_from_json_async::<(String, String)>().await.unwrap().1, "text");
    let ex = client.post_as_json_async("echo", &HashMap::from([((1, 2), 3)])).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::NotSupportedException);
}

#[tokio::test]
async fn futures_are_send() {
    let (client, _) = serve().await;
    let client = std::sync::Arc::new(client);
    let task = tokio::spawn(async move {
        let user: User = client.get_from_json_async("user").await?;
        client.post_as_json_async("echo", &user).await?.content.read_from_json_async::<(String, User)>().await
    });
    assert_eq!(task.await.unwrap().unwrap().1, ada());
}

#[tokio::test]
async fn errors_say_where() {
    let (client, _) = serve().await;
    let ex = client.get_from_json_async::<User>("bad").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::JsonException);
    assert_eq!((ex.path(), ex.line_number(), ex.byte_position_in_line()), (Some("$.age"), Some(2), Some(12)));
    assert_eq!(
        ex.message(),
        "invalid type: string \"x\", expected u32. Path: $.age | LineNumber: 2 | BytePositionInLine: 12."
    );

    let ex = content("[1, 2,, 3]").read_from_json_async::<Vec<i32>>().await.unwrap_err();
    assert_eq!((ex.path(), ex.byte_position_in_line()), (Some("$[2]"), Some(6)));
    let ex = content(r#"{"a b": {"c": [true, 1]}}"#)
        .read_from_json_async::<HashMap<String, HashMap<String, Vec<bool>>>>()
        .await
        .unwrap_err();
    assert_eq!(ex.path(), Some("$['a b'].c[1]"));
    for text in ["", "{", "[1] x", "{\"firstName\":\"Ada\"}"] {
        assert_kind(&content(text).read_from_json_async::<User>().await.unwrap_err(), ExceptionKind::JsonException);
    }
    // Not a JsonException.
    assert_eq!(Exception::new("x").with_data("Path", "$").path(), None);
}

#[tokio::test]
async fn system_types() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Order {
        id: Guid,
        placed: DateTimeOffset,
        due: Option<DateOnly>,
        total: Decimal,
        link: Uri,
    }

    let text = r#"{"id":"0f8fad5b-d9cb-469f-a165-70867728950e","placed":"2026-12-24T10:32:09.5+05:45","due":null,"total":0.1234567890123456789012345600,"link":"/orders/7"}"#;
    let order: Order = content(text).read_from_json_async().await.unwrap();
    assert_eq!(order.total, decimal!(0.1234567890123456789012345600));
    assert_eq!(HttpContent::from(JsonContent::create(&order).unwrap()).read_as_string_async().await.unwrap(), text);

    let bad = text.replace("0.1234567890123456789012345600", "true");
    let ex = content(&bad).read_from_json_async::<Order>().await.unwrap_err();
    assert_eq!((ex.path(), ex.line_number()), (Some("$.total"), Some(0)), "{ex}");
    let bad = text.replace("2026-12-24T", "24.12.2026 ");
    let ex = content(&bad).read_from_json_async::<Order>().await.unwrap_err();
    assert_eq!(ex.path(), Some("$.placed"), "{ex}");
    assert!(ex.message().starts_with("The JSON value could not be converted to System.DateTimeOffset. Path"), "{ex}");
    let ex = content("[1.5, 1e40]").read_from_json_async::<Vec<Decimal>>().await.unwrap_err();
    assert_eq!((ex.path(), ex.line_number()), (Some("$[1]"), Some(0)), "{ex}");
    let ex = content("1e40").read_from_json_async::<Decimal>().await.unwrap_err();
    assert_eq!((ex.path(), ex.line_number()), (Some("$"), Some(0)), "{ex}");
}

#[tokio::test]
async fn encodings() {
    for (charset, bytes) in [
        ("utf-16", Encoding::UNICODE.get_bytes("[\"é€\"]")),
        ("\"utf-16\"", [b"\xFF\xFE".to_vec(), Encoding::UNICODE.get_bytes("[\"é€\"]")].concat()),
        ("utf-8", b"\xEF\xBB\xBF[\"\xC3\xA9\xE2\x82\xAC\"]".to_vec()),
    ] {
        for size in [1, 100] {
            let body = StreamContent::with_buffer_size(std::io::Cursor::new(bytes.clone()), size);
            let mut body: HttpContent = body.into();
            body.headers.add("Content-Type", &format!("application/json; charset={charset}")).unwrap();
            let mut items = body.read_from_json_as_async_enumerable::<String>();
            assert_eq!(items.move_next_async().await.unwrap().as_deref(), Some("é€"), "{charset}");
            assert_eq!(items.move_next_async().await.unwrap(), None);
        }
        let mut body: HttpContent = ByteArrayContent::new(bytes).into();
        body.headers.add("Content-Type", &format!("application/json; charset={charset}")).unwrap();
        // Buffered, so it can be read twice.
        for _ in 0..2 {
            assert_eq!(body.read_from_json_async::<Vec<String>>().await.unwrap(), ["é€"]);
        }
    }

    let media_type = MediaTypeHeaderValue::with_char_set("application/problem+json", Some("utf-16")).unwrap();
    let mut body: HttpContent = JsonContent::create_with_media_type(&["é"], media_type).unwrap().into();
    assert_eq!(body.headers.content_type().unwrap().to_string(), "application/problem+json; charset=utf-16");
    assert_eq!(body.read_as_byte_array_async().await.unwrap(), Encoding::UNICODE.get_bytes("[\"é\"]"));
    assert_eq!(body.read_from_json_async::<Vec<String>>().await.unwrap(), ["é"]);

    // What the charset can't represent is escaped.
    for charset in ["us-ascii", "iso-8859-1"] {
        let media_type = MediaTypeHeaderValue::with_char_set("application/json", Some(charset)).unwrap();
        let mut body: HttpContent = JsonContent::create_with_media_type("é€😀\n", media_type).unwrap().into();
        assert_eq!(body.read_from_json_async::<String>().await.unwrap(), "é€😀\n", "{charset}");
    }

    let media_type = MediaTypeHeaderValue::with_char_set("application/json", Some("nope")).unwrap();
    assert_kind(
        &JsonContent::create_with_media_type(&1, media_type).unwrap_err(),
        ExceptionKind::InvalidOperationException,
    );
    let mut body = content("1");
    body.headers.clear();
    body.headers.add("Content-Type", "application/json; charset=nope").unwrap();
    assert_kind(&body.read_from_json_async::<i32>().await.unwrap_err(), ExceptionKind::InvalidOperationException);
}

#[tokio::test]
async fn floats_are_exact() {
    for value in [0.1 + 0.2, 1e23, f64::MAX, 5e-324, 2.225_073_858_507_201e-308, 7.038_531e-26] {
        let mut body: HttpContent = JsonContent::create(&value).unwrap().into();
        assert_eq!(body.read_from_json_async::<f64>().await.unwrap(), value);
    }
}

#[tokio::test]
async fn arrays_stream() {
    let (client, _) = serve().await;
    let mut numbers = client.get_from_json_as_async_enumerable::<u32>("numbers");
    for i in 0..1000 {
        assert_eq!(numbers.move_next_async().await.unwrap(), Some(i));
    }
    assert_eq!(numbers.move_next_async().await.unwrap(), None);
    assert_eq!(numbers.move_next_async().await.unwrap(), None);
}

#[tokio::test]
async fn elements_come_before_the_end_and_can_be_canceled() {
    let (client, _) = serve().await;
    let source = CancellationTokenSource::new();
    let mut users = client.get_from_json_as_async_enumerable_with_token::<User>("slow-array", &source.token());
    let first = tokio::time::timeout(Duration::from_secs(10), users.move_next_async()).await.unwrap();
    assert_eq!(first.unwrap(), Some(ada()));
    source.cancel_after(Duration::from_millis(20)).unwrap();
    let next = tokio::time::timeout(Duration::from_secs(10), users.move_next_async()).await.unwrap();
    assert_kind(&next.unwrap_err(), ExceptionKind::TaskCanceledException);
    assert_eq!(users.move_next_async().await.unwrap(), None);
}

#[tokio::test]
async fn array_errors_say_where() {
    let mut body = content("[1,\n 2, {\n\"a\": x}]");
    let mut items = body.read_from_json_as_async_enumerable::<serde_json_value::Value>();
    assert!(items.move_next_async().await.unwrap().is_some());
    assert!(items.move_next_async().await.unwrap().is_some());
    let ex = items.move_next_async().await.unwrap_err();
    assert_eq!((ex.path(), ex.line_number(), ex.byte_position_in_line()), (Some("$[2].a"), Some(2), Some(5)));

    let mut body = content("[1, 2, true]");
    let mut items = body.read_from_json_as_async_enumerable::<i32>();
    items.move_next_async().await.unwrap();
    items.move_next_async().await.unwrap();
    let ex = items.move_next_async().await.unwrap_err();
    assert_eq!((ex.path(), ex.line_number(), ex.byte_position_in_line()), (Some("$[2]"), Some(0), Some(11)));

    assert_kind(
        &content("{}").read_from_json_as_async_enumerable::<i32>().move_next_async().await.unwrap_err(),
        ExceptionKind::JsonException,
    );
}

/// Any JSON value, for tests that only care about the text.
mod serde_json_value {
    use std::collections::HashMap;

    #[derive(Debug, serde::Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    pub enum Value {
        Number(f64),
        Object(HashMap<String, Value>),
    }
}

#[tokio::test]
async fn the_buffer_limit_applies() {
    let (mut client, _) = serve().await;
    client.set_max_response_content_buffer_size(10).unwrap();
    let ex = client.get_from_json_async::<User>("user").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    let ex = client.get_from_json_as_async_enumerable::<User>("user").move_next_async().await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.http_request_error(), HttpRequestError::ConfigurationLimitExceeded);
    // Without a Content-Length it applies to each element.
    let mut items = client.get_from_json_as_async_enumerable::<String>("long-element");
    assert_eq!(items.move_next_async().await.unwrap().as_deref(), Some("short"));
    let ex = items.move_next_async().await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::ConfigurationLimitExceeded);
    let mut numbers = client.get_from_json_as_async_enumerable::<u32>("numbers");
    let mut count = 0;
    while numbers.move_next_async().await.unwrap().is_some() {
        count += 1;
    }
    assert_eq!(count, 1000);
}
