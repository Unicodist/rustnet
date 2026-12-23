//! The typed header values of `System.Net.Http.Headers`.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::str::FromStr;

use rustnet_system::{Convert, DateTimeOffset, Exception, Result, TimeSpan};

use super::rules::{
    self, comment_length, format_date, format_delta_seconds, format_quality, is_comment, is_parameter_value,
    is_quoted_string, is_token, parse_date, parse_delta_seconds, parse_int64, parse_name_value, parse_parameters,
    parse_quality, quote, split_list, token_length, unquote, whitespace_length,
};

pub(crate) fn invalid_format(value: &str) -> Exception {
    Exception::format(format!("The format of value '{value}' is invalid."))
}

/// A typed value that can appear in a header, alone or as one element of a
/// list. Implemented by every `*HeaderValue` type and by `String` (a token),
/// so [`HttpHeaderValueCollection`](super::HttpHeaderValueCollection) can
/// work with any of them.
pub trait HeaderValueElement: Sized + Clone + PartialEq + fmt::Display {
    /// Parses one element of a header list.
    #[doc(hidden)]
    fn parse_element(element: &str) -> Option<Self>;

    /// Splits one header line into its elements.
    #[doc(hidden)]
    fn split_line(line: &str) -> Vec<&str> {
        split_list(line)
    }

    /// Whether `value` (from [`fmt::Display`]) is a valid element; used to
    /// validate values built by hand before they are stored.
    #[doc(hidden)]
    fn is_valid(&self) -> bool {
        true
    }
}

macro_rules! parse_impls {
    ($t:ty) => {
        impl $t {
            /// `Parse(input)`: parses the whole of `input` as one value.
            /// Fails with `FormatException` if it isn't one.
            pub fn parse(input: &str) -> Result<Self> {
                Self::try_parse(input).ok_or_else(|| invalid_format(input))
            }

            /// `TryParse(input, out value)`
            pub fn try_parse(input: &str) -> Option<Self> {
                <Self as HeaderValueElement>::parse_element(input.trim_matches(|c| c == ' ' || c == '\t'))
            }
        }

        impl FromStr for $t {
            type Err = Exception;
            fn from_str(s: &str) -> Result<Self> {
                Self::parse(s)
            }
        }

        impl TryFrom<&str> for $t {
            type Error = Exception;
            fn try_from(s: &str) -> Result<Self> {
                Self::parse(s)
            }
        }
    };
}

/// Plain tokens (`Allow`, `Vary`, `Connection`, `Content-Encoding`, ...).
impl HeaderValueElement for String {
    fn parse_element(element: &str) -> Option<Self> {
        is_token(element).then(|| element.to_owned())
    }

    fn is_valid(&self) -> bool {
        is_token(self)
    }
}

fn eq_param_value(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (None, None) => true,
        // Quoted strings compare case-sensitively, tokens case-insensitively (as in .NET).
        (Some(a), Some(b)) if a.starts_with('"') => a == b,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

fn eq_params(a: &[NameValueHeaderValue], b: &[NameValueHeaderValue]) -> bool {
    a.len() == b.len() && a.iter().all(|p| b.iter().any(|q| p == q))
}

fn write_params(f: &mut fmt::Formatter<'_>, params: &[NameValueHeaderValue]) -> fmt::Result {
    for p in params {
        write!(f, "; {p}")?;
    }
    Ok(())
}

fn to_params(raw: Vec<(String, Option<String>)>) -> Vec<NameValueHeaderValue> {
    raw.into_iter().map(|(name, value)| NameValueHeaderValue { name, value }).collect()
}

fn find_param<'a>(params: &'a [NameValueHeaderValue], name: &str) -> Option<&'a NameValueHeaderValue> {
    params.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

fn set_param(params: &mut Vec<NameValueHeaderValue>, name: &str, value: Option<String>) {
    match value {
        Some(value) => match params.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name)) {
            Some(p) => p.value = Some(value),
            None => params.push(NameValueHeaderValue { name: name.to_owned(), value: Some(value) }),
        },
        None => params.retain(|p| !p.name.eq_ignore_ascii_case(name)),
    }
}

// ---------------------------------------------------------------------------
// NameValueHeaderValue

/// `NameValueHeaderValue`: a `name[=value]` pair, as in `charset=utf-8` or
/// a `Cache-Control` extension. The value is a token or a quoted string,
/// kept as written (quotes included).
#[derive(Debug, Clone, Eq)]
pub struct NameValueHeaderValue {
    name: String,
    value: Option<String>,
}

impl NameValueHeaderValue {
    /// `new NameValueHeaderValue(name)`. Fails with `FormatException` if
    /// `name` is not a token.
    pub fn new(name: &str) -> Result<Self> {
        if !is_token(name) {
            return Err(invalid_format(name));
        }
        Ok(NameValueHeaderValue { name: name.to_owned(), value: None })
    }

