//! `MultipartContent` and `MultipartFormDataContent`.

use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::{Bytes, BytesMut};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use rustnet_system::{Convert, Exception, Guid, Result};
use sync_wrapper::SyncWrapper;

use super::{BoxBody, HttpContent, Payload, consumed};
use crate::headers::rules::quote;
use crate::headers::{HttpContentHeaders, MediaTypeHeaderValue, NameValueHeaderValue};

/// `MultipartContent`: several contents in one body, separated by a
/// boundary (`multipart/mixed` by default).
///
/// The body streams part by part; it is only copied into one buffer when
/// every part is already in memory.
pub struct MultipartContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    boundary: String,
    parts: Vec<HttpContent>,
}

fn validate_boundary(boundary: &str) -> Result<()> {
    // RFC 2046 section 5.1.1: 1 to 70 characters from bchars, not ending in a space.
    if boundary.is_empty() || boundary.len() > 70 {
        return Err(Exception::argument_out_of_range(
            "boundary",
            format!(
                "The field cannot be longer than 70 characters. (Parameter 'boundary')\nActual value was {boundary}."
            ),
        ));
    }
    if boundary.ends_with(' ') || !boundary.bytes().all(|b| b.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&b))
    {
        return Err(Exception::argument("boundary", format!("The format of value '{boundary}' is invalid.")));
    }
    Ok(())
}

impl MultipartContent {
    /// `new MultipartContent()`: `multipart/mixed` with a random boundary.
    pub fn new() -> Self {
        Self::with_subtype("mixed").expect("valid subtype")
    }

    /// `new MultipartContent(subtype)`
    pub fn with_subtype(subtype: &str) -> Result<Self> {
        Self::with_boundary(subtype, &Guid::new_guid().to_string())
    }

    /// `new MultipartContent(subtype, boundary)`. Fails with
    /// `ArgumentException` for a boundary RFC 2046 doesn't allow.
    pub fn with_boundary(subtype: &str, boundary: &str) -> Result<Self> {
        validate_boundary(boundary)?;
        let mut media_type = MediaTypeHeaderValue::new(&format!("multipart/{subtype}"))?;
        media_type.parameters_mut().push(NameValueHeaderValue::with_value("boundary", &quote(boundary))?);
        let mut headers = HttpContentHeaders::new();
        headers.set_content_type(Some(media_type));
        Ok(MultipartContent { headers, boundary: boundary.to_owned(), parts: Vec::new() })
    }

    /// The boundary between parts.
    pub fn boundary(&self) -> &str {
        &self.boundary
    }

    /// `Add(content)`
    pub fn add(&mut self, content: impl Into<HttpContent>) {
        self.parts.push(content.into());
    }

    /// The parts added so far.
    pub fn parts(&self) -> &[HttpContent] {
        &self.parts
    }

    fn part_header(&self, index: usize, part: &HttpContent) -> Bytes {
        let mut out = String::new();
        if index > 0 {
            out.push_str("\r\n");
        }
        out.push_str("--");
        out.push_str(&self.boundary);
        out.push_str("\r\n");
        out.push_str(&part.part_headers());
        out.push_str("\r\n");
        Bytes::from(out)
    }

    fn into_content(mut self) -> HttpContent {
        let footer = Bytes::from(if self.parts.is_empty() {
            format!("--{0}\r\n\r\n--{0}--\r\n", self.boundary)
        } else {
            format!("\r\n--{}--\r\n", self.boundary)
        });
        let mut segments = VecDeque::new();
        let mut length = Some(footer.len() as u64);
        let parts = std::mem::take(&mut self.parts);
        for (i, mut part) in parts.into_iter().enumerate() {
            let header = self.part_header(i, &part);
            length = length.and_then(|l| Some(l + header.len() as u64 + part.try_compute_length()?));
            segments.push_back(Segment::Bytes(header));
            segments.push_back(match part.take_payload() {
                Payload::Buffered(b) => Segment::Bytes(b),
                Payload::Streaming(s) => Segment::Body(s),
                Payload::Consumed => Segment::Error(consumed()),
            });
        }
        segments.push_back(Segment::Bytes(footer));
        let mut headers = self.headers;
        if let Some(length) = length {
            let _ = headers.set_content_length(Some(length as i64));
        }
        if segments.iter().all(|s| matches!(s, Segment::Bytes(_))) {
            let mut buf = BytesMut::with_capacity(length.unwrap_or(0) as usize);
            for s in segments {
                if let Segment::Bytes(b) = s {
                    buf.extend_from_slice(&b);
                }
            }
            return HttpContent::buffered(buf.freeze(), headers);
        }
        HttpContent::streaming(ChainBody { segments }.boxed_unsync(), headers)
    }
}

impl Default for MultipartContent {
    fn default() -> Self {
        Self::new()
    }
}

impl From<MultipartContent> for HttpContent {
    fn from(c: MultipartContent) -> HttpContent {
        c.into_content()
    }
}

impl fmt::Debug for MultipartContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultipartContent").field("headers", &self.headers).field("parts", &self.parts).finish()
    }
}

enum Segment {
    Bytes(Bytes),
    Body(SyncWrapper<BoxBody>),
    Error(Exception),
}

struct ChainBody {
    segments: VecDeque<Segment>,
}

