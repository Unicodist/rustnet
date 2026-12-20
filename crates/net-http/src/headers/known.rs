//! The headers .NET knows by name: which collection each belongs to, how
//! its values are validated and split, and how values are joined on the wire.

use std::ops::BitOr;

use http::header::HeaderName;
use rustnet_uri::{Uri, UriKind};

use super::rules;
use super::values::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Category(u8);

impl Category {
    pub(crate) const GENERAL: Category = Category(1);
    pub(crate) const REQUEST: Category = Category(2);
    pub(crate) const RESPONSE: Category = Category(4);
    pub(crate) const CONTENT: Category = Category(8);

    pub(crate) fn contains(self, other: Category) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) fn intersects(self, other: Category) -> bool {
        self.0 & other.0 != 0
    }
}

impl BitOr for Category {
    type Output = Category;
    fn bitor(self, rhs: Category) -> Category {
        Category(self.0 | rhs.0)
    }
}

pub(crate) struct KnownHeader {
    /// The usual casing, used when enumerating and printing.
    pub(crate) name: &'static str,
    pub(crate) category: Category,
    /// How several values are joined into one line.
    pub(crate) separator: &'static str,
    /// Whether the header takes a single value (a second `add` fails).
    pub(crate) single: bool,
    pub(crate) validate: fn(&str) -> bool,
    /// How `GetValues` splits a line into values; `None` keeps lines whole.
    pub(crate) split: Option<fn(&str) -> Vec<&str>>,
}

pub(crate) const CONTENT_MD5: HeaderName = HeaderName::from_static("content-md5");

fn valid_list<T: HeaderValueElement>(value: &str) -> bool {
    T::split_line(value).iter().all(|e| T::parse_element(e).is_some())
}

fn valid_single<T: HeaderValueElement>(value: &str) -> bool {
    T::parse_element(value.trim_matches(|c| c == ' ' || c == '\t')).is_some()
}

fn split<T: HeaderValueElement>(value: &str) -> Vec<&str> {
    T::split_line(value)
}

fn any(_: &str) -> bool {
    true
}

fn date(value: &str) -> bool {
    rules::parse_date(value).is_some()
}

fn int(value: &str) -> bool {
    rules::parse_int64(value.trim()).is_some()
}

fn uri(value: &str) -> bool {
    Uri::with_kind(value.trim(), UriKind::RelativeOrAbsolute).is_ok()
}

fn host(value: &str) -> bool {
    is_host(value.trim())
}

fn base64(value: &str) -> bool {
    rustnet_system::Convert::from_base64_string(value.trim()).is_ok()
}

/// A `Host` value: a host name, IPv4 or bracketed IPv6 address, with an
/// optional port.
pub(crate) fn is_host(value: &str) -> bool {
    if value.is_empty() || value.bytes().any(|b| b <= b' ' || b == b'/' || b == b'@' || b >= 0x7F) {
        return false;
    }
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        match rest.split_once(']') {
            Some((_, "")) => ("[]", None),
            Some((_, after)) => match after.strip_prefix(':') {
                Some(port) => ("[]", Some(port)),
                None => return false,
            },
            None => return false,
        }
    } else {
        match value.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (value, None),
        }
    };
    !host.is_empty() && port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

const G: Category = Category::GENERAL;
const RQ: Category = Category::REQUEST;
const RS: Category = Category::RESPONSE;
const C: Category = Category::CONTENT;

macro_rules! k {
    ($name:literal, $cat:expr, list $t:ty) => {
        KnownHeader {
            name: $name,
            category: $cat,
            separator: ", ",
            single: false,
            validate: valid_list::<$t>,
            split: Some(split::<$t>),
        }
    };
    ($name:literal, $cat:expr, single $v:expr) => {
        KnownHeader { name: $name, category: $cat, separator: ", ", single: true, validate: $v, split: None }
    };
    ($name:literal, $cat:expr, raw) => {
        KnownHeader { name: $name, category: $cat, separator: ", ", single: false, validate: any, split: None }
    };
}