    /// `new NameValueHeaderValue(name, value)`. The value must be a token or
    /// a quoted string.
    pub fn with_value(name: &str, value: &str) -> Result<Self> {
        let mut v = Self::new(name)?;
        v.set_value(Some(value))?;
        Ok(v)
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Value`: the raw value, quotes included.
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// `Value = value`. Fails with `FormatException` unless the value is a
    /// token or quoted string; `Some("")` clears it, as in .NET.
    pub fn set_value(&mut self, value: Option<&str>) -> Result<()> {
        match value {
            None | Some("") => self.value = None,
            Some(v) if is_parameter_value(v) => self.value = Some(v.to_owned()),
            Some(v) => return Err(invalid_format(v)),
        }
        Ok(())
    }
}

impl PartialEq for NameValueHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.name.eq_ignore_ascii_case(&other.name) && eq_param_value(&self.value, &other.value)
    }
}

impl fmt::Display for NameValueHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.value {
            Some(v) => write!(f, "{}={v}", self.name),
            None => f.write_str(&self.name),
        }
    }
}

impl HeaderValueElement for NameValueHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let (name, value, end) = parse_name_value(element, 0)?;
        (end == element.len()).then_some(NameValueHeaderValue { name, value })
    }
}
parse_impls!(NameValueHeaderValue);

// ---------------------------------------------------------------------------
// MediaTypeHeaderValue

/// `MediaTypeHeaderValue`: a `Content-Type` such as
/// `application/json; charset=utf-8`.
///
/// ```
/// use rustnet_net_http::headers::MediaTypeHeaderValue;
///
/// let mut ct = MediaTypeHeaderValue::parse("text/html; charset=UTF-8")?;
/// assert_eq!(ct.media_type(), "text/html");
/// assert_eq!(ct.char_set(), Some("UTF-8"));
/// ct.set_char_set(Some("utf-8"))?;
/// assert_eq!(ct.to_string(), "text/html; charset=utf-8");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Eq)]
pub struct MediaTypeHeaderValue {
    media_type: String,
    parameters: Vec<NameValueHeaderValue>,
}

fn is_media_type(s: &str) -> bool {
    match s.split_once('/') {
        Some((t, sub)) => is_token(t) && is_token(sub),
        None => false,
    }
}

impl MediaTypeHeaderValue {
    /// `new MediaTypeHeaderValue(mediaType)`. Fails with `FormatException`
    /// unless `media_type` is `type/subtype`.
    pub fn new(media_type: &str) -> Result<Self> {
        if !is_media_type(media_type) {
            return Err(invalid_format(media_type));
        }
        Ok(MediaTypeHeaderValue { media_type: media_type.to_owned(), parameters: Vec::new() })
    }

    /// `new MediaTypeHeaderValue(mediaType, charSet)`.
    pub fn with_char_set(media_type: &str, char_set: Option<&str>) -> Result<Self> {
        let mut v = Self::new(media_type)?;
        v.set_char_set(char_set)?;
        Ok(v)
    }

    /// `MediaType`
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// `MediaType = value`
    pub fn set_media_type(&mut self, media_type: &str) -> Result<()> {
        if !is_media_type(media_type) {
            return Err(invalid_format(media_type));
        }
        self.media_type = media_type.to_owned();
        Ok(())
    }

    /// `CharSet`: the raw `charset` parameter.
    pub fn char_set(&self) -> Option<&str> {
        find_param(&self.parameters, "charset").and_then(|p| p.value())
    }

    /// `CharSet = value`; `None` removes the parameter.
    pub fn set_char_set(&mut self, char_set: Option<&str>) -> Result<()> {
        match char_set {
            Some(c) if !is_parameter_value(c) => Err(invalid_format(c)),
            Some(c) => {
                set_param(&mut self.parameters, "charset", Some(c.to_owned()));
                Ok(())
            }
            None => {
                set_param(&mut self.parameters, "charset", None);
                Ok(())
            }
        }
    }

    /// `Parameters`
    pub fn parameters(&self) -> &[NameValueHeaderValue] {
        &self.parameters
    }

    /// `Parameters`, for adding or removing parameters.
    pub fn parameters_mut(&mut self) -> &mut Vec<NameValueHeaderValue> {
        &mut self.parameters
    }
}

impl PartialEq for MediaTypeHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.media_type.eq_ignore_ascii_case(&other.media_type) && eq_params(&self.parameters, &other.parameters)
    }
}

impl fmt::Display for MediaTypeHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.media_type)?;
        write_params(f, &self.parameters)
    }
}

fn parse_media_type(element: &str) -> Option<(String, Vec<NameValueHeaderValue>)> {
    let bytes = element.as_bytes();
    let type_len = token_length(bytes, 0);
    if type_len == 0 {
        return None;
    }
    let mut i = type_len + whitespace_length(bytes, type_len);
    if bytes.get(i) != Some(&b'/') {
        return None;
    }
    i += 1;
    i += whitespace_length(bytes, i);
    let sub_len = token_length(bytes, i);
    if sub_len == 0 {
        return None;
    }
    let media_type = if i == type_len + 1 {
        element[..i + sub_len].to_owned()
    } else {
        let mut m = String::with_capacity(type_len + 1 + sub_len);
        m.push_str(&element[..type_len]);
        m.push('/');
        m.push_str(&element[i..i + sub_len]);
        m
    };
    let params = parse_parameters(&element[i + sub_len..])?;
    Some((media_type, to_params(params)))
}

impl HeaderValueElement for MediaTypeHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let (media_type, parameters) = parse_media_type(element)?;
        Some(MediaTypeHeaderValue { media_type, parameters })
    }
}
parse_impls!(MediaTypeHeaderValue);

/// `MediaTypeWithQualityHeaderValue`: an `Accept` element such as
/// `application/json; q=0.9`. Dereferences to [`MediaTypeHeaderValue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTypeWithQualityHeaderValue(MediaTypeHeaderValue);

impl MediaTypeWithQualityHeaderValue {
    /// `new MediaTypeWithQualityHeaderValue(mediaType)`
    pub fn new(media_type: &str) -> Result<Self> {
        MediaTypeHeaderValue::new(media_type).map(Self)
    }

    /// `new MediaTypeWithQualityHeaderValue(mediaType, quality)`
    pub fn with_quality(media_type: &str, quality: f64) -> Result<Self> {
        let mut v = Self::new(media_type)?;
        v.set_quality(Some(quality))?;
        Ok(v)
    }

    /// `Quality`: the `q` parameter.
    pub fn quality(&self) -> Option<f64> {
        find_param(&self.0.parameters, "q").and_then(|p| p.value()).and_then(parse_quality)
    }

    /// `Quality = value`. Fails with `ArgumentOutOfRangeException` outside
    /// `0..=1`.
    pub fn set_quality(&mut self, quality: Option<f64>) -> Result<()> {
        let value = quality.map(check_quality).transpose()?;
        set_param(&mut self.0.parameters, "q", value.map(format_quality));
        Ok(())
    }
}

fn check_quality(q: f64) -> Result<f64> {
    if (0.0..=1.0).contains(&q) {
        Ok(q)
    } else {
        Err(Exception::argument_out_of_range(
            "value",
            format!(
                "The value must be greater than or equal to 0 and less than or equal to 1. (Parameter 'value')\nActual value was {q}."
            ),
        ))
    }
}

impl Deref for MediaTypeWithQualityHeaderValue {
    type Target = MediaTypeHeaderValue;
    fn deref(&self) -> &MediaTypeHeaderValue {
        &self.0
    }
}

impl DerefMut for MediaTypeWithQualityHeaderValue {
    fn deref_mut(&mut self) -> &mut MediaTypeHeaderValue {
        &mut self.0
    }
}

impl From<MediaTypeHeaderValue> for MediaTypeWithQualityHeaderValue {
    fn from(v: MediaTypeHeaderValue) -> Self {
        Self(v)
    }
}

impl fmt::Display for MediaTypeWithQualityHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl HeaderValueElement for MediaTypeWithQualityHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let v = MediaTypeHeaderValue::parse_element(element)?;
        // A present but malformed q makes the element invalid, as in .NET.
        if let Some(q) = find_param(&v.parameters, "q") {
            parse_quality(q.value()?)?;
        }
        Some(Self(v))
    }
}
parse_impls!(MediaTypeWithQualityHeaderValue);

// ---------------------------------------------------------------------------
// StringWithQualityHeaderValue

/// `StringWithQualityHeaderValue`: an `Accept-Encoding`, `Accept-Language`
/// or `Accept-Charset` element such as `gzip;q=0.8`.
#[derive(Debug, Clone)]
pub struct StringWithQualityHeaderValue {
    value: String,
    quality: Option<f64>,
}