impl Body for ChainBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        let this = self.get_mut();
        loop {
            match this.segments.front_mut() {
                None => return Poll::Ready(None),
                Some(Segment::Bytes(_)) => {
                    let Some(Segment::Bytes(b)) = this.segments.pop_front() else { unreachable!() };
                    if !b.is_empty() {
                        return Poll::Ready(Some(Ok(Frame::data(b))));
                    }
                }
                Some(Segment::Error(_)) => {
                    let Some(Segment::Error(e)) = this.segments.pop_front() else { unreachable!() };
                    this.segments.clear();
                    return Poll::Ready(Some(Err(e)));
                }
                Some(Segment::Body(body)) => match ready!(Pin::new(body.get_mut()).poll_frame(cx)) {
                    None => {
                        this.segments.pop_front();
                    }
                    Some(Err(e)) => {
                        this.segments.clear();
                        return Poll::Ready(Some(Err(e)));
                    }
                    Some(Ok(frame)) => match frame.into_data() {
                        Ok(data) if !data.is_empty() => return Poll::Ready(Some(Ok(Frame::data(data)))),
                        // Trailers of a part can't be sent inside a multipart body.
                        _ => {}
                    },
                },
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.segments.is_empty()
    }
}

/// `MultipartFormDataContent`: an HTML form with fields and files
/// (`multipart/form-data`).
///
/// ```
/// use rustnet_net_http::{ByteArrayContent, HttpContent, MultipartFormDataContent, StringContent};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let mut form = MultipartFormDataContent::with_boundary("XyZ")?;
/// form.add_with_name(StringContent::new("Ada"), "name");
/// form.add_with_file_name(ByteArrayContent::new(&b"PNG"[..]), "avatar", "ada.png");
/// let mut content: HttpContent = form.into();
/// assert_eq!(content.headers.content_type().unwrap().to_string(), "multipart/form-data; boundary=\"XyZ\"");
/// let body = content.read_as_string_async().await?;
/// assert!(body.starts_with("--XyZ\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: form-data; name=\"name\"\r\n"));
/// assert!(body.contains("filename=\"ada.png\"; filename*=utf-8''ada.png"));
/// assert!(body.ends_with("\r\n--XyZ--\r\n"));
/// # Ok::<(), rustnet_system::Exception>(())
/// # }).unwrap();
/// ```
pub struct MultipartFormDataContent(MultipartContent);

impl MultipartFormDataContent {
    /// `new MultipartFormDataContent()`
    pub fn new() -> Self {
        MultipartFormDataContent(MultipartContent::with_subtype("form-data").expect("valid subtype"))
    }

    /// `new MultipartFormDataContent(boundary)`
    pub fn with_boundary(boundary: &str) -> Result<Self> {
        Ok(MultipartFormDataContent(MultipartContent::with_boundary("form-data", boundary)?))
    }

    /// `Headers`
    pub fn headers(&mut self) -> &mut HttpContentHeaders {
        &mut self.0.headers
    }

    /// The boundary between parts.
    pub fn boundary(&self) -> &str {
        self.0.boundary()
    }

    /// `Add(content)`: a part with a `form-data` disposition (added if the
    /// content has none).
    pub fn add(&mut self, content: impl Into<HttpContent>) {
        let mut content = content.into();
        if !content.headers.contains("Content-Disposition") {
            let _ = content.headers.add("Content-Disposition", "form-data");
        }
        self.0.add(content);
    }

    /// `Add(content, name)`: a form field.
    pub fn add_with_name(&mut self, content: impl Into<HttpContent>, name: &str) {
        let mut content = content.into();
        let value = format!("form-data; name={}", encode_quoted(name));
        content.headers.remove("Content-Disposition");
        let _ = content.headers.try_add_without_validation("Content-Disposition", &value);
        self.0.add(content);
    }

    /// `Add(content, name, fileName)`: a file field. The file name is sent
    /// both as `filename` and as RFC 5987 `filename*`, as .NET does.
    pub fn add_with_file_name(&mut self, content: impl Into<HttpContent>, name: &str, file_name: &str) {
        let mut content = content.into();
        let mut star = String::from("utf-8''");
        for &b in file_name.as_bytes() {
            if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
                star.push(char::from(b));
            } else {
                star.push_str(&format!("%{b:02X}"));
            }
        }
        let value =
            format!("form-data; name={}; filename={}; filename*={star}", encode_quoted(name), encode_quoted(file_name));
        content.headers.remove("Content-Disposition");
        let _ = content.headers.try_add_without_validation("Content-Disposition", &value);
        self.0.add(content);
    }
}

/// Quotes a form name the way .NET's `ContentDispositionHeaderValue` does:
/// ASCII as a quoted string, anything else as a quoted MIME encoded word.
fn encode_quoted(value: &str) -> String {
    let value: String = value.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if value.is_ascii() {
        quote(&value)
    } else {
        format!("\"=?utf-8?B?{}?=\"", Convert::to_base64_string(value.as_bytes()))
    }
}

impl Default for MultipartFormDataContent {
    fn default() -> Self {
        Self::new()
    }
}

impl From<MultipartFormDataContent> for HttpContent {
    fn from(c: MultipartFormDataContent) -> HttpContent {
        c.0.into_content()
    }
}

impl fmt::Debug for MultipartFormDataContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MultipartFormDataContent").field(&self.0).finish()
    }
}
