//! Conditional and range requests (RFC 9110, sections 13 and 14).

use http::header::{
    HeaderMap, HeaderName, IF_MATCH, IF_MODIFIED_SINCE, IF_NONE_MATCH, IF_RANGE, IF_UNMODIFIED_SINCE, RANGE,
};
use rustnet_extensions_file_providers::IFileInfo;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 9999-12-31T23:59:59Z, the last date a header can hold.
const MAX_HTTP_DATE: i64 = 253_402_300_799;

/// What identifies one version of a file.
pub(crate) struct Validators {
    /// With its quotes. Always strong.
    pub etag: String,
    /// In seconds since 1970: HTTP dates have no fractions.
    last_modified: u64,
    /// The date alone doesn't tell which file it is: there are compressed
    /// ones too, which may be as old.
    is_date_ambiguous: bool,
}

impl Validators {
    /// Those of `file`, which has the content in `encoding`, if any.
    pub fn new(file: &dyn IFileInfo, encoding: Option<&str>, is_date_ambiguous: bool) -> Self {
        // Before 1970 there are no HTTP dates (such files come from archives).
        let last_modified = file.last_modified().to_unix_time_seconds().clamp(0, MAX_HTTP_DATE) as u64;
        // `lastModified.ToFileTime() ^ length`
        let file_time = (last_modified + 11_644_473_600) * 10_000_000;
        let hash = file_time ^ file.length();
        // Never the same as the original's: a client could combine parts.
        let etag = match encoding {
            Some(encoding) => format!("\"{hash:x}-{encoding}\""),
            None => format!("\"{hash:x}\""),
        };
        Self { etag, last_modified, is_date_ambiguous }
    }

    /// The `Last-Modified` header.
    pub fn last_modified(&self) -> String {
        httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(self.last_modified))
    }
}

/// How the request's conditions turn out. In .NET's order: the greatest of
/// the conditions decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Precondition {
    Unspecified,
    NotModified,
    ShouldProcess,
    Failed,
}

/// `StaticFileContext.ComprehendRequestHeaders` and `GetPreconditionState`.
pub(crate) fn precondition(headers: &HeaderMap, file: &Validators) -> Precondition {
    let when = |condition, yes, no| if condition { yes } else { no };
    let if_match = match_tags(headers, IF_MATCH, |tag| tag == file.etag)
        .map(|matches| when(matches, Precondition::ShouldProcess, Precondition::Failed));
    let if_none_match = match_tags(headers, IF_NONE_MATCH, |tag| tag.strip_prefix("W/").unwrap_or(tag) == file.etag)
        .map(|matches| when(matches, Precondition::NotModified, Precondition::ShouldProcess));
    // A date in the future says nothing.
    let now = seconds(SystemTime::now());
    let date = |name| Some(parse_date(headers.get(name)?.to_str().ok()?)?).filter(|date| *date <= now);
    let if_modified_since = date(IF_MODIFIED_SINCE)
        .map(|date| when(date < file.last_modified, Precondition::ShouldProcess, Precondition::NotModified));
    let if_unmodified_since = date(IF_UNMODIFIED_SINCE)
        .map(|date| when(date >= file.last_modified, Precondition::ShouldProcess, Precondition::Failed));
    [if_match, if_none_match, if_modified_since, if_unmodified_since]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(Precondition::Unspecified)
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_secs())
}

fn parse_date(text: &str) -> Option<u64> {
    httpdate::parse_http_date(text.trim()).ok().map(seconds)
}

/// Whether the header has `*` or a tag that `matches`. `None` if it has no
/// tags at all.
fn match_tags(headers: &HeaderMap, name: HeaderName, matches: impl Fn(&str) -> bool) -> Option<bool> {
    let mut found = None;
    for line in headers.get_all(name) {
        let mut rest = line.to_str().unwrap_or_default();
        while let Some((tag, after)) = next_tag(rest) {
            if tag == "*" || matches(tag) {
                return Some(true);
            }
            found = Some(false);
            rest = after;
        }
    }
    found
}