impl StringWithQualityHeaderValue {
    /// `new StringWithQualityHeaderValue(value)`. Fails with
    /// `FormatException` unless `value` is a token.
    pub fn new(value: &str) -> Result<Self> {
        if !is_token(value) {
            return Err(invalid_format(value));
        }
        Ok(Self { value: value.to_owned(), quality: None })
    }

    /// `new StringWithQualityHeaderValue(value, quality)`
    pub fn with_quality(value: &str, quality: f64) -> Result<Self> {
        let mut v = Self::new(value)?;
        v.quality = Some(check_quality(quality)?);
        Ok(v)
    }

    /// `Value`
    pub fn value(&self) -> &str {
        &self.value
    }

    /// `Quality`
    pub fn quality(&self) -> Option<f64> {
        self.quality
    }
}

impl PartialEq for StringWithQualityHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.value.eq_ignore_ascii_case(&other.value) && self.quality == other.quality
    }
}

impl fmt::Display for StringWithQualityHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)?;
        if let Some(q) = self.quality {
            write!(f, "; q={}", format_quality(q))?;
        }
        Ok(())
    }
}

impl HeaderValueElement for StringWithQualityHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let bytes = element.as_bytes();
        let len = token_length(bytes, 0);
        if len == 0 {
            return None;
        }
        let params = parse_parameters(&element[len..])?;
        let quality = match params.as_slice() {
            [] => None,
            [(name, Some(q))] if name.eq_ignore_ascii_case("q") => Some(parse_quality(q)?),
            _ => return None,
        };
        Some(Self { value: element[..len].to_owned(), quality })
    }
}
parse_impls!(StringWithQualityHeaderValue);

// ---------------------------------------------------------------------------
// AuthenticationHeaderValue

/// `AuthenticationHeaderValue`: an `Authorization` value or a
/// `WWW-Authenticate` challenge, such as `Bearer eyJ...` or
/// `Basic realm="api"`.
///
/// ```
/// use rustnet_net_http::headers::AuthenticationHeaderValue;
///
/// let auth = AuthenticationHeaderValue::with_parameter("Bearer", "token123")?;
/// assert_eq!(auth.to_string(), "Bearer token123");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Eq)]
pub struct AuthenticationHeaderValue {
    scheme: String,
    parameter: Option<String>,
}

impl fmt::Debug for AuthenticationHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the token or password.
        f.debug_struct("AuthenticationHeaderValue")
            .field("scheme", &self.scheme)
            .field("parameter", &self.parameter.as_ref().map(|_| "***"))
            .finish()
    }
}

impl AuthenticationHeaderValue {
    /// `new AuthenticationHeaderValue(scheme)`. Fails with `FormatException`
    /// unless `scheme` is a token.
    pub fn new(scheme: &str) -> Result<Self> {
        if !is_token(scheme) {
            return Err(invalid_format(scheme));
        }
        Ok(Self { scheme: scheme.to_owned(), parameter: None })
    }

    /// `new AuthenticationHeaderValue(scheme, parameter)`. The parameter
    /// may be a token68 (`Bearer`/`Basic` credentials) or `name=value`
    /// pairs; it must not contain new lines.
    pub fn with_parameter(scheme: &str, parameter: &str) -> Result<Self> {
        let mut v = Self::new(scheme)?;
        if rules::contains_new_line_or_nul(parameter) {
            return Err(invalid_format(parameter));
        }
        v.parameter = (!parameter.is_empty()).then(|| parameter.to_owned());
        Ok(v)
    }

    /// `Scheme`
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// `Parameter`
    pub fn parameter(&self) -> Option<&str> {
        self.parameter.as_deref()
    }
}

impl PartialEq for AuthenticationHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        // Scheme is case-insensitive, the parameter case-sensitive (as in .NET).
        self.scheme.eq_ignore_ascii_case(&other.scheme) && self.parameter == other.parameter
    }
}

impl fmt::Display for AuthenticationHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.scheme)?;
        if let Some(p) = &self.parameter {
            write!(f, " {p}")?;
        }
        Ok(())
    }
}

/// Whether a list element begins a new challenge (`scheme` alone or
/// `scheme <something>`), rather than continuing the auth-params of the
/// previous one (`name=value`).
fn starts_challenge(element: &str) -> bool {
    let bytes = element.as_bytes();
    let len = token_length(bytes, 0);
    if len == 0 {
        return false;
    }
    if len == bytes.len() {
        return true;
    }
    let after = len + whitespace_length(bytes, len);
    // `name=value` (possibly `name = value`) continues the previous challenge.
    after > len && bytes.get(after) != Some(&b'=')
}

impl HeaderValueElement for AuthenticationHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let bytes = element.as_bytes();
        let len = token_length(bytes, 0);
        if len == 0 {
            return None;
        }
        let rest = element[len..].trim_matches(|c| c == ' ' || c == '\t');
        if len < bytes.len() && whitespace_length(bytes, len) == 0 {
            return None;
        }
        Some(Self { scheme: element[..len].to_owned(), parameter: (!rest.is_empty()).then(|| rest.to_owned()) })
    }

    fn split_line(line: &str) -> Vec<&str> {
        // Challenges and their comma-separated auth-params share one list:
        // `Basic realm="a", charset="UTF-8", Bearer`. Merge each challenge's
        // parameters back into it.
        let base = line.as_ptr() as usize;
        let mut out: Vec<(usize, usize)> = Vec::new();
        for element in split_list(line) {
            let start = element.as_ptr() as usize - base;
            let end = start + element.len();
            match out.last_mut() {
                Some(last) if !starts_challenge(element) => last.1 = end,
                _ => out.push((start, end)),
            }
        }
        out.into_iter().map(|(s, e)| &line[s..e]).collect()
    }
}
parse_impls!(AuthenticationHeaderValue);

// ---------------------------------------------------------------------------
// ProductHeaderValue / ProductInfoHeaderValue

/// `ProductHeaderValue`: `name[/version]`, as in `rustnet/1.0`.
#[derive(Debug, Clone, Eq)]
pub struct ProductHeaderValue {
    name: String,
    version: Option<String>,
}

impl ProductHeaderValue {
    /// `new ProductHeaderValue(name)`
    pub fn new(name: &str) -> Result<Self> {
        Self::with_version(name, None)
    }

