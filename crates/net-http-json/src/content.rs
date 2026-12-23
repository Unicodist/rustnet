//! `JsonContent` and `HttpContentJsonExtensions`.

use std::borrow::Cow;
use std::fmt;
use std::future::Future;

use bytes::Bytes;
use rustnet_net_http::headers::{HttpContentHeaders, MediaTypeHeaderValue};
use rustnet_net_http::{ByteArrayContent, HttpContent};
use rustnet_system::{Encoding, Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::JsonAsyncEnumerable;
use crate::error::{Position, from_slice};

/// `JsonContent`: a value as a JSON body, `application/json; charset=utf-8`
/// unless told otherwise.
///
/// ```
/// use rustnet_net_http::{HttpMethod, HttpRequestMessage};
/// use rustnet_net_http_json::JsonContent;
///
/// let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "https://example.com/tags")?;
/// request.content = Some(JsonContent::create(&["a", "b"])?.into());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct JsonContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    bytes: Bytes,
}

impl JsonContent {
    /// `JsonContent.Create(inputValue)`. Fails with `NotSupportedException`
    /// if the value has no JSON form (a map whose keys aren't strings or
    /// numbers) or its `Serialize` fails. NaN and infinite floats are written
    /// as `null`.
    pub fn create<T: Serialize + ?Sized>(input_value: &T) -> Result<Self> {
        let media_type = MediaTypeHeaderValue::with_char_set("application/json", Some("utf-8"))?;
        Self::create_with_media_type(input_value, media_type)
    }

    /// `JsonContent.Create(inputValue, mediaType)`: encoded in the `charset`
    /// of `media_type`, or UTF-8 without one. Fails with
    /// `InvalidOperationException` for an unknown `charset`.
    pub fn create_with_media_type<T: Serialize + ?Sized>(
        input_value: &T,
        media_type: MediaTypeHeaderValue,
    ) -> Result<Self> {
        let encoding = other_encoding(Some(&media_type))?;
        let json = serde_json::to_vec(input_value).map_err(|e| {
            Exception::of_kind(
                ExceptionKind::NotSupportedException,
                format!("The value could not be written as JSON: {e}."),
            )
        })?;
        let bytes = match encoding {
            Some(encoding) => encode(json, encoding),
            None => json,
        };
        let mut headers = HttpContentHeaders::new();
        headers.set_content_type(Some(media_type));
        Ok(JsonContent { headers, bytes: bytes.into() })
    }
}

/// JSON text in `encoding`, with what it can't represent escaped.
fn encode(json: Vec<u8>, encoding: Encoding) -> Vec<u8> {
    let json = String::from_utf8(json).expect("serde_json writes UTF-8");
    let bytes = encoding.get_bytes(&json);
    if json.is_ascii() || encoding.get_string(&bytes) == json {
        return bytes;
    }
    // Only strings have characters past ASCII, so an escape is always valid.
    let mut escaped = String::with_capacity(json.len() * 2);
    for c in json.chars() {
        if c.is_ascii() {
            escaped.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                escaped.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    encoding.get_bytes(&escaped)
}

impl From<JsonContent> for HttpContent {
    fn from(content: JsonContent) -> HttpContent {
        let mut bytes = ByteArrayContent::new(content.bytes);
        bytes.headers = content.headers;
        bytes.into()
    }
}

impl fmt::Debug for JsonContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonContent").field("headers", &self.headers).finish_non_exhaustive()
    }
}

/// The encoding a media type names, if it isn't UTF-8.
fn other_encoding(media_type: Option<&MediaTypeHeaderValue>) -> Result<Option<Encoding>> {
    let Some(name) = media_type.and_then(MediaTypeHeaderValue::char_set) else { return Ok(None) };
    let name = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')).unwrap_or(name);
    let encoding = Encoding::get_encoding(name).map_err(|e| {
        Exception::invalid_operation("The character set provided in ContentType is invalid.").with_inner(e)
    })?;
    Ok((encoding.code_page() != Encoding::UTF8.code_page()).then_some(encoding))
}

pub(crate) fn content_encoding(content: &HttpContent) -> Result<Option<Encoding>> {
    other_encoding(content.headers.content_type().as_ref())
}

pub(crate) const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// Reads the whole body as one JSON value.
pub(crate) async fn read<T: DeserializeOwned>(content: &mut HttpContent) -> Result<T> {
    let encoding = content_encoding(content)?;
    let bytes = content.read_as_bytes_async().await?;
    let json = match encoding {
        Some(encoding) => Cow::Owned(encoding.get_string(&bytes).into_bytes()),
        None => Cow::Borrowed(&bytes[..]),
    };
    let json = json.strip_prefix(BYTE_ORDER_MARK).unwrap_or(&json);
    from_slice(json, || "$".to_owned(), Position::default())
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for rustnet_net_http::HttpContent {}
}

/// `HttpContentJsonExtensions`: reads a body as JSON.
///
/// The body is decoded with the `charset` of its `Content-Type`, UTF-8 by
/// default; the media type itself is not checked, as in .NET.
pub trait HttpContentJsonExtensions: sealed::Sealed {
    /// `ReadFromJsonAsync<T>()`. Fails with `JsonException` (see
    /// [`JsonExceptionExt`](crate::JsonExceptionExt)) if the body is not
    /// valid JSON or not a `T`. The body is buffered, so it can be read
    /// again.
    ///
    /// ```
    /// use rustnet_net_http::{HttpContent, StringContent};
    /// use rustnet_net_http_json::HttpContentJsonExtensions;
    ///
    /// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
    /// let mut content: HttpContent = StringContent::new(r#"{"a": 1, "b": 2}"#).into();
    /// let map: std::collections::HashMap<String, i32> = content.read_from_json_async().await?;
    /// assert_eq!(map["b"], 2);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// # }).unwrap();
    /// ```
    fn read_from_json_async<T: DeserializeOwned>(&mut self) -> impl Future<Output = Result<T>> + Send;

    /// `ReadFromJsonAsync<T>(cancellationToken)`
    fn read_from_json_with_token_async<T: DeserializeOwned>(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<T>> + Send;

    /// `ReadFromJsonAsAsyncEnumerable<T>()`: the elements of a JSON array,
    /// one by one as they arrive. Streaming content is handed over, so it
    /// can't be read again.
    fn read_from_json_as_async_enumerable<T: DeserializeOwned>(&mut self) -> JsonAsyncEnumerable<'_, T>;

    /// `ReadFromJsonAsAsyncEnumerable<T>(cancellationToken)`
    fn read_from_json_as_async_enumerable_with_token<T: DeserializeOwned>(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> JsonAsyncEnumerable<'_, T>;
}

impl HttpContentJsonExtensions for HttpContent {
    async fn read_from_json_async<T: DeserializeOwned>(&mut self) -> Result<T> {
        read(self).await
    }

    async fn read_from_json_with_token_async<T: DeserializeOwned>(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> Result<T> {
        self.read_as_bytes_with_token_async(cancellation_token).await?;
        read(self).await
    }

    fn read_from_json_as_async_enumerable<T: DeserializeOwned>(&mut self) -> JsonAsyncEnumerable<'_, T> {
        self.read_from_json_as_async_enumerable_with_token(&CancellationToken::none())
    }

    fn read_from_json_as_async_enumerable_with_token<T: DeserializeOwned>(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> JsonAsyncEnumerable<'_, T> {
        JsonAsyncEnumerable::new(
            async move {
                let encoding = content_encoding(self)?;
                Ok((self.read_as_stream_async().await?, encoding))
            },
            usize::MAX,
            cancellation_token,
        )
    }
}