static ACCEPT: KnownHeader = k!("Accept", RQ, list MediaTypeWithQualityHeaderValue);
static ACCEPT_CHARSET: KnownHeader = k!("Accept-Charset", RQ, list StringWithQualityHeaderValue);
static ACCEPT_ENCODING: KnownHeader = k!("Accept-Encoding", RQ, list StringWithQualityHeaderValue);
static ACCEPT_LANGUAGE: KnownHeader = k!("Accept-Language", RQ, list StringWithQualityHeaderValue);
static ACCEPT_RANGES: KnownHeader = k!("Accept-Ranges", RS, list String);
static AGE: KnownHeader = k!("Age", RS, single int);
static ALLOW: KnownHeader = k!("Allow", C, list String);
static AUTHORIZATION: KnownHeader = k!("Authorization", RQ, single valid_single::<AuthenticationHeaderValue>);
static CACHE_CONTROL: KnownHeader = KnownHeader {
    name: "Cache-Control",
    category: G,
    separator: ", ",
    single: false,
    validate: valid_single::<CacheControlHeaderValue>,
    split: Some(rules::split_list),
};
static CONNECTION: KnownHeader = k!("Connection", G, list String);
static CONTENT_DISPOSITION: KnownHeader =
    k!("Content-Disposition", C, single valid_single::<ContentDispositionHeaderValue>);
static CONTENT_ENCODING: KnownHeader = k!("Content-Encoding", C, list String);
static CONTENT_LANGUAGE: KnownHeader = k!("Content-Language", C, list String);
static CONTENT_LENGTH: KnownHeader = k!("Content-Length", C, single int);
static CONTENT_LOCATION: KnownHeader = k!("Content-Location", C, single uri);
static CONTENT_MD5_H: KnownHeader = k!("Content-MD5", C, single base64);
static CONTENT_RANGE: KnownHeader = k!("Content-Range", C, single valid_single::<ContentRangeHeaderValue>);
static CONTENT_TYPE: KnownHeader = k!("Content-Type", C, single valid_single::<MediaTypeHeaderValue>);
static COOKIE: KnownHeader =
    KnownHeader { name: "Cookie", category: RQ, separator: "; ", single: false, validate: any, split: None };
static DATE: KnownHeader = k!("Date", G, single date);
static ETAG: KnownHeader = k!("ETag", RS, single valid_single::<EntityTagHeaderValue>);
static EXPECT: KnownHeader = k!("Expect", RQ, raw);
static EXPIRES: KnownHeader = k!("Expires", C, raw);
static FROM: KnownHeader = k!("From", RQ, single any);
static HOST: KnownHeader = k!("Host", RQ, single host);
static IF_MATCH: KnownHeader = k!("If-Match", RQ, list EntityTagHeaderValue);
static IF_MODIFIED_SINCE: KnownHeader = k!("If-Modified-Since", RQ, single date);
static IF_NONE_MATCH: KnownHeader = k!("If-None-Match", RQ, list EntityTagHeaderValue);
static IF_RANGE: KnownHeader = k!("If-Range", RQ, single any);
static IF_UNMODIFIED_SINCE: KnownHeader = k!("If-Unmodified-Since", RQ, single date);
static LAST_MODIFIED: KnownHeader = k!("Last-Modified", C, single date);
static LOCATION: KnownHeader = k!("Location", RS, single uri);
static MAX_FORWARDS: KnownHeader = k!("Max-Forwards", RQ, single int);
static PRAGMA: KnownHeader = k!("Pragma", G, list NameValueHeaderValue);
static PROXY_AUTHENTICATE: KnownHeader = k!("Proxy-Authenticate", RS, list AuthenticationHeaderValue);
static PROXY_AUTHORIZATION: KnownHeader =
    k!("Proxy-Authorization", RQ, single valid_single::<AuthenticationHeaderValue>);