    /// `new ProductHeaderValue(name, version)`. Both must be tokens.
    pub fn with_version(name: &str, version: Option<&str>) -> Result<Self> {
        if !is_token(name) {
            return Err(invalid_format(name));
        }
        if let Some(v) = version.filter(|v| !v.is_empty() && !is_token(v)) {
            return Err(invalid_format(v));
        }
        Ok(Self { name: name.to_owned(), version: version.filter(|v| !v.is_empty()).map(str::to_owned) })
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Version`
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
}

impl PartialEq for ProductHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.name.eq_ignore_ascii_case(&other.name)
            && match (&self.version, &other.version) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (a, b) => a == b,
            }
    }
}

impl fmt::Display for ProductHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        if let Some(v) = &self.version {
            write!(f, "/{v}")?;
        }
        Ok(())
    }
}

impl HeaderValueElement for ProductHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let (name, version) = match element.split_once('/') {
            Some((n, v)) => (n.trim_end(), Some(v.trim_start())),
            None => (element, None),
        };
        if !is_token(name) || version.is_some_and(|v| !is_token(v)) {
            return None;
        }
        Some(Self { name: name.to_owned(), version: version.map(str::to_owned) })
    }
}
parse_impls!(ProductHeaderValue);

/// `ProductInfoHeaderValue`: one element of `User-Agent` or `Server`,
/// either a product (`rustnet/1.0`) or a comment (`(+https://example.com)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductInfoHeaderValue {
    product: Option<ProductHeaderValue>,
    comment: Option<String>,
}

impl ProductInfoHeaderValue {
    /// `new ProductInfoHeaderValue(productName, productVersion)`
    pub fn new(product_name: &str, product_version: Option<&str>) -> Result<Self> {
        Ok(Self::from_product(ProductHeaderValue::with_version(product_name, product_version)?))
    }

    /// `new ProductInfoHeaderValue(product)`
    pub fn from_product(product: ProductHeaderValue) -> Self {
        Self { product: Some(product), comment: None }
    }

    /// `new ProductInfoHeaderValue(comment)`: the comment must include its
    /// parentheses, `(like this)`.
    pub fn from_comment(comment: &str) -> Result<Self> {
        if !is_comment(comment) {
            return Err(invalid_format(comment));
        }
        Ok(Self { product: None, comment: Some(comment.to_owned()) })
    }

    /// `Product`
    pub fn product(&self) -> Option<&ProductHeaderValue> {
        self.product.as_ref()
    }

    /// `Comment`
    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }
}

impl fmt::Display for ProductInfoHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.product, &self.comment) {
            (Some(p), _) => p.fmt(f),
            (None, Some(c)) => f.write_str(c),
            (None, None) => Ok(()),
        }
    }
}

impl HeaderValueElement for ProductInfoHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        if element.starts_with('(') {
            return is_comment(element).then(|| Self { product: None, comment: Some(element.to_owned()) });
        }
        ProductHeaderValue::parse_element(element).map(Self::from_product)
    }

    fn split_line(line: &str) -> Vec<&str> {
        // Space-separated: `Mozilla/5.0 (Windows NT 10.0; Win64) Gecko/2010`.
        let bytes = line.as_bytes();
        let mut out = Vec::new();
        let mut i = whitespace_length(bytes, 0);
        while i < bytes.len() {
            let len = if bytes[i] == b'(' {
                comment_length(bytes, i).unwrap_or(bytes.len() - i)
            } else {
                let stop = |j: usize| j >= bytes.len() || matches!(bytes[j], b' ' | b'\t' | b'(');
                let mut j = i;
                while !stop(j) {
                    j += 1;
                }
                // `name / version` with spaces around the slash is one product.
                let after = j + whitespace_length(bytes, j);
                if !line[i..j].contains('/') && bytes.get(after) == Some(&b'/') {
                    j = after + 1;
                    j += whitespace_length(bytes, j);
                    while !stop(j) {
                        j += 1;
                    }
                }
                j - i
            };
            out.push(&line[i..i + len.max(1)]);
            i += len.max(1);
            i += whitespace_length(bytes, i);
        }
        out
    }
}
parse_impls!(ProductInfoHeaderValue);

// ---------------------------------------------------------------------------
// EntityTagHeaderValue

/// `EntityTagHeaderValue`: an `ETag`, `If-Match` or `If-None-Match` value
/// such as `"v1"` or `W/"v1"`, or `*` ([`EntityTagHeaderValue::any`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityTagHeaderValue {
    tag: String,
    is_weak: bool,
}

impl EntityTagHeaderValue {
    /// `new EntityTagHeaderValue(tag)`: `tag` must be a quoted string,
    /// quotes included.
    pub fn new(tag: &str) -> Result<Self> {
        Self::with_weak(tag, false)
    }

    /// `new EntityTagHeaderValue(tag, isWeak)`
    pub fn with_weak(tag: &str, is_weak: bool) -> Result<Self> {
        if !is_quoted_string(tag) {
            return Err(invalid_format(tag));
        }
        Ok(Self { tag: tag.to_owned(), is_weak })
    }

    /// `EntityTagHeaderValue.Any`: `*`.
    pub fn any() -> Self {
        Self { tag: "*".to_owned(), is_weak: false }
    }

    /// `Tag`, quotes included.
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// `IsWeak`
    pub fn is_weak(&self) -> bool {
        self.is_weak
    }
}

impl fmt::Display for EntityTagHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_weak {
            f.write_str("W/")?;
        }
        f.write_str(&self.tag)
    }
}

impl HeaderValueElement for EntityTagHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        if element == "*" {
            return Some(Self::any());
        }
        let (weak, tag) = match element.strip_prefix("W/").or_else(|| element.strip_prefix("w/")) {
            Some(rest) => (true, rest.trim_start()),
            None => (false, element),
        };
        is_quoted_string(tag).then(|| Self { tag: tag.to_owned(), is_weak: weak })
    }
}
parse_impls!(EntityTagHeaderValue);

// ---------------------------------------------------------------------------
// CacheControlHeaderValue

/// `CacheControlHeaderValue`: every directive of a `Cache-Control` header.
/// Like .NET, the properties are plain settable fields.
///
/// ```
/// use rustnet_net_http::headers::CacheControlHeaderValue;
/// use rustnet_system::TimeSpan;
///
/// let cc = CacheControlHeaderValue::parse("public, max-age=60, no-transform")?;
/// assert!(cc.public && cc.no_transform);
/// assert_eq!(cc.max_age, Some(TimeSpan::from_hms(0, 1, 0)));
/// // Directives print in .NET's order.
/// assert_eq!(cc.to_string(), "no-transform, public, max-age=60");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CacheControlHeaderValue {
    /// `NoCache`
    pub no_cache: bool,
    /// `NoCacheHeaders`
    pub no_cache_headers: Vec<String>,
    /// `NoStore`
    pub no_store: bool,
    /// `MaxAge`
    pub max_age: Option<TimeSpan>,
    /// `SharedMaxAge` (`s-maxage`)
    pub shared_max_age: Option<TimeSpan>,
    /// `MaxStale`
    pub max_stale: bool,
    /// `MaxStaleLimit`
    pub max_stale_limit: Option<TimeSpan>,
    /// `MinFresh`
    pub min_fresh: Option<TimeSpan>,
    /// `NoTransform`
    pub no_transform: bool,
    /// `OnlyIfCached`
    pub only_if_cached: bool,
    /// `Public`
    pub public: bool,
    /// `Private`
    pub private: bool,
    /// `PrivateHeaders`
    pub private_headers: Vec<String>,
    /// `MustRevalidate`
    pub must_revalidate: bool,
    /// `ProxyRevalidate`
    pub proxy_revalidate: bool,
    /// `Extensions`: any other directives.
    pub extensions: Vec<NameValueHeaderValue>,
}

