//! What compressing middleware and precompressed files share.

use crate::{HttpContext, HttpResponse};
use bytes::BytesMut;
use http::header::{ACCEPT_ENCODING, HeaderMap, HeaderValue, VARY};
use rustnet_system::Result;

/// Rewrites a response's body between the application and the server, as
/// replacing `HttpResponse.Body` with a stream of one's own does in .NET.
/// Install it with [`HttpResponse::set_body_filter`].
///
/// Each method appends what is ready to be sent to `output`, which may be
/// nothing yet. Don't use the request's context in them or in `Drop`: it is
/// locked.
pub trait ResponseBodyFilter: Send {
    /// The application wrote `data`, at most 64 KiB at a time.
    fn write(&mut self, data: &[u8], output: &mut BytesMut) -> Result<()>;

    /// Everything written so far has to reach the client: the application
    /// flushed, or waits for something.
    ///
    /// The response breaks off if this or another method fails.
    fn flush(&mut self, output: &mut BytesMut) -> Result<()>;

    /// The body is complete. Not called for a response that fails.
    fn finish(&mut self, output: &mut BytesMut) -> Result<()>;
}

/// `HttpsCompressionMode`, set as a feature of the request
/// (`IHttpsCompressionFeature` in .NET): whether response compression may
/// compress this response over HTTPS.
///
/// Compressing a response that holds both a secret and something the
/// client's request chose can reveal the secret (the CRIME and BREACH
/// attacks), so it is off for HTTPS unless the application turns it on.
/// `Compress` is not kept for the error page that replaces a response.
///
/// ```
/// use rustnet_aspnetcore_http::{HttpContext, HttpsCompressionMode};
///
/// async fn price_list(context: HttpContext) -> &'static str {
///     context.features().set(HttpsCompressionMode::Compress); // no secrets here
///     "..."
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HttpsCompressionMode {
    /// `Default`: as the application's options say.
    #[default]
    Default,
    /// `DoNotCompress`
    DoNotCompress,
    /// `Compress`
    Compress,
}

/// The index in `offered`, best first, of the content encoding that the
/// request's `Accept-Encoding` prefers. `None` to send the content as is.
#[doc(hidden)]
pub fn select_encoding<'a>(headers: &HeaderMap, offered: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    let mut best = (None, quality(headers, "identity", false).unwrap_or(0.0));
    for (index, name) in offered.into_iter().enumerate() {
        let quality = quality(headers, name, true).unwrap_or(0.0);
        // At equal quality an encoding goes before none, and the first one
        // offered before the others.
        if quality > best.1 || (quality == best.1 && quality > 0.0 && best.0.is_none()) {
            best = (Some(index), quality);
        }
    }
    best.0
}

/// Before another response replaces the request's own, such as an error page:
/// that this one had no secrets says nothing about the other.
#[doc(hidden)]
pub fn forget_https_compression(context: &HttpContext) {
    let features = context.features();
    if features.get::<HttpsCompressionMode>().is_some_and(|mode| *mode == HttpsCompressionMode::Compress) {
        features.remove::<HttpsCompressionMode>();
    }
}

/// How much the client wants `encoding`, from 0 (not acceptable) to 1. With
/// `wildcard`, `*` stands for an encoding that isn't listed.
fn quality(headers: &HeaderMap, encoding: &str, wildcard: bool) -> Option<f32> {
    let (mut named, mut any) = (None, None);
    for line in headers.get_all(ACCEPT_ENCODING) {
        for item in line.to_str().unwrap_or_default().split(',') {
            let (name, quality) = match item.split_once(';') {
                None => (item, Some(1.0)),
                Some((name, parameter)) => (name, parse_quality(parameter)),
            };
            let (name, Some(quality)) = (name.trim(), quality) else { continue };
            let found = if name.eq_ignore_ascii_case(encoding) {
                &mut named
            } else if name == "*" {
                &mut any
            } else {
                continue;
            };
            *found = Some(found.map_or(quality, |other: f32| other.max(quality)));
        }
    }
    named.or(any.filter(|_| wildcard))
}

/// The number of `q=0.5`; `None` for anything else.
fn parse_quality(parameter: &str) -> Option<f32> {
    let (name, value) = parameter.split_once('=')?;
    let value = value.trim();
    let is_number = value.starts_with(|c: char| c.is_ascii_digit())
        && value.len() <= 16
        && value.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let quality = value.parse().ok().filter(|quality| is_number && *quality <= 1.0)?;
    name.trim().eq_ignore_ascii_case("q").then_some(quality)
}

/// Adds `Accept-Encoding` to the response's `Vary` header, unless it is
/// there: caches must not give the response to clients that accept other
/// encodings.
#[doc(hidden)]
pub fn vary_by_accept_encoding(response: &HttpResponse) -> Result<()> {
    response.headers().change(|headers| {
        let varies = headers.get_all(VARY).iter().filter_map(|line| line.to_str().ok()).any(|line| {
            line.split(',').map(str::trim).any(|name| name == "*" || name.eq_ignore_ascii_case("Accept-Encoding"))
        });
        if !varies {
            headers.append(VARY, HeaderValue::from_static("Accept-Encoding"));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_an_encoding() {
        for (accept, expected) in [
            ("", None),
            ("gzip", Some("gzip")),
            ("GZIP", Some("gzip")),
            ("x-gzip, deflate", None),
            ("gzip, br", Some("br")),
            ("br;q=0.5, gzip", Some("gzip")),
            ("br ; Q = 0.5 , gzip;q=0.4", Some("br")),
            ("gzip;q=0", None),
            ("gzip;q=0.000", None),
            ("*", Some("br")),
            ("gzip;q=0.5, *", Some("br")),
            ("identity", None),
            ("identity, gzip;q=0.5", None),
            ("gzip, identity", Some("gzip")),
            ("identity;q=0.5, gzip;q=0.5", Some("gzip")),
            ("identity;q=1, *;q=0", None),
            // .NET picks br for these, which they refuse.
            ("br;q=0, *", Some("gzip")),
            ("br;q=0, *;q=0.5", Some("gzip")),
            ("gzip;q=foo", None),
            ("gzip;q=2", None),
            ("gzip;q=-1", None),
            ("gzip;q=inf", None),
            ("gzip;q=NaN", None),
            ("gzip;q=", None),
            ("br;level=3", None),
            ("junk;;, gzip", Some("gzip")),
            (",,, gzip", Some("gzip")),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static(accept));
            let offered = ["br", "gzip"];
            assert_eq!(select_encoding(&headers, offered).map(|i| offered[i]), expected, "{accept}");
        }
        assert_eq!(select_encoding(&HeaderMap::new(), ["br"]), None);
        let mut lines = HeaderMap::new();
        lines.append(ACCEPT_ENCODING, HeaderValue::from_static("deflate"));
        lines.append(ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        assert_eq!(select_encoding(&lines, ["br", "gzip"]), Some(1));
    }
}