/// The first entity tag (or `*`) of a list, and what follows it. Skips
/// anything malformed.
fn next_tag(mut list: &str) -> Option<(&str, &str)> {
    loop {
        list = list.trim_start_matches([',', ' ', '\t']);
        if list.is_empty() {
            return None;
        }
        if let Some(rest) = list.strip_prefix('*') {
            return Some(("*", rest));
        }
        let start = if list.starts_with("W/") { 2 } else { 0 };
        if let Some(length) = list[start..].strip_prefix('"').and_then(|opaque| opaque.find('"')) {
            return Some(list.split_at(start + length + 2));
        }
        list = &list[list.find(',')?..];
    }
}

/// The part of the file a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeRequest {
    /// All of it: there is no range, or none that can be served by itself.
    Whole,
    /// `length` bytes from `start`; never empty.
    Part { start: u64, length: u64 },
    /// The range is outside the file.
    NotSatisfiable,
}

/// `RangeHelper.ParseRange` and `ComputeIfRange`.
pub(crate) fn range(headers: &HeaderMap, file: &Validators, file_length: u64) -> RangeRequest {
    let mut lines = headers.get_all(RANGE).iter();
    let (Some(line), None) = (lines.next(), lines.next()) else { return RangeRequest::Whole };
    let Some((first, last)) = line.to_str().ok().and_then(parse_range) else { return RangeRequest::Whole };
    if !headers.get(IF_RANGE).is_none_or(|condition| condition.to_str().is_ok_and(|text| is_current(text, file))) {
        return RangeRequest::Whole;
    }
    // Then it is the only condition that says which version the client has.
    let only_date = headers.contains_key(IF_UNMODIFIED_SINCE)
        && ![IF_RANGE, IF_MATCH].iter().any(|name| headers.contains_key(name));
    if file.is_date_ambiguous && only_date {
        return RangeRequest::Whole;
    }
    let (start, end) = match (first, last) {
        (Some(first), last) => (first, last.unwrap_or(u64::MAX).min(file_length.saturating_sub(1))),
        // The last bytes of the file.
        (None, last) => (file_length - last.unwrap_or(0).min(file_length), file_length.saturating_sub(1)),
    };
    if start >= file_length {
        return RangeRequest::NotSatisfiable;
    }
    RangeRequest::Part { start, length: end - start + 1 }
}

/// `If-Range`: whether the client's part is of this version of the file.
fn is_current(condition: &str, file: &Validators) -> bool {
    let condition = condition.trim();
    if condition.starts_with('"') || condition.starts_with("W/") {
        condition == file.etag // a weak tag never matches
    } else {
        !file.is_date_ambiguous && parse_date(condition).is_some_and(|date| file.last_modified <= date)
    }
}