impl CacheControlHeaderValue {
    /// `new CacheControlHeaderValue()`
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses every directive of a header that may span several lines,
    /// skipping lines that are invalid. `None` if no line is valid.
    pub(crate) fn parse_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut merged: Option<Self> = None;
        for line in lines {
            // Applied to a copy, so a line that fails half way adds nothing.
            let mut cc = merged.clone().unwrap_or_default();
            let elements = split_list(line);
            if !elements.is_empty() && elements.into_iter().all(|e| cc.apply(e).is_some()) {
                merged = Some(cc);
            }
        }
        merged
    }

    fn apply(&mut self, element: &str) -> Option<()> {
        let (name, value, end) = parse_name_value(element, 0)?;
        if end != element.len() {
            return None;
        }
        let lower = name.to_ascii_lowercase();
        let unq = value.as_deref().map(unquote);
        let headers = |v: &Option<String>| -> Option<Vec<String>> {
            Some(split_list(v.as_deref()?).into_iter().map(str::to_owned).collect())
        };
        let seconds = || parse_delta_seconds(value.as_deref()?);
        match lower.as_str() {
            "no-cache" => {
                self.no_cache = true;
                if let Some(h) = unq.as_ref().map(|u| headers(&Some(u.clone()))) {
                    self.no_cache_headers.extend(h?);
                }
            }
            "no-store" if value.is_none() => self.no_store = true,
            "max-age" => self.max_age = Some(seconds()?),
            "s-maxage" => self.shared_max_age = Some(seconds()?),
            "max-stale" => {
                self.max_stale = true;
                if value.is_some() {
                    self.max_stale_limit = Some(seconds()?);
                }
            }
            "min-fresh" => self.min_fresh = Some(seconds()?),
            "no-transform" if value.is_none() => self.no_transform = true,
            "only-if-cached" if value.is_none() => self.only_if_cached = true,
            "public" if value.is_none() => self.public = true,
            "private" => {
                self.private = true;
                if let Some(h) = unq.as_ref().map(|u| headers(&Some(u.clone()))) {
                    self.private_headers.extend(h?);
                }
            }
            "must-revalidate" if value.is_none() => self.must_revalidate = true,
            "proxy-revalidate" if value.is_none() => self.proxy_revalidate = true,
            "no-store" | "no-transform" | "only-if-cached" | "public" | "must-revalidate" | "proxy-revalidate" => {
                return None;
            }
            _ => self.extensions.push(NameValueHeaderValue { name, value }),
        }
        Some(())
    }
}

impl fmt::Display for CacheControlHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The same order .NET's ToString uses.
        let mut parts: Vec<String> = Vec::new();
        let flag = |parts: &mut Vec<String>, on: bool, name: &str| {
            if on {
                parts.push(name.to_owned());
            }
        };
        let list = |name: &str, headers: &[String]| {
            if headers.is_empty() { name.to_owned() } else { format!("{name}=\"{}\"", headers.join(", ")) }
        };
        flag(&mut parts, self.no_store, "no-store");
        flag(&mut parts, self.no_transform, "no-transform");
        flag(&mut parts, self.only_if_cached, "only-if-cached");
        flag(&mut parts, self.public, "public");
        flag(&mut parts, self.must_revalidate, "must-revalidate");
        flag(&mut parts, self.proxy_revalidate, "proxy-revalidate");
        if self.no_cache {
            parts.push(list("no-cache", &self.no_cache_headers));
        }
        if let Some(t) = self.max_age {
            parts.push(format!("max-age={}", format_delta_seconds(t)));
        }
        if let Some(t) = self.shared_max_age {
            parts.push(format!("s-maxage={}", format_delta_seconds(t)));
        }
        if self.max_stale {
            match self.max_stale_limit {
                Some(t) => parts.push(format!("max-stale={}", format_delta_seconds(t))),
                None => parts.push("max-stale".to_owned()),
            }
        }
        if let Some(t) = self.min_fresh {
            parts.push(format!("min-fresh={}", format_delta_seconds(t)));
        }
        if self.private {
            parts.push(list("private", &self.private_headers));
        }
        for e in &self.extensions {
            parts.push(e.to_string());
        }
        f.write_str(&parts.join(", "))
    }
}

impl HeaderValueElement for CacheControlHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        Self::parse_lines([element])
    }

    fn split_line(line: &str) -> Vec<&str> {
        // The whole header is one value.
        vec![line]
    }
}
parse_impls!(CacheControlHeaderValue);

// ---------------------------------------------------------------------------
// ContentDispositionHeaderValue

/// `ContentDispositionHeaderValue`: `attachment; filename="report.pdf"`, or a
/// `form-data` part header in multipart content.
///
/// File names that aren't plain ASCII are written the way .NET writes them:
/// [`set_file_name`](Self::set_file_name) uses a MIME encoded word, and
/// [`set_file_name_star`](Self::set_file_name_star) RFC 5987 encoding.
#[derive(Debug, Clone, Eq)]
pub struct ContentDispositionHeaderValue {
    disposition_type: String,
    parameters: Vec<NameValueHeaderValue>,
}

impl ContentDispositionHeaderValue {
    /// `new ContentDispositionHeaderValue(dispositionType)`
    pub fn new(disposition_type: &str) -> Result<Self> {
        if !is_token(disposition_type) {
            return Err(invalid_format(disposition_type));
        }
        Ok(Self { disposition_type: disposition_type.to_owned(), parameters: Vec::new() })
    }

    /// `DispositionType`
    pub fn disposition_type(&self) -> &str {
        &self.disposition_type
    }

    /// `Parameters`
    pub fn parameters(&self) -> &[NameValueHeaderValue] {
        &self.parameters
    }

    /// `Parameters`, for adding or removing parameters.
    pub fn parameters_mut(&mut self) -> &mut Vec<NameValueHeaderValue> {
        &mut self.parameters
    }

    /// `Name`, unquoted and decoded.
    pub fn name(&self) -> Option<String> {
        self.get_decoded("name")
    }

    /// `Name = value`
    pub fn set_name(&mut self, name: Option<&str>) {
        self.set_encoded("name", name);
    }

    /// `FileName`, unquoted and decoded.
    pub fn file_name(&self) -> Option<String> {
        self.get_decoded("filename")
    }

    /// `FileName = value`
    pub fn set_file_name(&mut self, file_name: Option<&str>) {
        self.set_encoded("filename", file_name);
    }

    /// `FileNameStar`: the RFC 5987 `filename*` parameter, decoded.
    pub fn file_name_star(&self) -> Option<String> {
        let raw = find_param(&self.parameters, "filename*")?.value()?;
        decode_5987(raw)
    }

