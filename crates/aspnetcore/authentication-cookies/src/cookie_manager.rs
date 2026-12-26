//! `ICookieManager` and `ChunkingCookieManager`

use rustnet_aspnetcore_http::{CookieOptions, HttpContext, RequestCookieCollection};
use rustnet_system::{Exception, Result};

/// `ICookieManager`: reads and writes the cookie of a scheme.
pub trait ICookieManager: Send + Sync {
    /// `GetRequestCookie(context, key)`
    fn get_request_cookie(&self, context: &HttpContext, key: &str) -> Result<Option<String>>;

    /// `AppendResponseCookie(context, key, value, options)`
    fn append_response_cookie(
        &self,
        context: &HttpContext,
        key: &str,
        value: &str,
        options: &CookieOptions,
    ) -> Result<()>;

    /// `DeleteCookie(context, key, options)`
    fn delete_cookie(&self, context: &HttpContext, key: &str, options: &CookieOptions) -> Result<()>;
}

/// `ChunkingCookieManager`: splits a value that is too long for browsers into
/// several cookies: `key` with how many there are, then `keyC1`, `keyC2` and
/// so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkingCookieManager {
    /// `ChunkSize`: how long a cookie may be with its name and attributes.
    /// [`DEFAULT_CHUNK_SIZE`](Self::DEFAULT_CHUNK_SIZE) by default; `None`
    /// never splits.
    pub chunk_size: Option<usize>,
    /// `ThrowForPartialCookies`: whether it is an error if the client doesn't
    /// send all the parts. If not, the default, the cookie isn't valid.
    pub throw_for_partial_cookies: bool,
}

/// What the first cookie says: `chunks-3`.
const CHUNK_COUNT_PREFIX: &str = "chunks-";
/// `C123`, and what .NET adds to be safe.
const RESERVED: usize = 10;
/// The `C` and digits of a chunk's name.
const NAME_SUFFIX: usize = 3;

impl Default for ChunkingCookieManager {
    fn default() -> Self {
        Self { chunk_size: Some(Self::DEFAULT_CHUNK_SIZE), throw_for_partial_cookies: false }
    }
}

fn chunk_name(key: &str, number: usize) -> String {
    format!("{key}C{number}")
}

/// How many chunks the cookie says there are, or 0 if it is a whole one.
fn chunks_count(cookies: &RequestCookieCollection, key: &str) -> usize {
    let count = cookies.get(key).and_then(|value| value.strip_prefix(CHUNK_COUNT_PREFIX));
    // The client may claim any number, so only use it as a limit.
    count.filter(|count| count.bytes().all(|b| b.is_ascii_digit())).and_then(|count| count.parse().ok()).unwrap_or(0)
}

impl ChunkingCookieManager {
    /// `DefaultChunkSize`: browsers take about 4096 bytes.
    pub const DEFAULT_CHUNK_SIZE: usize = 4050;

    /// Deletes the client's chunks from number `first` on.
    fn delete_chunks(context: &HttpContext, key: &str, first: usize, options: &CookieOptions) -> Result<()> {
        let cookies = context.request().cookies();
        for number in first..=chunks_count(&cookies, key) {
            let name = chunk_name(key, number);
            if !cookies.contains_key(&name) {
                break;
            }
            context.response().cookies().delete_with(&name, options)?;
        }
        Ok(())
    }
}

impl ICookieManager for ChunkingCookieManager {
    fn get_request_cookie(&self, context: &HttpContext, key: &str) -> Result<Option<String>> {
        let cookies = context.request().cookies();
        let Some(value) = cookies.get(key) else { return Ok(None) };
        let count = chunks_count(&cookies, key);
        if count == 0 {
            return Ok(Some(value.to_owned()));
        }
        let mut whole = String::new();
        for number in 1..=count {
            match cookies.get(&chunk_name(key, number)) {
                Some(chunk) => whole.push_str(chunk),
                None if self.throw_for_partial_cookies => {
                    return Err(Exception::format(format!(
                        "The chunked cookie is incomplete. Only {} of the expected {count} chunks were found, \
                         totaling {} characters. A client size limit may have been exceeded.",
                        number - 1,
                        whole.len()
                    )));
                }
                // Not a valid value either.
                None => return Ok(Some(value.to_owned())),
            }
        }
        Ok(Some(whole))
    }

    fn append_response_cookie(
        &self,
        context: &HttpContext,
        key: &str,
        value: &str,
        options: &CookieOptions,
    ) -> Result<()> {
        let cookies = context.response().cookies();
        let length = options.create_cookie_header(key, "")?.len();
        let Some(chunk_size) = self.chunk_size.filter(|size| *size <= length + value.len()) else {
            // The client may still have the chunks of a longer value.
            Self::delete_chunks(context, key, 1, options)?;
            return cookies.append_with(key, value, options);
        };
        if chunk_size < length + RESERVED {
            return Err(Exception::invalid_operation(
                "The cookie key and options are larger than ChunksSize, leaving no room for data.",
            ));
        }
        let chunks = split(value, chunk_size - length - NAME_SUFFIX);
        Self::delete_chunks(context, key, chunks.len() + 1, options)?;
        cookies.append_with(key, &format!("{CHUNK_COUNT_PREFIX}{}", chunks.len()), options)?;
        for (index, chunk) in chunks.into_iter().enumerate() {
            cookies.append_with(&chunk_name(key, index + 1), chunk, options)?;
        }
        Ok(())
    }

    fn delete_cookie(&self, context: &HttpContext, key: &str, options: &CookieOptions) -> Result<()> {
        // This response may already have set chunks, which the client would
        // keep.
        let prefix = format!("{key}C");
        let mut own: Vec<String> = context.response().headers().get_values("Set-Cookie");
        own.retain_mut(|line| {
            line.truncate(line.find('=').unwrap_or(0));
            line.strip_prefix(&prefix).is_some_and(|number| number.parse::<usize>().is_ok())
        });
        let cookies = context.response().cookies();
        cookies.delete_with(key, options)?;
        for name in own {
            cookies.delete_with(&name, options)?;
        }
        Self::delete_chunks(context, key, 1, options)
    }
}

/// Parts of at most `size` bytes.
fn split(mut value: &str, size: usize) -> Vec<&str> {
    let mut parts = Vec::with_capacity(value.len() / size + 1);
    while !value.is_empty() {
        let mut end = size.min(value.len());
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        // A character that is longer than a part.
        while end == 0 || !value.is_char_boundary(end) {
            end += 1;
        }
        let (part, rest) = value.split_at(end);
        parts.push(part);
        value = rest;
    }
    parts
}