/// The ends of `bytes=first-last`, `bytes=first-` or `bytes=-count`. `None`
/// for anything else, including lists of ranges.
fn parse_range(text: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (unit, range) = text.split_once('=')?;
    let (first, last) = range.split_once('-')?;
    let number = |text: &str| match text.trim_matches([' ', '\t']) {
        "" => Some(None),
        digits if digits.bytes().all(|b| b.is_ascii_digit()) => digits.parse().ok().map(Some),
        _ => None,
    };
    let (first, last) = (number(first)?, number(last)?);
    let ordered = match (first, last) {
        (Some(first), Some(last)) => first <= last,
        (None, None) => false,
        _ => true,
    };
    (unit.trim().eq_ignore_ascii_case("bytes") && ordered).then_some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Precondition::*;

    const TIME: u64 = 1_700_000_000; // Tue, 14 Nov 2023 22:13:20 GMT
    const SAME: &str = "Tue, 14 Nov 2023 22:13:20 GMT";
    const EARLIER: &str = "Tue, 14 Nov 2023 22:13:19 GMT";
    const LATER: &str = "Tue, 14 Nov 2023 22:13:21 GMT";

    fn file() -> Validators {
        Validators { etag: "\"abc\"".into(), last_modified: TIME, is_date_ambiguous: false }
    }

    fn headers(lines: &[(HeaderName, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in lines {
            map.append(name, http::HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn conditions() {
        let future = "Fri, 31 Dec 9999 23:59:59 GMT";
        for (lines, expected) in [
            (&[][..], Unspecified),
            (&[(IF_NONE_MATCH, "\"abc\"")], NotModified),
            (&[(IF_NONE_MATCH, "W/\"abc\"")], NotModified),
            (&[(IF_NONE_MATCH, "\"x,y\" , \"abc\"")], NotModified),
            (&[(IF_NONE_MATCH, "\"x\""), (IF_NONE_MATCH, "\"abc\"")], NotModified),
            (&[(IF_NONE_MATCH, "junk, \"abc\"")], NotModified),
            (&[(IF_NONE_MATCH, "*")], NotModified),
            (&[(IF_NONE_MATCH, "\"x\"")], ShouldProcess),
            (&[(IF_NONE_MATCH, "\"abc")], Unspecified),
            (&[(IF_NONE_MATCH, "abc")], Unspecified),
            (&[(IF_NONE_MATCH, "")], Unspecified),
            (&[(IF_MATCH, "\"abc\"")], ShouldProcess),
            (&[(IF_MATCH, "*")], ShouldProcess),
            (&[(IF_MATCH, "\"x\", \"y\"")], Failed),
            (&[(IF_MATCH, "W/\"abc\"")], Failed),
            (&[(IF_MODIFIED_SINCE, SAME)], NotModified),
            (&[(IF_MODIFIED_SINCE, LATER)], NotModified),
            (&[(IF_MODIFIED_SINCE, EARLIER)], ShouldProcess),
            (&[(IF_MODIFIED_SINCE, future)], Unspecified),
            (&[(IF_MODIFIED_SINCE, "yesterday")], Unspecified),
            (&[(IF_UNMODIFIED_SINCE, SAME)], ShouldProcess),
            (&[(IF_UNMODIFIED_SINCE, EARLIER)], Failed),
            // A tag that changed wins over a date that didn't.
            (&[(IF_NONE_MATCH, "\"x\""), (IF_MODIFIED_SINCE, SAME)], ShouldProcess),
            (&[(IF_NONE_MATCH, "\"abc\""), (IF_MODIFIED_SINCE, SAME)], NotModified),
            (&[(IF_NONE_MATCH, "\"abc\""), (IF_MATCH, "\"x\"")], Failed),
        ] {
            assert_eq!(precondition(&headers(lines), &file()), expected, "{lines:?}");
        }
    }

    #[test]
    fn ranges() {
        use RangeRequest::*;
        let part = |start, length| Part { start, length };
        for (text, expected) in [
            ("bytes=0-0", part(0, 1)),
            ("bytes=2-4", part(2, 3)),
            ("bytes=2-", part(2, 8)),
            ("bytes=9-100", part(9, 1)),
            ("bytes=-3", part(7, 3)),
            ("bytes=-100", part(0, 10)),
            ("Bytes = 1 - 2", part(1, 2)),
            ("bytes=0-18446744073709551615", part(0, 10)),
            ("bytes=10-", NotSatisfiable),
            ("bytes=10-20", NotSatisfiable),
            ("bytes=-0", NotSatisfiable),
            ("bytes=4-2", Whole),
            ("bytes=-", Whole),
            ("bytes=", Whole),
            ("bytes=a-b", Whole),
            ("bytes=+1-2", Whole),
            ("bytes=0-1,3-4", Whole),
            ("bytes=0-99999999999999999999", Whole),
            ("lines=0-1", Whole),
            ("", Whole),
        ] {
            assert_eq!(range(&headers(&[(RANGE, text)]), &file(), 10), expected, "{text}");
        }
        assert_eq!(range(&headers(&[]), &file(), 10), Whole);
        assert_eq!(range(&headers(&[(RANGE, "bytes=0-1"), (RANGE, "bytes=3-4")]), &file(), 10), Whole);
        for text in ["bytes=0-", "bytes=-1", "bytes=0-0"] {
            assert_eq!(range(&headers(&[(RANGE, text)]), &file(), 0), NotSatisfiable, "{text}");
        }
    }

    #[test]
    fn if_range() {
        for (condition, current) in [
            ("\"abc\"", true),
            ("\"x\"", false),
            ("W/\"abc\"", false),
            (SAME, true),
            (EARLIER, false),
            ("nonsense", false),
        ] {
            let headers = headers(&[(RANGE, "bytes=1-2"), (IF_RANGE, condition)]);
            let part = RangeRequest::Part { start: 1, length: 2 };
            assert_eq!(range(&headers, &file(), 10) == part, current, "{condition}");
        }
    }
}