    /// `FileNameStar = value`: written as `utf-8''percent-encoded`.
    pub fn set_file_name_star(&mut self, file_name: Option<&str>) {
        set_param(&mut self.parameters, "filename*", file_name.map(encode_5987));
    }

    /// `Size`
    pub fn size(&self) -> Option<i64> {
        parse_int64(find_param(&self.parameters, "size")?.value()?)
    }

    /// `Size = value`. Fails with `ArgumentOutOfRangeException` if negative.
    pub fn set_size(&mut self, size: Option<i64>) -> Result<()> {
        if size.is_some_and(|s| s < 0) {
            return Err(Exception::argument_out_of_range("value", "Non-negative number required."));
        }
        set_param(&mut self.parameters, "size", size.map(|s| s.to_string()));
        Ok(())
    }

    /// `CreationDate`
    pub fn creation_date(&self) -> Option<DateTimeOffset> {
        self.get_date("creation-date")
    }

    /// `CreationDate = value`
    pub fn set_creation_date(&mut self, date: Option<DateTimeOffset>) {
        set_param(&mut self.parameters, "creation-date", date.map(|d| quote(&format_date(&d))));
    }

    /// `ModificationDate`
    pub fn modification_date(&self) -> Option<DateTimeOffset> {
        self.get_date("modification-date")
    }

    /// `ModificationDate = value`
    pub fn set_modification_date(&mut self, date: Option<DateTimeOffset>) {
        set_param(&mut self.parameters, "modification-date", date.map(|d| quote(&format_date(&d))));
    }

    /// `ReadDate`
    pub fn read_date(&self) -> Option<DateTimeOffset> {
        self.get_date("read-date")
    }

    /// `ReadDate = value`
    pub fn set_read_date(&mut self, date: Option<DateTimeOffset>) {
        set_param(&mut self.parameters, "read-date", date.map(|d| quote(&format_date(&d))));
    }

    fn get_date(&self, name: &str) -> Option<DateTimeOffset> {
        parse_date(&unquote(find_param(&self.parameters, name)?.value()?))
    }

    fn get_decoded(&self, name: &str) -> Option<String> {
        let raw = find_param(&self.parameters, name)?.value()?;
        let unquoted = unquote(raw);
        Some(decode_mime(&unquoted).unwrap_or(unquoted))
    }

    fn set_encoded(&mut self, name: &str, value: Option<&str>) {
        let encoded = value.map(|v| {
            if is_token(v) {
                v.to_owned()
            } else if v.bytes().all(|b| b == b'\t' || (b' '..0x7F).contains(&b)) {
                quote(v)
            } else {
                format!("\"=?utf-8?B?{}?=\"", Convert::to_base64_string(v.as_bytes()))
            }
        });
        set_param(&mut self.parameters, name, encoded);
    }
}

/// Decodes a MIME encoded word (`=?utf-8?B?...?=` or `=?utf-8?Q?...?=`).
fn decode_mime(s: &str) -> Option<String> {
    let inner = s.strip_prefix("=?")?.strip_suffix("?=")?;
    let mut parts = inner.splitn(3, '?');
    let charset = parts.next()?;
    let encoding = parts.next()?;
    let text = parts.next()?;
    let bytes = if encoding.eq_ignore_ascii_case("b") {
        Convert::from_base64_string(text).ok()?
    } else if encoding.eq_ignore_ascii_case("q") {
        percent_decode(&text.replace('_', " ").replace('=', "%"))?
    } else {
        return None;
    };
    let encoding = rustnet_system::Encoding::get_encoding(charset).ok()?;
    Some(encoding.get_string(&bytes))
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn decode_5987(raw: &str) -> Option<String> {
    let mut parts = raw.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let text = parts.next()?;
    let bytes = percent_decode(text)?;
    let encoding = rustnet_system::Encoding::get_encoding(charset).ok()?;
    Some(encoding.get_string(&bytes))
}

fn encode_5987(value: &str) -> String {
    let mut out = String::from("utf-8''");
    for &b in value.as_bytes() {
        // attr-char from RFC 5987.
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl PartialEq for ContentDispositionHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.disposition_type.eq_ignore_ascii_case(&other.disposition_type)
            && eq_params(&self.parameters, &other.parameters)
    }
}

impl fmt::Display for ContentDispositionHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.disposition_type)?;
        write_params(f, &self.parameters)
    }
}

impl HeaderValueElement for ContentDispositionHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let len = token_length(element.as_bytes(), 0);
        if len == 0 {
            return None;
        }
        let params = parse_parameters(&element[len..])?;
        Some(Self { disposition_type: element[..len].to_owned(), parameters: to_params(params) })
    }

    fn split_line(line: &str) -> Vec<&str> {
        vec![line.trim()]
    }
}
parse_impls!(ContentDispositionHeaderValue);

// ---------------------------------------------------------------------------
// Range headers

/// `RangeItemHeaderValue`: one `from-to` range of a `Range` header; either
/// end may be open (`500-` or the suffix range `-500`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeItemHeaderValue {
    from: Option<i64>,
    to: Option<i64>,
}

impl RangeItemHeaderValue {
    /// `new RangeItemHeaderValue(from, to)`. Fails with
    /// `ArgumentException` if both are `None`, either is negative, or
    /// `from > to`.
    pub fn new(from: Option<i64>, to: Option<i64>) -> Result<Self> {
        if from.is_none() && to.is_none() {
            return Err(Exception::argument(
                "from",
                "Invalid range. At least one of the two parameters must not be null.",
            ));
        }
        if from.is_some_and(|f| f < 0) {
            return Err(Exception::argument_out_of_range("from", "Non-negative number required."));
        }
        if to.is_some_and(|t| t < 0) {
            return Err(Exception::argument_out_of_range("to", "Non-negative number required."));
        }
        if matches!((from, to), (Some(f), Some(t)) if f > t) {
            return Err(Exception::argument_out_of_range(
                "from",
                "The 'from' value must be less than or equal to the 'to' value.",
            ));
        }
        Ok(Self { from, to })
    }

    /// `From`
    pub fn from(&self) -> Option<i64> {
        self.from
    }

    /// `To`
    pub fn to(&self) -> Option<i64> {
        self.to
    }
}

impl fmt::Display for RangeItemHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(from) = self.from {
            write!(f, "{from}")?;
        }
        f.write_str("-")?;
        if let Some(to) = self.to {
            write!(f, "{to}")?;
        }
        Ok(())
    }
}

fn parse_range_item(s: &str) -> Option<RangeItemHeaderValue> {
    let (from, to) = s.split_once('-')?;
    let from = from.trim();
    let to = to.trim();
    let from = if from.is_empty() { None } else { Some(parse_int64(from)?) };
    let to = if to.is_empty() { None } else { Some(parse_int64(to)?) };
    RangeItemHeaderValue::new(from, to).ok()
}