static RANGE: KnownHeader = k!("Range", RQ, single valid_single::<RangeHeaderValue>);
static REFERER: KnownHeader = k!("Referer", RQ, single uri);
static RETRY_AFTER: KnownHeader = k!("Retry-After", RS, single valid_single::<RetryConditionHeaderValue>);
static SERVER: KnownHeader = KnownHeader {
    name: "Server",
    category: RS,
    separator: " ",
    single: false,
    validate: valid_list::<ProductInfoHeaderValue>,
    split: Some(split::<ProductInfoHeaderValue>),
};
static SET_COOKIE: KnownHeader = k!("Set-Cookie", RS, raw);
static TE: KnownHeader = k!("TE", RQ, raw);
static TRAILER: KnownHeader = k!("Trailer", G, list String);
static TRANSFER_ENCODING: KnownHeader = k!("Transfer-Encoding", G, list String);
static UPGRADE: KnownHeader = k!("Upgrade", G, raw);
static USER_AGENT: KnownHeader = KnownHeader {
    name: "User-Agent",
    category: RQ,
    separator: " ",
    single: false,
    validate: valid_list::<ProductInfoHeaderValue>,
    split: Some(split::<ProductInfoHeaderValue>),
};
static VARY: KnownHeader = k!("Vary", RS, list String);
static VIA: KnownHeader = k!("Via", G, raw);
static WARNING: KnownHeader = k!("Warning", G, raw);
static WWW_AUTHENTICATE: KnownHeader = k!("WWW-Authenticate", RS, list AuthenticationHeaderValue);

/// Looks up a header by its lower-case name (as [`HeaderName`] stores it).
pub(crate) fn lookup(lower: &str) -> Option<&'static KnownHeader> {
    Some(match lower {
        "accept" => &ACCEPT,
        "accept-charset" => &ACCEPT_CHARSET,
        "accept-encoding" => &ACCEPT_ENCODING,
        "accept-language" => &ACCEPT_LANGUAGE,
        "accept-ranges" => &ACCEPT_RANGES,
        "age" => &AGE,
        "allow" => &ALLOW,
        "authorization" => &AUTHORIZATION,
        "cache-control" => &CACHE_CONTROL,
        "connection" => &CONNECTION,
        "content-disposition" => &CONTENT_DISPOSITION,
        "content-encoding" => &CONTENT_ENCODING,
        "content-language" => &CONTENT_LANGUAGE,
        "content-length" => &CONTENT_LENGTH,
        "content-location" => &CONTENT_LOCATION,
        "content-md5" => &CONTENT_MD5_H,
        "content-range" => &CONTENT_RANGE,
        "content-type" => &CONTENT_TYPE,
        "cookie" => &COOKIE,
        "date" => &DATE,
        "etag" => &ETAG,
        "expect" => &EXPECT,
        "expires" => &EXPIRES,
        "from" => &FROM,
        "host" => &HOST,
        "if-match" => &IF_MATCH,
        "if-modified-since" => &IF_MODIFIED_SINCE,
        "if-none-match" => &IF_NONE_MATCH,
        "if-range" => &IF_RANGE,
        "if-unmodified-since" => &IF_UNMODIFIED_SINCE,
        "last-modified" => &LAST_MODIFIED,
        "location" => &LOCATION,
        "max-forwards" => &MAX_FORWARDS,
        "pragma" => &PRAGMA,
        "proxy-authenticate" => &PROXY_AUTHENTICATE,
        "proxy-authorization" => &PROXY_AUTHORIZATION,
        "range" => &RANGE,
        "referer" => &REFERER,
        "retry-after" => &RETRY_AFTER,
        "server" => &SERVER,
        "set-cookie" => &SET_COOKIE,
        "te" => &TE,
        "trailer" => &TRAILER,
        "transfer-encoding" => &TRANSFER_ENCODING,
        "upgrade" => &UPGRADE,
        "user-agent" => &USER_AGENT,
        "vary" => &VARY,
        "via" => &VIA,
        "warning" => &WARNING,
        "www-authenticate" => &WWW_AUTHENTICATE,
        _ => return None,
    })
}

/// Whether a (lower-case) header name is a content header, which .NET
/// moves from the response onto `response.Content.Headers`.
pub(crate) fn is_content_header(lower: &str) -> bool {
    lookup(lower).is_some_and(|k| k.category == Category::CONTENT)
}