/// `RangeHeaderValue`: a `Range` request header, `bytes=0-499, 1000-`.
#[derive(Debug, Clone, Eq)]
pub struct RangeHeaderValue {
    unit: String,
    ranges: Vec<RangeItemHeaderValue>,
}

impl RangeHeaderValue {
    /// `new RangeHeaderValue()`: unit `bytes`, no ranges yet.
    pub fn new() -> Self {
        Self { unit: "bytes".to_owned(), ranges: Vec::new() }
    }

    /// `new RangeHeaderValue(from, to)`: unit `bytes`, one range.
    pub fn with_range(from: Option<i64>, to: Option<i64>) -> Result<Self> {
        let mut v = Self::new();
        v.ranges.push(RangeItemHeaderValue::new(from, to)?);
        Ok(v)
    }

    /// `Unit`
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// `Unit = value`
    pub fn set_unit(&mut self, unit: &str) -> Result<()> {
        if !is_token(unit) {
            return Err(invalid_format(unit));
        }
        self.unit = unit.to_owned();
        Ok(())
    }

    /// `Ranges`
    pub fn ranges(&self) -> &[RangeItemHeaderValue] {
        &self.ranges
    }

    /// `Ranges`, for adding or removing ranges.
    pub fn ranges_mut(&mut self) -> &mut Vec<RangeItemHeaderValue> {
        &mut self.ranges
    }
}

impl Default for RangeHeaderValue {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for RangeHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.unit.eq_ignore_ascii_case(&other.unit)
            && self.ranges.len() == other.ranges.len()
            && self.ranges.iter().all(|r| other.ranges.contains(r))
    }
}

impl fmt::Display for RangeHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}=", self.unit)?;
        for (i, r) in self.ranges.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            r.fmt(f)?;
        }
        Ok(())
    }
}

impl HeaderValueElement for RangeHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let (unit, ranges) = element.split_once('=')?;
        let unit = unit.trim();
        if !is_token(unit) {
            return None;
        }
        let ranges = split_list(ranges).into_iter().map(parse_range_item).collect::<Option<Vec<_>>>()?;
        if ranges.is_empty() {
            return None;
        }
        Some(Self { unit: unit.to_owned(), ranges })
    }

    fn split_line(line: &str) -> Vec<&str> {
        vec![line.trim()]
    }
}
parse_impls!(RangeHeaderValue);

/// `ContentRangeHeaderValue`: a `Content-Range` response header,
/// `bytes 0-499/1234`, `bytes */1234` or `bytes 0-499/*`.
#[derive(Debug, Clone, Eq)]
pub struct ContentRangeHeaderValue {
    unit: String,
    from: Option<i64>,
    to: Option<i64>,
    length: Option<i64>,
}

impl ContentRangeHeaderValue {
    /// `new ContentRangeHeaderValue(from, to, length)`
    pub fn new(from: i64, to: i64, length: i64) -> Result<Self> {
        if length < 0 || to < 0 || to > length || from < 0 || from > to {
            return Err(Exception::argument_out_of_range(
                "from",
                "Specified argument was out of the range of valid values.",
            ));
        }
        Ok(Self { unit: "bytes".to_owned(), from: Some(from), to: Some(to), length: Some(length) })
    }

    /// `new ContentRangeHeaderValue(from, to)`: unknown length.
    pub fn with_range(from: i64, to: i64) -> Result<Self> {
        if to < 0 || from < 0 || from > to {
            return Err(Exception::argument_out_of_range(
                "from",
                "Specified argument was out of the range of valid values.",
            ));
        }
        Ok(Self { unit: "bytes".to_owned(), from: Some(from), to: Some(to), length: None })
    }

    /// `new ContentRangeHeaderValue(length)`: `bytes */length`.
    pub fn with_length(length: i64) -> Result<Self> {
        if length < 0 {
            return Err(Exception::argument_out_of_range("length", "Non-negative number required."));
        }
        Ok(Self { unit: "bytes".to_owned(), from: None, to: None, length: Some(length) })
    }

    /// `Unit`
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// `From`
    pub fn from(&self) -> Option<i64> {
        self.from
    }

    /// `To`
    pub fn to(&self) -> Option<i64> {
        self.to
    }

    /// `Length`
    pub fn length(&self) -> Option<i64> {
        self.length
    }

    /// `HasRange`
    pub fn has_range(&self) -> bool {
        self.from.is_some()
    }

    /// `HasLength`
    pub fn has_length(&self) -> bool {
        self.length.is_some()
    }
}

impl PartialEq for ContentRangeHeaderValue {
    fn eq(&self, other: &Self) -> bool {
        self.unit.eq_ignore_ascii_case(&other.unit)
            && self.from == other.from
            && self.to == other.to
            && self.length == other.length
    }
}

impl fmt::Display for ContentRangeHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ", self.unit)?;
        match (self.from, self.to) {
            (Some(from), Some(to)) => write!(f, "{from}-{to}")?,
            _ => f.write_str("*")?,
        }
        match self.length {
            Some(l) => write!(f, "/{l}"),
            None => f.write_str("/*"),
        }
    }
}

impl HeaderValueElement for ContentRangeHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        let (unit, rest) = element.split_once([' ', '\t'])?;
        if !is_token(unit) {
            return None;
        }
        let (range, length) = rest.trim().split_once('/')?;
        let length = match length.trim() {
            "*" => None,
            l => Some(parse_int64(l)?),
        };
        let (from, to) = match range.trim() {
            "*" => (None, None),
            r => {
                let (f, t) = r.split_once('-')?;
                (Some(parse_int64(f.trim())?), Some(parse_int64(t.trim())?))
            }
        };
        match (from, to, length) {
            (None, None, None) => return None,
            (Some(f), Some(t), _) if f > t => return None,
            (Some(_), Some(t), Some(l)) if t >= l => return None,
            _ => {}
        }
        Some(Self { unit: unit.to_owned(), from, to, length })
    }

    fn split_line(line: &str) -> Vec<&str> {
        vec![line.trim()]
    }
}
parse_impls!(ContentRangeHeaderValue);

// ---------------------------------------------------------------------------
// RetryConditionHeaderValue

/// `RetryConditionHeaderValue`: a `Retry-After` value, either a date or a
/// number of seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryConditionHeaderValue {
    /// `new RetryConditionHeaderValue(DateTimeOffset)`
    Date(DateTimeOffset),
    /// `new RetryConditionHeaderValue(TimeSpan)`
    Delta(TimeSpan),
}

impl RetryConditionHeaderValue {
    /// `Date`
    pub fn date(&self) -> Option<DateTimeOffset> {
        match self {
            Self::Date(d) => Some(*d),
            Self::Delta(_) => None,
        }
    }

    /// `Delta`
    pub fn delta(&self) -> Option<TimeSpan> {
        match self {
            Self::Delta(d) => Some(*d),
            Self::Date(_) => None,
        }
    }
}

impl fmt::Display for RetryConditionHeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Date(d) => f.write_str(&format_date(d)),
            Self::Delta(t) => f.write_str(&format_delta_seconds(*t)),
        }
    }
}

impl HeaderValueElement for RetryConditionHeaderValue {
    fn parse_element(element: &str) -> Option<Self> {
        if element.bytes().all(|b| b.is_ascii_digit()) {
            return parse_delta_seconds(element).map(Self::Delta);
        }
        parse_date(element).map(Self::Date)
    }

    fn split_line(line: &str) -> Vec<&str> {
        vec![line.trim()]
    }
}
parse_impls!(RetryConditionHeaderValue);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_types() {
        let v = MediaTypeHeaderValue::parse("application/json;charset=\"utf-8\"; foo=bar").unwrap();
        assert_eq!(v.media_type(), "application/json");
        assert_eq!(v.char_set(), Some("\"utf-8\""));
        assert_eq!(v.to_string(), "application/json; charset=\"utf-8\"; foo=bar");
        assert!(MediaTypeHeaderValue::parse("text").is_err());
        assert!(MediaTypeHeaderValue::parse("text/plain;").is_ok());
        assert_eq!(
            MediaTypeHeaderValue::parse("TEXT/Plain; A=b").unwrap(),
            MediaTypeHeaderValue::parse("text/plain;a=B").unwrap()
        );
        let mut q = MediaTypeWithQualityHeaderValue::with_quality("text/html", 0.5).unwrap();
        assert_eq!(q.to_string(), "text/html; q=0.5");
        assert_eq!(q.quality(), Some(0.5));
        q.set_quality(None).unwrap();
        assert_eq!(q.to_string(), "text/html");
        assert!(q.set_quality(Some(2.0)).is_err());
        assert!(MediaTypeWithQualityHeaderValue::parse("text/html; q=x").is_err());
    }

    #[test]
    fn authentication_challenges_split() {
        let parts = AuthenticationHeaderValue::split_line(r#"Basic realm="a, b", charset="UTF-8", Bearer, Digest x=1"#);
        assert_eq!(parts, vec![r#"Basic realm="a, b", charset="UTF-8""#, "Bearer", "Digest x=1"]);
        let v = AuthenticationHeaderValue::parse("Bearer abc.def==").unwrap();
        assert_eq!(v.scheme(), "Bearer");
        assert_eq!(v.parameter(), Some("abc.def=="));
        assert!(AuthenticationHeaderValue::parse("Bad\"Scheme x").is_err());
    }

    #[test]
    fn products() {
        let parts =
            ProductInfoHeaderValue::split_line("Mozilla/5.0 (Windows NT 10.0; (nested)) rustnet/1.0 MyApp / 2.0");
        assert_eq!(parts, vec!["Mozilla/5.0", "(Windows NT 10.0; (nested))", "rustnet/1.0", "MyApp / 2.0"]);
        assert_eq!(ProductInfoHeaderValue::parse("MyApp / 2.0").unwrap().to_string(), "MyApp/2.0");
        let p = ProductInfoHeaderValue::parse("rustnet/1.0").unwrap();
        assert_eq!(p.product().unwrap().version(), Some("1.0"));
        assert!(ProductInfoHeaderValue::from_comment("no parens").is_err());
    }

    #[test]
    fn etags_and_strings_with_quality() {
        let e = EntityTagHeaderValue::parse("W/\"abc\"").unwrap();
        assert!(e.is_weak());
        assert_eq!(e.tag(), "\"abc\"");
        assert_eq!(EntityTagHeaderValue::parse("*").unwrap(), EntityTagHeaderValue::any());
        assert!(EntityTagHeaderValue::parse("abc").is_err());
        let s = StringWithQualityHeaderValue::parse("gzip;q=0.8").unwrap();
        assert_eq!(s.to_string(), "gzip; q=0.8");
        assert!(StringWithQualityHeaderValue::parse("gzip;level=1").is_err());
    }

    #[test]
    fn cache_control() {
        let cc = CacheControlHeaderValue::parse("no-cache=\"Set-Cookie, X\", max-stale, private, ext=1").unwrap();
        assert!(cc.no_cache && cc.max_stale && cc.private);
        assert_eq!(cc.no_cache_headers, vec!["Set-Cookie", "X"]);
        assert_eq!(cc.extensions[0].to_string(), "ext=1");
        assert_eq!(cc.to_string(), "no-cache=\"Set-Cookie, X\", max-stale, private, ext=1");
        assert!(CacheControlHeaderValue::parse("max-age=abc").is_err());
    }

    #[test]
    fn content_disposition() {
        let mut cd = ContentDispositionHeaderValue::new("form-data").unwrap();
        cd.set_name(Some("file"));
        cd.set_file_name(Some("my report.pdf"));
        cd.set_file_name_star(Some("résumé.pdf"));
        assert_eq!(
            cd.to_string(),
            "form-data; name=file; filename=\"my report.pdf\"; filename*=utf-8''r%C3%A9sum%C3%A9.pdf"
        );
        let back = ContentDispositionHeaderValue::parse(&cd.to_string()).unwrap();
        assert_eq!(back.file_name().as_deref(), Some("my report.pdf"));
        assert_eq!(back.file_name_star().as_deref(), Some("résumé.pdf"));
        cd.set_file_name(Some("a\u{1}b"));
        assert_eq!(cd.file_name().as_deref(), Some("a\u{1}b"), "control characters are MIME-encoded");
        cd.set_file_name(Some("ünï"));
        assert_eq!(cd.file_name().as_deref(), Some("ünï"));
        cd.set_size(Some(10)).unwrap();
        assert_eq!(cd.size(), Some(10));
    }

    #[test]
    fn ranges() {
        let r = RangeHeaderValue::parse("bytes=0-499, -500, 1000-").unwrap();
        assert_eq!(r.ranges().len(), 3);
        assert_eq!(r.to_string(), "bytes=0-499, -500, 1000-");
        assert!(RangeHeaderValue::parse("bytes=5-1").is_err());
        let c = ContentRangeHeaderValue::parse("bytes 0-499/1234").unwrap();
        assert_eq!((c.from(), c.to(), c.length()), (Some(0), Some(499), Some(1234)));
        assert_eq!(ContentRangeHeaderValue::parse("bytes */1234").unwrap().to_string(), "bytes */1234");
        assert!(ContentRangeHeaderValue::parse("bytes 0-1234/1234").is_err());
    }

    #[test]
    fn retry_after() {
        assert_eq!(
            RetryConditionHeaderValue::parse("120").unwrap(),
            RetryConditionHeaderValue::Delta(TimeSpan::from_hms(0, 2, 0))
        );
        let d = RetryConditionHeaderValue::parse("Fri, 31 Dec 1999 23:59:59 GMT").unwrap();
        assert_eq!(d.to_string(), "Fri, 31 Dec 1999 23:59:59 GMT");
    }
}
