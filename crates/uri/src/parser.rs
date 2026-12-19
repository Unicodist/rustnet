//! The parser and component builder: a port of .NET's `Uri` internals
//! (`ParseScheme`, `PrivateParseMinimal`, `CheckAuthorityHelper`,
//! `CreateUriInfo`, `ParseRemaining`, `CreateHostString`, `RecreateParts`,
//! `GetCanonicalPath`, `GetLocalPath`).
//!
//! Unlike .NET, which parses lazily, everything is parsed when the `Uri` is
//! created; the observable results are the same.

use unicode_normalization::UnicodeNormalization;

use crate::escape::{self, DUMMY, UnescapeMode, is_lws};
use crate::host::{dns, ipv4, ipv6, unc};
use crate::syntax::{SCHEME_LENGTH_LIMIT, Syntax, flags as sf};
use crate::{UriComponents, UriKind};

/// .NET's `Uri.Flags`, bit for bit.
pub(crate) mod fl {
    pub(crate) const SCHEME_NOT_CANONICAL: u64 = 1 << 0;
    pub(crate) const USER_NOT_CANONICAL: u64 = 1 << 1;
    pub(crate) const HOST_NOT_CANONICAL: u64 = 1 << 2;
    pub(crate) const PORT_NOT_CANONICAL: u64 = 1 << 3;
    pub(crate) const PATH_NOT_CANONICAL: u64 = 1 << 4;
    pub(crate) const QUERY_NOT_CANONICAL: u64 = 1 << 5;
    pub(crate) const FRAGMENT_NOT_CANONICAL: u64 = 1 << 6;
    pub(crate) const CANNOT_DISPLAY_CANONICAL: u64 = 0x7F;
    pub(crate) const E_USER_NOT_CANONICAL: u64 = 1 << 7;
    pub(crate) const E_HOST_NOT_CANONICAL: u64 = 1 << 8;
    pub(crate) const E_PORT_NOT_CANONICAL: u64 = 1 << 9;
    pub(crate) const E_PATH_NOT_CANONICAL: u64 = 1 << 10;
    pub(crate) const E_QUERY_NOT_CANONICAL: u64 = 1 << 11;
    pub(crate) const E_FRAGMENT_NOT_CANONICAL: u64 = 1 << 12;
    pub(crate) const E_CANNOT_DISPLAY_CANONICAL: u64 = 0x3F << 7;
    pub(crate) const SHOULD_BE_COMPRESSED: u64 = 1 << 13;
    pub(crate) const FIRST_SLASH_ABSENT: u64 = 1 << 14;
    pub(crate) const BACKSLASH_IN_PATH: u64 = 1 << 15;
    pub(crate) const HOST_TYPE_MASK: u64 = 7 << 32;
    pub(crate) const HOST_NOT_PARSED: u64 = 0;
    pub(crate) const IPV6_HOST_TYPE: u64 = 1 << 32;
    pub(crate) const IPV4_HOST_TYPE: u64 = 2 << 32;
    pub(crate) const DNS_HOST_TYPE: u64 = 3 << 32;
    pub(crate) const UNC_HOST_TYPE: u64 = 4 << 32;
    pub(crate) const BASIC_HOST_TYPE: u64 = 5 << 32;
    pub(crate) const UNKNOWN_HOST_TYPE: u64 = 7 << 32;
    pub(crate) const AUTHORITY_FOUND: u64 = 1 << 36;
    pub(crate) const HAS_USER_INFO: u64 = 1 << 37;
    pub(crate) const LOOPBACK_HOST: u64 = 1 << 38;
    pub(crate) const NOT_DEFAULT_PORT: u64 = 1 << 39;
    pub(crate) const CANONICAL_DNS_HOST: u64 = 1 << 41;
    pub(crate) const DOS_PATH: u64 = 1 << 43;
    pub(crate) const UNC_PATH: u64 = 1 << 44;
    pub(crate) const IMPLICIT_FILE: u64 = 1 << 45;
    pub(crate) const HAS_UNICODE: u64 = 1 << 49;
    pub(crate) const USER_IRI_CANONICAL: u64 = 1 << 50;
    pub(crate) const PATH_IRI_CANONICAL: u64 = 1 << 51;
    pub(crate) const QUERY_IRI_CANONICAL: u64 = 1 << 52;
    pub(crate) const FRAGMENT_IRI_CANONICAL: u64 = 1 << 53;
    pub(crate) const IRI_CANONICAL: u64 = 0xF << 50;
    pub(crate) const UNIX_PATH: u64 = 1 << 54;
    pub(crate) const DISABLE_PATH_AND_QUERY_CANONICALIZATION: u64 = 1 << 55;
}

/// `ParsingError`, in .NET's order (the first four still allow a relative
/// URI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ParsingError {
    BadFormat = 1,
    BadScheme,
    BadAuthority,
    EmptyUriString,
    LastErrorOkayForRelativeUris,
    SchemeLimit,
    MustRootedPath,
    BadHostName,
    BadPort,
    BadAuthorityTerminator,
    CannotCreateRelative,
}

impl ParsingError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::BadFormat => "Invalid URI: The format of the URI could not be determined.",
            Self::BadScheme => "Invalid URI: The URI scheme is not valid.",
            Self::BadAuthority => "Invalid URI: The Authority/Host could not be parsed.",
            Self::EmptyUriString => "Invalid URI: The URI is empty.",
            Self::SchemeLimit => "Invalid URI: The Uri scheme is too long.",
            Self::MustRootedPath => "Invalid URI: A Dos path must be rooted, for example, 'c:\\\\'.",
            Self::BadHostName => "Invalid URI: The hostname could not be parsed.",
            Self::BadPort => "Invalid URI: Invalid port specified.",
            Self::BadAuthorityTerminator => {
                "Invalid URI: The Authority/Host cannot end with a backslash character ('\\\\')."
            }
            Self::CannotCreateRelative => {
                "A relative URI cannot be created because the 'uriString' parameter represents an absolute URI."
            }
            Self::LastErrorOkayForRelativeUris => unreachable!("not an error"),
        }
    }
}

/// .NET's `Check` flags from `CheckCanonical`.
mod check {
    pub(super) const ESCAPED_CANONICAL: u8 = 0x1;
    pub(super) const DISPLAY_CANONICAL: u8 = 0x2;
    pub(super) const DOT_SLASH_ATTN: u8 = 0x4;
    pub(super) const FOUND_NON_ASCII: u8 = 0x8;
    pub(super) const BACKSLASH_IN_PATH: u8 = 0x10;
    pub(super) const RESERVED_FOUND: u8 = 0x20;
    pub(super) const NOT_IRI_CANONICAL: u8 = 0x40;
    pub(super) const DOT_SLASH_ESCAPED: u8 = 0x80;
}

/// A "no delimiter" marker for `CheckCanonical` (.NET's `c_EOL`).
const EOL: char = '\u{FFFE}';

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Offsets {
    pub(crate) scheme: usize,
    pub(crate) user: usize,
    pub(crate) host: usize,
    pub(crate) port_value: u16,
    pub(crate) path: usize,
    pub(crate) query: usize,
    pub(crate) fragment: usize,
    pub(crate) end: usize,
}

/// How a component is rendered (`UriFormat`, plus .NET's internal
/// `V1ToStringUnescape` used by `ToString()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    UriEscaped,
    Unescaped,
    SafeUnescaped,
    V1ToString,
}

/// A parsed absolute or relative URI.
#[derive(Debug, Clone)]
pub(crate) struct Parsed {
    /// `OriginalString`.
    pub(crate) original: String,
    /// `_string`: the input, IRI-normalized when it had Unicode.
    pub(crate) string: Vec<char>,
    pub(crate) flags: u64,
    /// `None` for a relative URI.
    pub(crate) syntax: Option<Syntax>,
    pub(crate) offsets: Offsets,
    pub(crate) host: String,
    pub(crate) scope_id: Option<String>,
}

fn starts_with_ignore_case(s: &[char], prefix: &str) -> bool {
    s.len() >= prefix.len() && s.iter().zip(prefix.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

fn index_of(s: &[char], c: char) -> Option<usize> {
    s.iter().position(|&x| x == c)
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// `CheckSchemeSyntax`.
pub(crate) fn check_scheme_syntax(scheme: &[char]) -> Result<Syntax, ParsingError> {
    if scheme.is_empty() || !scheme[0].is_ascii_alphabetic() || !scheme.iter().all(|&c| is_scheme_char(c)) {
        return Err(ParsingError::BadScheme);
    }
    if scheme.len() > SCHEME_LENGTH_LIMIT {
        return Err(ParsingError::SchemeLimit);
    }
    Ok(Syntax::find_or_unknown(scheme.iter().map(char::to_ascii_lowercase).collect()))
}

/// `ParseSchemeCheckImplicitFile`: the index after the scheme (or where an
/// implicit file path starts) and the syntax.
fn parse_scheme_check_implicit_file(s: &[char], flags: &mut u64) -> Result<(usize, Syntax), ParsingError> {
    let mut i = 0;
    while i < s.len() && is_lws(s[i]) {
        i += 1;
    }
    if !cfg!(windows) && i < s.len() && s[i] == '/' && (i + 1 >= s.len() || !matches!(s[i + 1], '/' | '\\')) {
        *flags |= fl::UNIX_PATH | fl::IMPLICIT_FILE | fl::AUTHORITY_FOUND;
        return Ok((i, Syntax::unix_file()));
    }
    let colon = index_of(&s[i..], ':');
    if i + 2 >= s.len() || colon == Some(0) {
        return Err(ParsingError::BadFormat);
    }
    if matches!(s[i + 1], ':' | '|') {
        if s[i].is_ascii_alphabetic() {
            if matches!(s[i + 2], '\\' | '/') {
                *flags |= fl::DOS_PATH | fl::IMPLICIT_FILE | fl::AUTHORITY_FOUND;
                return Ok((i, Syntax::file()));
            }
            return Err(ParsingError::MustRootedPath);
        }
        return Err(if s[i + 1] == ':' { ParsingError::BadScheme } else { ParsingError::BadFormat });
    } else if matches!(s[i], '/' | '\\') {
        if matches!(s[i + 1], '/' | '\\') {
            *flags |= fl::UNC_PATH | fl::IMPLICIT_FILE | fl::AUTHORITY_FOUND;
            i += 2;
            while i < s.len() && matches!(s[i], '/' | '\\') {
                i += 1;
            }
            return Ok((i, Syntax::file()));
        }
        return Err(ParsingError::BadFormat);
    }
    let Some(colon) = colon else {
        return Err(ParsingError::BadFormat);
    };
    let syntax = check_scheme_syntax(&s[i..i + colon])?;
    Ok((i + colon + 1, syntax))
}

/// `ParseScheme`.
fn parse_scheme(s: &[char], flags: &mut u64) -> Result<(usize, Syntax), ParsingError> {
    if s.is_empty() {
        return Err(ParsingError::EmptyUriString);
    }
    if starts_with_ignore_case(s, "https:") {
        return Ok((6, Syntax::https()));
    }
    if starts_with_ignore_case(s, "http:") {
        return Ok((5, Syntax::http()));
    }
    parse_scheme_check_implicit_file(s, flags)
}

/// `CheckForUnicodeOrEscapedUnreserved`.
fn check_for_unicode_or_escaped_unreserved(s: &[char]) -> bool {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '%' {
            if i + 2 < s.len() {
                if let Some(v) = escape::decode_hex(s[i + 1], s[i + 2]) {
                    if !v.is_ascii() || escape::is_unreserved(v) {
                        return true;
                    }
                }
                i += 2;
            }
        } else if !c.is_ascii() {
            return true;
        }
        i += 1;
    }
    false
}

/// Normalizes to Unicode form C (`NormalizeAndConcat`).
/// `char.ToLowerInvariant`: the simple (one-to-one) lower-case mapping.
fn simple_lower(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    // Only U+0130 lower-cases to more than one character, and its simple
    // mapping is the first of them.
    c.to_lowercase().next().unwrap_or(c)
}

/// `string.Normalize(NormalizationForm.FormC)`, appended to `dest`.
fn push_normalized_c(dest: &mut Vec<char>, s: &[char]) {
    if s.iter().all(char::is_ascii)
        || unicode_normalization::is_nfc_quick(s.iter().copied()) == unicode_normalization::IsNormalized::Yes
    {
        dest.extend_from_slice(s);
    } else {
        dest.extend(s.iter().copied().nfc());
    }
}

impl Parsed {
    pub(crate) fn has(&self, f: u64) -> bool {
        self.flags & f != 0
    }

    fn not_any(&self, f: u64) -> bool {
        self.flags & f == 0
    }

    pub(crate) fn host_type(&self) -> u64 {
        self.flags & fl::HOST_TYPE_MASK
    }

    pub(crate) fn syntax(&self) -> &Syntax {
        self.syntax.as_ref().expect("an absolute URI")
    }

    pub(crate) fn is_implicit_file(&self) -> bool {
        self.has(fl::IMPLICIT_FILE)
    }

    pub(crate) fn is_dos_path(&self) -> bool {
        self.has(fl::DOS_PATH)
    }

    pub(crate) fn is_unc_path(&self) -> bool {
        self.has(fl::UNC_PATH)
    }

    pub(crate) fn is_unc_or_dos_path(&self) -> bool {
        self.has(fl::UNC_PATH | fl::DOS_PATH)
    }

    fn iri_parsing(&self) -> bool {
        self.syntax.as_ref().is_none_or(|s| s.in_fact(sf::ALLOW_IRI_PARSING))
    }

    /// `SecuredPathIndex`.
    pub(crate) fn secured_path_index(&self) -> usize {
        if self.is_dos_path() { if matches!(self.string[self.offsets.path], '/' | '\\') { 3 } else { 2 } } else { 0 }
    }

    /// `TryCreateThis`.
    pub(crate) fn create(uri: &str, kind: UriKind, disable_canonicalization: bool) -> Result<Parsed, ParsingError> {
        let chars: Vec<char> = escape::to_chars(uri);
        let mut flags = 0;
        if disable_canonicalization {
            flags |= fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION;
        }
        let scheme = parse_scheme(&chars, &mut flags);
        let iri = scheme.as_ref().map_or(true, |(_, s)| s.in_fact(sf::ALLOW_IRI_PARSING));
        let has_unicode = iri && check_for_unicode_or_escaped_unreserved(&chars);
        if has_unicode {
            flags |= fl::HAS_UNICODE;
        }
        let relative = |chars: Vec<char>, flags: u64| {
            let string = if has_unicode {
                let mut s = String::with_capacity(chars.len() + 8);
                escape::escape_unescape_iri(&chars, &mut s, false);
                escape::to_chars(&s)
            } else {
                chars
            };
            Ok(Parsed {
                original: uri.to_owned(),
                string,
                flags: flags & fl::HAS_UNICODE,
                syntax: None,
                offsets: Offsets::default(),
                host: String::new(),
                scope_id: None,
            })
        };
        let (idx, syntax) = match scheme {
            Ok(v) => v,
            Err(e) if kind != UriKind::Absolute && e < ParsingError::LastErrorOkayForRelativeUris => {
                return relative(chars, flags);
            }
            Err(e) => return Err(e),
        };
        if flags & fl::IMPLICIT_FILE != 0 {
            if kind == UriKind::Relative {
                return relative(chars, flags);
            }
            if flags & fl::DOS_PATH == 0
                && kind == UriKind::RelativeOrAbsolute
                && ((chars.len() >= 2 && (chars[0] != '\\' || chars[1] != '\\'))
                    || (!cfg!(windows) && flags & fl::UNIX_PATH != 0))
            {
                return relative(chars, flags);
            }
        }
        let mut p = Parsed {
            original: uri.to_owned(),
            string: chars,
            flags,
            syntax: Some(syntax),
            offsets: Offsets::default(),
            host: String::new(),
            scope_id: None,
        };
        let idx = match p.parse_minimal(idx) {
            Ok(idx) => idx,
            Err(e) if kind != UriKind::Absolute && e < ParsingError::LastErrorOkayForRelativeUris => {
                let chars = escape::to_chars(&p.original);
                return relative(chars, p.flags);
            }
            Err(e) => return Err(e),
        };
        if kind == UriKind::Relative {
            return Err(ParsingError::CannotCreateRelative);
        }
        p.create_uri_info(idx);
        p.parse_remaining();
        p.create_host_string();
        Ok(p)
    }

    /// `PrivateParseMinimal`: finds the authority and host; returns the
    /// index where the host (and port) end.
    fn parse_minimal(&mut self, idx: usize) -> Result<usize, ParsingError> {
        if self.has(fl::HAS_UNICODE) {
            // The Unicode path rewrites `string` while reading the input.
            let original = self.string.clone();
            return self.parse_minimal_in(&original, idx);
        }
        // Otherwise `string` is only read: lend it out instead of copying.
        let original = std::mem::take(&mut self.string);
        let result = self.parse_minimal_in(&original, idx);
        debug_assert!(self.string.is_empty());
        self.string = original;
        result
    }

    fn parse_minimal_in(&mut self, original: &[char], mut idx: usize) -> Result<usize, ParsingError> {
        let mut len = original.len();
        while len > 0 && is_lws(original[len - 1]) {
            len -= 1;
        }
        let s = &original[..len];
        let has_unicode = self.has(fl::HAS_UNICODE);
        if !cfg!(windows) && self.has(fl::UNIX_PATH) {
            self.flags |= fl::BASIC_HOST_TYPE;
            if has_unicode {
                self.string.truncate(idx);
            }
            return Ok(idx);
        }
        let syntax = self.syntax().clone();
        if syntax.is_all_set(sf::ALLOW_EMPTY_HOST | sf::ALLOW_DOS_PATH)
            && self.not_any(fl::IMPLICIT_FILE)
            && idx + 1 < s.len()
        {
            let mut i = idx;
            while i < s.len() && matches!(s[i], '\\' | '/') {
                i += 1;
            }
            if syntax.in_fact(sf::FILE_LIKE_URI) || i - idx <= 3 {
                if i - idx >= 2 {
                    self.flags |= fl::AUTHORITY_FOUND;
                }
                if i + 1 < s.len() && matches!(s[i + 1], ':' | '|') && s[i].is_ascii_alphabetic() {
                    if i + 2 >= s.len() || !matches!(s[i + 2], '\\' | '/') {
                        if syntax.in_fact(sf::FILE_LIKE_URI) {
                            return Err(ParsingError::MustRootedPath);
                        }
                    } else {
                        self.flags |= fl::DOS_PATH;
                        if syntax.in_fact(sf::MUST_HAVE_AUTHORITY) {
                            self.flags |= fl::AUTHORITY_FOUND;
                        }
                        idx = if i != idx && i - idx != 2 { i - 1 } else { i };
                    }
                } else if syntax.in_fact(sf::FILE_LIKE_URI)
                    && i - idx >= 2
                    && i - idx != 3
                    && i < s.len()
                    && !matches!(s[i], '?' | '#')
                {
                    self.flags |= fl::UNC_PATH;
                    idx = i;
                } else if !cfg!(windows) && syntax.in_fact(sf::FILE_LIKE_URI) && s[i - 1] == '/' && i - idx == 3 {
                    self.syntax = Some(Syntax::unix_file());
                    self.flags |= fl::UNIX_PATH | fl::AUTHORITY_FOUND;
                    idx += 2;
                }
            }
        }
        if self.has(fl::UNC_PATH | fl::DOS_PATH | fl::UNIX_PATH) {
            // Handled below.
        } else if idx + 1 < s.len() {
            let (first, second) = (s[idx], s[idx + 1]);
            if syntax.in_fact(sf::MUST_HAVE_AUTHORITY) {
                if matches!(first, '/' | '\\') && matches!(second, '/' | '\\') {
                    self.flags |= fl::AUTHORITY_FOUND;
                    idx += 2;
                } else {
                    return Err(ParsingError::BadAuthority);
                }
            } else if syntax.in_fact(sf::OPTIONAL_AUTHORITY)
                && (self.has(fl::AUTHORITY_FOUND) || (first == '/' && second == '/'))
            {
                self.flags |= fl::AUTHORITY_FOUND;
                idx += 2;
            } else if syntax.not_any(sf::MAIL_TO_LIKE_URI) {
                if has_unicode {
                    self.string.truncate(idx);
                }
                self.flags |= fl::UNKNOWN_HOST_TYPE;
                return Ok(idx);
            }
        } else if syntax.in_fact(sf::MUST_HAVE_AUTHORITY) {
            return Err(ParsingError::BadAuthority);
        } else if syntax.not_any(sf::MAIL_TO_LIKE_URI) {
            if has_unicode {
                self.string.truncate(idx);
            }
            self.flags |= fl::UNKNOWN_HOST_TYPE;
            return Ok(idx);
        }
        if self.has(fl::DOS_PATH) {
            self.flags |= if self.has(fl::AUTHORITY_FOUND) { fl::BASIC_HOST_TYPE } else { fl::UNKNOWN_HOST_TYPE };
            return Ok(idx);
        }
        let syntax_flags = self.syntax().flags;
        let mut new_host = None;
        let end = self.check_authority(s, idx, syntax_flags, &mut new_host)?;
        if end < s.len() {
            let terminator = s[end];
            if terminator == '\\' && self.not_any(fl::IMPLICIT_FILE) && self.syntax().not_any(sf::ALLOW_DOS_PATH) {
                return Err(ParsingError::BadAuthorityTerminator);
            } else if !cfg!(windows)
                && terminator == '/'
                && self.not_any(fl::IMPLICIT_FILE)
                && self.has(fl::UNC_PATH)
                && *self.syntax() == Syntax::file()
            {
                self.syntax = Some(Syntax::unix_file());
            }
        }
        if let Some(new_host) = new_host {
            self.string = new_host;
        }
        Ok(end)
    }

    /// `CheckAuthorityHelper`: validates the user info, host and port that
    /// start at `start`; returns where they end. For input with Unicode,
    /// `new_host` receives the normalized string up to that point.
    fn check_authority(
        &mut self,
        s: &[char],
        start: usize,
        syntax_flags: u32,
        new_host: &mut Option<Vec<char>>,
    ) -> Result<usize, ParsingError> {
        let has_unicode = self.has(fl::HAS_UNICODE);
        let not_implicit_file = self.not_any(fl::IMPLICIT_FILE);
        if has_unicode {
            let mut h = Vec::with_capacity(self.original.len());
            h.extend(self.original.chars().take(start));
            *new_host = Some(h);
        }
        let push = |new_host: &mut Option<Vec<char>>, part: &[char]| {
            if let Some(h) = new_host {
                h.extend_from_slice(part);
            }
        };
        if start >= s.len()
            || matches!(s[start], '/' | '#' | '?')
            || (s[start] == '\\' && syntax_flags & sf::FILE_LIKE_URI != 0)
        {
            if syntax_flags & sf::ALLOW_EMPTY_HOST != 0 {
                self.flags &= !fl::UNC_PATH;
                if self.has(fl::IMPLICIT_FILE) {
                    return Err(ParsingError::BadHostName);
                }
                self.flags |= fl::BASIC_HOST_TYPE;
                return Ok(start);
            }
            return Err(ParsingError::BadHostName);
        }
        let mut i = start;
        let mut ch = s[start];
        if syntax_flags & sf::MAY_HAVE_USER_INFO != 0 {
            let slice = &s[i..];
            if let Some(len) = slice.iter().position(|c| matches!(c, '@' | '?' | '#' | '\\' | '/')) {
                if slice[len] == '@' && len + 1 < slice.len() {
                    let user_len = len + 1;
                    ch = slice[user_len];
                    i += user_len;
                    self.flags |= fl::HAS_USER_INFO;
                    if let Some(h) = new_host {
                        let mut out = String::new();
                        escape::escape_unescape_iri(&slice[..user_len], &mut out, false);
                        h.extend(out.chars());
                    }
                }
            }
        }
        let rest = &s[i..];
        let mut host_length = 0;
        if ch == '[' && syntax_flags & sf::ALLOW_IPV6_HOST != 0 && ipv6::is_valid(rest).is_some() {
            host_length = ipv6::is_valid(rest).unwrap_or(0);
            let delimiter = i + host_length;
            if delimiter < s.len()
                && !matches!(s[delimiter], '/' | '\\')
                && (self.is_implicit_file() || !matches!(s[delimiter], ':' | '?' | '#'))
            {
                return Err(ParsingError::BadHostName);
            }
            self.flags |= fl::IPV6_HOST_TYPE;
            push(new_host, &rest[..host_length]);
        } else if let Some(len) = (ch.is_ascii_digit() && syntax_flags & sf::ALLOW_IPV4_HOST != 0)
            .then(|| ipv4::is_valid(rest, false, not_implicit_file, syntax_flags & sf::V1_UNKNOWN_URI != 0))
            .flatten()
        {
            host_length = len;
            self.flags |= fl::IPV4_HOST_TYPE;
            push(new_host, &rest[..host_length]);
        } else if let Some(len) = (syntax_flags & (sf::ALLOW_DNS_HOST | sf::ALLOW_IRI_PARSING) == sf::ALLOW_DNS_HOST)
            .then(|| dns::is_valid(rest, false, not_implicit_file))
            .flatten()
        {
            host_length = len;
            self.flags |= fl::DNS_HOST_TYPE;
            if !rest[..len].iter().any(char::is_ascii_uppercase) {
                self.flags |= fl::CANONICAL_DNS_HOST;
            }
        } else if let Some(len) = (syntax_flags & sf::ALLOW_DNS_HOST != 0
            && (has_unicode || syntax_flags & sf::ALLOW_IDN != 0))
            .then(|| dns::is_valid(rest, true, not_implicit_file))
            .flatten()
        {
            host_length = len;
            self.flags |= fl::DNS_HOST_TYPE;
            if let Some(h) = new_host {
                let host = &rest[..len];
                if host.iter().any(|&c| escape::is_bidi_control(c)) {
                    let stripped: Vec<char> = host.iter().copied().filter(|&c| !escape::is_bidi_control(c)).collect();
                    push_normalized_c(h, &stripped);
                } else {
                    push_normalized_c(h, host);
                }
            }
        } else if syntax_flags & sf::ALLOW_UNC_HOST != 0 {
            if let Some(len) = unc::is_valid(rest, not_implicit_file) {
                if len <= unc::MAXIMUM_INTERNET_NAME_LENGTH {
                    host_length = len;
                    self.flags |= fl::UNC_HOST_TYPE;
                    push(new_host, &rest[..len]);
                }
            }
        }
        let mut end_of_host = i + host_length;
        let delimiter = s.get(end_of_host).copied().unwrap_or('\0');
        if delimiter == '\\' && self.host_type() != fl::HOST_NOT_PARSED && syntax_flags & sf::FILE_LIKE_URI == 0 {
            if syntax_flags & sf::V1_UNKNOWN_URI != 0 {
                return Err(ParsingError::BadHostName);
            }
            self.flags &= !fl::HOST_TYPE_MASK;
        } else if delimiter == ':' && host_length != 0 {
            if syntax_flags & sf::MAY_HAVE_PORT != 0 {
                let mut port: u32 = 0;
                let start_port = end_of_host;
                i = end_of_host + 1;
                while i < s.len() {
                    let c = s[i];
                    if let Some(d) = c.to_digit(10) {
                        port = port * 10 + d;
                        if port > 0xFFFF {
                            break;
                        }
                    } else if matches!(c, '/' | '?' | '#') {
                        break;
                    } else if syntax_flags & (sf::ALLOW_ANY_OTHER_HOST | sf::V1_UNKNOWN_URI) == sf::ALLOW_ANY_OTHER_HOST
                    {
                        self.flags &= !fl::HOST_TYPE_MASK;
                        break;
                    } else {
                        return Err(ParsingError::BadPort);
                    }
                    i += 1;
                }
                if port > 0xFFFF {
                    if syntax_flags & sf::ALLOW_ANY_OTHER_HOST != 0 {
                        self.flags &= !fl::HOST_TYPE_MASK;
                    } else {
                        return Err(ParsingError::BadPort);
                    }
                }
                push(new_host, &s[start_port..i]);
            } else {
                self.flags &= !fl::HOST_TYPE_MASK;
            }
        }
        if self.host_type() == fl::HOST_NOT_PARSED {
            self.flags &= !fl::HAS_USER_INFO;
            if syntax_flags & sf::ALLOW_ANY_OTHER_HOST != 0 {
                self.flags |= fl::BASIC_HOST_TYPE;
                end_of_host = s[i..].iter().position(|c| matches!(c, '/' | '?' | '#')).map_or(s.len(), |p| i + p);
                if let Some(h) = new_host {
                    push_normalized_c(h, &s[i..end_of_host]);
                }
            } else if syntax_flags & sf::V1_UNKNOWN_URI != 0 {
                let mut dot_found = false;
                end_of_host = i;
                while end_of_host < s.len() {
                    if dot_found && matches!(s[end_of_host], '/' | '?' | '#') {
                        break;
                    }
                    if end_of_host < i + 2 && s[end_of_host] == '.' {
                        dot_found = true;
                    } else {
                        return Err(ParsingError::BadHostName);
                    }
                    end_of_host += 1;
                }
                self.flags |= fl::BASIC_HOST_TYPE;
                if let Some(h) = new_host {
                    push_normalized_c(h, &s[i..end_of_host]);
                }
            } else if syntax_flags & (sf::MUST_HAVE_AUTHORITY | sf::MAIL_TO_LIKE_URI) != 0 {
                return Err(ParsingError::BadHostName);
            }
        }
        Ok(end_of_host)
    }

    /// `CreateUriInfo`: the scheme, user, host, port and path offsets.
    fn create_uri_info(&mut self, end_of_host: usize) {
        // Without Unicode, `string` still is the original's characters:
        // borrow them instead of decoding the original again.
        let has_unicode = self.has(fl::HAS_UNICODE);
        let original: Vec<char> =
            if has_unicode { escape::to_chars(&self.original) } else { std::mem::take(&mut self.string) };
        let s = &original;
        let mut info = Offsets { end: s.len(), ..Offsets::default() };
        let mut idx = 0;
        while is_lws(s[idx]) {
            idx += 1;
            info.scheme += 1;
        }
        let mut not_canonical_scheme = false;
        let syntax = self.syntax().clone();
        if self.has(fl::IMPLICIT_FILE) {
            if self.has(fl::UNC_PATH) {
                idx += 2;
                while idx < end_of_host && matches!(s[idx], '/' | '\\') {
                    idx += 1;
                }
            }
        } else {
            idx += syntax.scheme_name().len() + 1;
            if self.has(fl::AUTHORITY_FOUND) {
                if matches!(s.get(idx), Some('/' | '\\')) && matches!(s.get(idx + 1), Some('/' | '\\')) {
                    if s[idx] == '\\' || s[idx + 1] == '\\' {
                        not_canonical_scheme = true;
                    }
                    idx += 2;
                }
                if self.has(fl::UNC_PATH | fl::DOS_PATH) {
                    while idx < end_of_host && matches!(s[idx], '/' | '\\') {
                        not_canonical_scheme = true;
                        idx += 1;
                    }
                }
            }
        }
        if syntax.default_port != crate::syntax::NO_DEFAULT_PORT {
            info.port_value = syntax.default_port as u16;
        }
        info.user = idx;
        if self.has(fl::HAS_USER_INFO) {
            idx = index_of(if has_unicode { &self.string } else { s }, '@').map_or(0, |p| p + 1);
        }
        info.host = idx;
        idx = end_of_host;
        if not_canonical_scheme {
            self.flags |= fl::SCHEME_NOT_CANONICAL;
        }
        if self.host_type() != fl::UNKNOWN_HOST_TYPE && self.not_any(fl::DOS_PATH) && s.get(idx) == Some(&':') {
            let mut not_empty = false;
            let mut port: u32 = 0;
            idx += 1;
            if let Some(d) = s.get(idx).and_then(|c| c.to_digit(10)) {
                not_empty = true;
                port = d;
                if port == 0 {
                    self.flags |= fl::PORT_NOT_CANONICAL | fl::E_PORT_NOT_CANONICAL;
                }
                idx += 1;
                while let Some(d) = s.get(idx).and_then(|c| c.to_digit(10)) {
                    port = port * 10 + d;
                    idx += 1;
                }
            }
            if not_empty && syntax.default_port != port as i32 {
                info.port_value = port as u16;
                self.flags |= fl::NOT_DEFAULT_PORT;
            } else {
                self.flags |= fl::PORT_NOT_CANONICAL | fl::E_PORT_NOT_CANONICAL;
            }
        }
        info.path = idx;
        self.offsets = info;
        if !has_unicode {
            self.string = original;
        }
    }

    /// `ParseRemaining_RecreateNormalizedString`: IRI-normalizes the path,
    /// query and fragment of input that had Unicode.
    fn recreate_normalized_string(&mut self) {
        let original: Vec<char> = escape::to_chars(&self.original);
        let syntax = self.syntax().clone();
        let mut out = String::with_capacity(original.len() + 8);
        if self.has(fl::DOS_PATH | fl::UNIX_PATH) {
            if self.not_any(fl::IMPLICIT_FILE) {
                out.push_str(syntax.scheme_name());
                out.push_str(if self.has(fl::AUTHORITY_FOUND) { "://" } else { ":" });
            }
            self.offsets.scheme = 0;
            self.offsets.user = out.chars().count();
            self.offsets.host = self.offsets.user;
        } else {
            out.extend(&self.string);
        }
        let mut rest = &original[self.offsets.path.min(original.len())..];
        self.offsets.path = out.chars().count();
        if self.has(fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION) {
            out.extend(rest);
            self.string = escape::to_chars(&out);
            return;
        }
        while rest.last().is_some_and(|&c| is_lws(c)) {
            rest = &rest[..rest.len() - 1];
        }
        let path_end = if self.has(fl::IMPLICIT_FILE) || syntax.not_any(sf::MAY_HAVE_QUERY) {
            None
        } else {
            rest.iter().position(|c| matches!(c, '?' | '#'))
        };
        match path_end {
            Some(p) if rest[p] == '?' => {
                escape::escape_unescape_iri(&rest[..p], &mut out, false);
                let rest = &rest[p..];
                let fragment =
                    if syntax.not_any(sf::MAY_HAVE_FRAGMENT) { None } else { rest.iter().position(|&c| c == '#') };
                match fragment {
                    None => escape::escape_unescape_iri(rest, &mut out, true),
                    Some(f) => {
                        escape::escape_unescape_iri(&rest[..f], &mut out, true);
                        escape::escape_unescape_iri(&rest[f..], &mut out, false);
                    }
                }
            }
            _ => escape::escape_unescape_iri(rest, &mut out, false),
        }
        self.string = escape::to_chars(&out);
    }

    /// `CheckCanonical`: classifies the characters of a component up to
    /// `delim`.
    fn check_canonical(&self, span: &[char], delim: char) -> (u8, usize) {
        let mut res = 0u8;
        let mut needs_escaping = false;
        let mut found_escaping = false;
        let iri = self.iri_parsing();
        let syntax = self.syntax.as_ref();
        let may_have = |f: u32| syntax.is_some_and(|s| s.in_fact(f));
        let mut i = 0;
        while i < span.len() {
            let c = span[i];
            if c.is_ascii_alphanumeric() {
            } else if c <= '\u{1F}' || ('\u{7F}'..='\u{9F}').contains(&c) {
                needs_escaping = true;
                found_escaping = true;
                res |= check::RESERVED_FOUND;
            } else if c > '~' {
                if iri {
                    res |= check::FOUND_NON_ASCII;
                    if !escape::check_iri_unicode_range(c as u32, true) {
                        res |= check::NOT_IRI_CANONICAL;
                    }
                }
                needs_escaping = true;
            } else if c == delim || (delim == '?' && c == '#' && may_have(sf::MAY_HAVE_FRAGMENT)) {
                break;
            } else if c == '?' {
                if self.is_implicit_file() || (syntax.is_some() && !may_have(sf::MAY_HAVE_QUERY) && delim != EOL) {
                    res |= check::RESERVED_FOUND;
                    found_escaping = true;
                    needs_escaping = true;
                }
            } else if c == '#' {
                needs_escaping = true;
                if self.is_implicit_file() || (syntax.is_some() && !may_have(sf::MAY_HAVE_FRAGMENT)) {
                    res |= check::RESERVED_FOUND;
                    found_escaping = true;
                }
            } else if c == '/' || c == '\\' {
                if c == '\\' {
                    res |= check::BACKSLASH_IN_PATH;
                }
                if matches!(span.get(i + 1), Some('/' | '\\')) {
                    res |= check::DOT_SLASH_ATTN;
                }
            } else if c == '.' {
                if i + 1 >= span.len() || matches!(span[i + 1], '.' | '/' | '\\' | '?' | '#') {
                    res |= check::DOT_SLASH_ATTN;
                }
            } else if (c <= '"' && c != '!') || ('['..='^').contains(&c) || c == '>' || c == '<' || c == '`' {
                needs_escaping = true;
                if self.has(fl::HAS_UNICODE) {
                    res |= check::NOT_IRI_CANONICAL;
                }
            } else if ('{'..='}').contains(&c) {
                needs_escaping = true;
            } else if c == '%' {
                found_escaping = true;
                if i + 2 < span.len() {
                    if let Some(d) = escape::decode_hex(span[i + 1], span[i + 2]) {
                        if matches!(d, '.' | '/' | '\\') {
                            res |= check::DOT_SLASH_ESCAPED;
                        }
                        i += 3;
                        continue;
                    }
                }
                needs_escaping = true;
            }
            i += 1;
        }
        if !needs_escaping {
            res |= check::ESCAPED_CANONICAL;
        }
        if !found_escaping {
            res |= check::DISPLAY_CANONICAL;
        }
        (res, i)
    }

    /// `ParseRemaining`: finds the query and fragment and works out which
    /// components need escaping, unescaping or compressing.
    fn parse_remaining(&mut self) {
        if self.has(fl::HAS_UNICODE) {
            self.recreate_normalized_string();
        }
        // Only read below: lend `string` out instead of copying it.
        let s = std::mem::take(&mut self.string);
        self.parse_remaining_in(&s);
        debug_assert!(self.string.is_empty());
        self.string = s;
    }

    fn parse_remaining_in(&mut self, s: &[char]) {
        let mut length = s.len();
        while length > 0 && is_lws(s[length - 1]) {
            length -= 1;
        }
        let syntax = self.syntax().clone();
        let mut cf = self.flags;
        if cf & fl::IMPLICIT_FILE != 0 {
            cf |= fl::SCHEME_NOT_CANONICAL;
        } else {
            let start = self.offsets.scheme;
            let scheme_len = syntax.scheme_name().len();
            if s[start..start + scheme_len].iter().any(char::is_ascii_uppercase) {
                cf |= fl::SCHEME_NOT_CANONICAL;
            }
            if cf & fl::AUTHORITY_FOUND != 0 && !s[start + scheme_len..].starts_with(&[':', '/', '/']) {
                cf |= fl::SCHEME_NOT_CANONICAL;
            }
        }
        let iri = syntax.in_fact(sf::ALLOW_IRI_PARSING);
        if cf & fl::HAS_USER_INFO != 0 {
            let (result, _) = self.check_canonical(&s[self.offsets.user..self.offsets.host], '@');
            if result & check::DISPLAY_CANONICAL == 0 {
                cf |= fl::USER_NOT_CANONICAL;
            }
            if result & (check::ESCAPED_CANONICAL | check::BACKSLASH_IN_PATH) != check::ESCAPED_CANONICAL {
                cf |= fl::E_USER_NOT_CANONICAL;
            }
            if iri
                && result
                    & (check::DISPLAY_CANONICAL
                        | check::ESCAPED_CANONICAL
                        | check::BACKSLASH_IN_PATH
                        | check::FOUND_NON_ASCII
                        | check::NOT_IRI_CANONICAL)
                    == (check::DISPLAY_CANONICAL | check::FOUND_NON_ASCII)
            {
                cf |= fl::USER_IRI_CANONICAL;
            }
        }
        if cf & fl::DISABLE_PATH_AND_QUERY_CANONICALIZATION != 0 {
            let query_start = if cf & fl::IMPLICIT_FILE != 0 || syntax.not_any(sf::MAY_HAVE_QUERY) {
                s.len()
            } else {
                index_of(s, '?').unwrap_or(s.len())
            };
            self.offsets.query = query_start;
            self.offsets.fragment = s.len();
            self.offsets.end = s.len();
            self.flags = cf;
            return;
        }
        let mut idx = self.offsets.path;
        {
            let delim = if cf & fl::IMPLICIT_FILE != 0 || syntax.not_any(sf::MAY_HAVE_QUERY | sf::MAY_HAVE_FRAGMENT) {
                DUMMY
            } else if syntax.in_fact(sf::MAY_HAVE_QUERY) {
                '?'
            } else {
                '#'
            };
            self.flags = cf;
            let (mut result, checked) = self.check_canonical(&s[idx..length], delim);
            idx += checked;
            if cf & fl::AUTHORITY_FOUND != 0
                && syntax.in_fact(sf::PATH_IS_ROOTED)
                && (self.offsets.path == length || !matches!(s[self.offsets.path], '/' | '\\'))
            {
                cf |= fl::FIRST_SLASH_ABSENT;
            }
            let mut non_canonical = false;
            if cf & fl::DOS_PATH != 0
                || (cf & fl::AUTHORITY_FOUND != 0
                    && (syntax.in_fact(sf::COMPRESS_PATH | sf::CONVERT_PATH_SLASHES)
                        || syntax.in_fact(sf::UNESCAPE_DOTS_AND_SLASHES)))
            {
                if result & check::DOT_SLASH_ESCAPED != 0 && syntax.in_fact(sf::UNESCAPE_DOTS_AND_SLASHES) {
                    cf |= fl::E_PATH_NOT_CANONICAL | fl::PATH_NOT_CANONICAL;
                    non_canonical = true;
                }
                if syntax.in_fact(sf::CONVERT_PATH_SLASHES) && result & check::BACKSLASH_IN_PATH != 0 {
                    cf |= fl::E_PATH_NOT_CANONICAL | fl::PATH_NOT_CANONICAL;
                    non_canonical = true;
                }
                if syntax.in_fact(sf::COMPRESS_PATH)
                    && (cf & fl::E_PATH_NOT_CANONICAL != 0 || result & check::DOT_SLASH_ATTN != 0)
                {
                    cf |= fl::SHOULD_BE_COMPRESSED;
                }
                if result & check::BACKSLASH_IN_PATH != 0 {
                    cf |= fl::BACKSLASH_IN_PATH;
                }
            } else if result & check::BACKSLASH_IN_PATH != 0 {
                cf |= fl::E_PATH_NOT_CANONICAL;
                non_canonical = true;
            }
            if result & check::DISPLAY_CANONICAL == 0
                && (cf & fl::IMPLICIT_FILE == 0 || result & check::RESERVED_FOUND != 0)
            {
                cf |= fl::PATH_NOT_CANONICAL;
                non_canonical = true;
            }
            if cf & fl::IMPLICIT_FILE != 0 && result & (check::RESERVED_FOUND | check::ESCAPED_CANONICAL) != 0 {
                result &= !check::ESCAPED_CANONICAL;
            }
            if result & check::ESCAPED_CANONICAL == 0 {
                cf |= fl::E_PATH_NOT_CANONICAL;
            }
            if iri
                && !non_canonical
                && result
                    & (check::DISPLAY_CANONICAL
                        | check::ESCAPED_CANONICAL
                        | check::FOUND_NON_ASCII
                        | check::NOT_IRI_CANONICAL)
                    == (check::DISPLAY_CANONICAL | check::FOUND_NON_ASCII)
            {
                cf |= fl::PATH_IRI_CANONICAL;
            }
        }
        self.offsets.query = idx;
        let component = |p: &Self, idx: &mut usize, delim: char, not: u64, e_not: u64, iri_flag: u64, cf: &mut u64| {
            *idx += 1;
            let (result, checked) = p.check_canonical(&s[*idx..length], delim);
            *idx += checked;
            if result & check::DISPLAY_CANONICAL == 0 {
                *cf |= not;
            }
            if result & (check::ESCAPED_CANONICAL | check::BACKSLASH_IN_PATH) != check::ESCAPED_CANONICAL {
                *cf |= e_not;
            }
            if iri
                && result
                    & (check::DISPLAY_CANONICAL
                        | check::ESCAPED_CANONICAL
                        | check::BACKSLASH_IN_PATH
                        | check::FOUND_NON_ASCII
                        | check::NOT_IRI_CANONICAL)
                    == (check::DISPLAY_CANONICAL | check::FOUND_NON_ASCII)
            {
                *cf |= iri_flag;
            }
        };
        if s.get(idx) == Some(&'?') {
            let delim = if syntax.in_fact(sf::MAY_HAVE_FRAGMENT) { '#' } else { EOL };
            component(
                self,
                &mut idx,
                delim,
                fl::QUERY_NOT_CANONICAL,
                fl::E_QUERY_NOT_CANONICAL,
                fl::QUERY_IRI_CANONICAL,
                &mut cf,
            );
        }
        self.offsets.fragment = idx;
        if s.get(idx) == Some(&'#') {
            component(
                self,
                &mut idx,
                EOL,
                fl::FRAGMENT_NOT_CANONICAL,
                fl::E_FRAGMENT_NOT_CANONICAL,
                fl::FRAGMENT_IRI_CANONICAL,
                &mut cf,
            );
        }
        self.offsets.end = idx;
        self.flags = cf;
    }

    /// `CreateHostString`.
    fn create_host_string(&mut self) {
        let s = &self.string;
        let (start, end) = (self.offsets.host, self.offsets.path.min(s.len()).max(self.offsets.host));
        let span = &s[start..end];
        let mut loopback = false;
        let mut host = match self.host_type() {
            fl::DNS_HOST_TYPE | fl::UNC_HOST_TYPE => {
                // Cut the port off: the last ':' is never followed by letters.
                let span = match span.iter().rposition(|&c| c == ':') {
                    Some(p) => &span[..p],
                    None => span,
                };
                let text: String = span.iter().collect();
                if text.eq_ignore_ascii_case("localhost") || text.eq_ignore_ascii_case("loopback") {
                    loopback = true;
                    "localhost".to_owned()
                } else if span.iter().any(char::is_ascii_uppercase) {
                    // `ToLowerInvariant`, character by character.
                    text.chars().map(simple_lower).collect()
                } else {
                    let (h, l) = dns::parse_canonical_name(&text);
                    loopback = l;
                    h
                }
            }
            fl::IPV6_HOST_TYPE => {
                let (h, l, scope) = ipv6::parse_canonical_name(&s[start..]);
                loopback = l;
                self.scope_id = scope;
                h
            }
            fl::IPV4_HOST_TYPE => {
                let (h, l) = ipv4::parse_canonical_name(span);
                loopback = l;
                h
            }
            fl::BASIC_HOST_TYPE => {
                let h: String = if self.is_dos_path() { String::new() } else { span.iter().collect() };
                loopback = h.is_empty();
                h
            }
            _ => String::new(),
        };
        if loopback {
            self.flags |= fl::LOOPBACK_HOST;
        }
        if !host.is_empty() {
            if self.host_type() == fl::BASIC_HOST_TYPE {
                let chars: Vec<char> = escape::to_chars(&host);
                let (mut result, _) = self.check_canonical(&chars, DUMMY);
                if result & check::DISPLAY_CANONICAL == 0
                    && (self.not_any(fl::IMPLICIT_FILE) || result & check::RESERVED_FOUND != 0)
                {
                    self.flags |= fl::HOST_NOT_CANONICAL;
                }
                if self.is_implicit_file() && result & (check::RESERVED_FOUND | check::ESCAPED_CANONICAL) != 0 {
                    result &= !check::ESCAPED_CANONICAL;
                }
                if result & (check::ESCAPED_CANONICAL | check::BACKSLASH_IN_PATH) != check::ESCAPED_CANONICAL {
                    self.flags |= fl::E_HOST_NOT_CANONICAL;
                    let mut escaped = String::new();
                    escape::escape_string(
                        &chars,
                        &mut escaped,
                        !self.is_implicit_file(),
                        escape::is_unreserved_reserved_except_question_hash,
                    );
                    host = escaped;
                }
            } else if self.not_any(fl::CANONICAL_DNS_HOST) {
                if self.scope_id.is_some() {
                    self.flags |= fl::HOST_NOT_CANONICAL | fl::E_HOST_NOT_CANONICAL;
                } else {
                    let differs = host
                        .chars()
                        .enumerate()
                        .any(|(i, c)| start + i >= self.offsets.end.max(end) || self.string.get(start + i) != Some(&c));
                    if differs {
                        self.flags |= fl::HOST_NOT_CANONICAL | fl::E_HOST_NOT_CANONICAL;
                    }
                }
            }
        }
        self.host = host;
    }

    /// `GetCanonicalPath`: appends the path in `format`.
    fn canonical_path(&self, dest: &mut String, format: Format) {
        if self.has(fl::FIRST_SLASH_ABSENT) {
            dest.push('/');
        }
        if self.offsets.path == self.offsets.query {
            return;
        }
        let syntax = self.syntax();
        let raw = &self.string[self.offsets.path..self.offsets.query];
        let dos_idx = self.secured_path_index();
        let mut buf: Vec<char> = Vec::with_capacity(raw.len() + 8);
        let unescape_dots = |buf: &mut Vec<char>| {
            if syntax.in_fact(sf::UNESCAPE_DOTS_AND_SLASHES)
                && self.has(fl::PATH_NOT_CANONICAL)
                && !self.is_implicit_file()
            {
                unescape_path_slashes_and_dots(buf, syntax.in_fact(sf::CONVERT_PATH_SLASHES));
            }
        };
        let escape_path = |buf: &mut Vec<char>, check_existing: bool, no_escape: fn(char) -> bool| {
            let mut s = String::new();
            escape::escape_string(buf, &mut s, check_existing, no_escape);
            *buf = escape::to_chars(&s);
        };
        if format == Format::UriEscaped {
            if self.has(fl::SHOULD_BE_COMPRESSED) {
                buf.extend_from_slice(raw);
                unescape_dots(&mut buf);
            } else if self.has(fl::E_PATH_NOT_CANONICAL) {
                buf.extend_from_slice(raw);
                if dos_idx != 0 && buf[dos_idx - 1] == '|' {
                    buf[dos_idx - 1] = ':';
                }
                escape_path(&mut buf, !self.is_implicit_file(), escape::is_unreserved_reserved_except_question_hash);
            } else {
                buf.extend_from_slice(raw);
            }
            if !cfg!(windows)
                && self.has(fl::BACKSLASH_IN_PATH)
                && syntax.not_any(sf::CONVERT_PATH_SLASHES)
                && syntax.in_fact(sf::FILE_LIKE_URI)
                && !self.is_implicit_file()
            {
                escape_path(&mut buf, true, escape::is_unreserved_reserved);
            }
        } else {
            buf.extend_from_slice(raw);
            if self.has(fl::SHOULD_BE_COMPRESSED) {
                unescape_dots(&mut buf);
            }
        }
        if dos_idx != 0 && buf.get(dos_idx - 1) == Some(&'|') {
            buf[dos_idx - 1] = ':';
        }
        if self.has(fl::SHOULD_BE_COMPRESSED) && buf.len() > dos_idx {
            escape::compress(
                &mut buf,
                dos_idx,
                syntax.in_fact(sf::CONVERT_PATH_SLASHES),
                syntax.in_fact(sf::CANONICALIZE_AS_FILE_PATH),
            );
            if buf.first() == Some(&'\\') {
                buf[0] = '/';
            }
            if format == Format::UriEscaped && self.has(fl::E_PATH_NOT_CANONICAL) {
                escape_path(&mut buf, !self.is_implicit_file(), escape::is_unreserved_reserved_except_question_hash);
            }
        }
        if format != Format::UriEscaped && self.has(fl::PATH_NOT_CANONICAL) {
            if format == Format::Unescaped {
                if !self.is_implicit_file() {
                    escape::unescape(&buf, dest);
                    return;
                }
            } else {
                let mut mode = UnescapeMode::ESCAPE_UNESCAPE;
                if self.is_implicit_file() {
                    mode = mode.without(UnescapeMode::UNESCAPE);
                }
                if format == Format::V1ToString {
                    mode = mode.with(UnescapeMode::V1_TO_STRING);
                }
                if !mode.is_none() {
                    escape::unescape_string(&buf, dest, ['?', '#', DUMMY], mode, self.iri_parsing(), false);
                    return;
                }
            }
        }
        dest.extend(buf);
    }

    /// `RecreateParts`: builds `parts` in `format`.
    pub(crate) fn recreate_parts(&self, parts: UriComponents, format: Format) -> String {
        let nc = self.non_canonical(parts, format);
        let syntax = self.syntax();
        let s = &self.string;
        let mut dest = String::with_capacity(s.len() + 8);
        let bits = parts.bits();
        if bits & UriComponents::SCHEME.bits() != 0 {
            dest.push_str(syntax.scheme_name());
            if parts != UriComponents::SCHEME {
                dest.push(':');
                if self.has(fl::AUTHORITY_FOUND) {
                    dest.push_str("//");
                }
            }
        }
        if bits & UriComponents::USER_INFO.bits() != 0 && self.has(fl::HAS_USER_INFO) {
            let slice = &s[self.offsets.user..self.offsets.host];
            let start = dest.len();
            if nc & u64::from(UriComponents::USER_INFO.bits()) != 0 {
                match format {
                    Format::UriEscaped => escape::escape_string(
                        slice,
                        &mut dest,
                        true,
                        escape::is_unreserved_reserved_except_question_hash,
                    ),
                    Format::SafeUnescaped => {
                        escape::unescape_string(
                            &slice[..slice.len() - 1],
                            &mut dest,
                            ['@', '/', '\\'],
                            UnescapeMode::ESCAPE_UNESCAPE,
                            self.iri_parsing(),
                            false,
                        );
                        dest.push('@');
                    }
                    Format::Unescaped => escape::unescape(slice, &mut dest),
                    Format::V1ToString => dest.extend(slice),
                }
            } else {
                dest.extend(slice);
            }
            if parts == UriComponents::USER_INFO && dest.len() > start {
                dest.pop();
            }
        }
        if bits & UriComponents::HOST.bits() != 0 && !self.host.is_empty() {
            let mut host = self.host.clone();
            if bits & UriComponents::NORMALIZED_HOST.bits() != 0 {
                let stripped: String = host.chars().filter(|&c| !escape::is_bidi_control(c)).collect();
                if let Some(unicode) = unicode_equivalent(&stripped) {
                    host = unicode;
                }
            }
            if format != Format::UriEscaped
                && self.host_type() == fl::BASIC_HOST_TYPE
                && nc & u64::from(UriComponents::HOST.bits()) != 0
            {
                let chars: Vec<char> = escape::to_chars(&host);
                if format == Format::Unescaped {
                    escape::unescape(&chars, &mut dest);
                } else {
                    escape::unescape_string(
                        &chars,
                        &mut dest,
                        ['/', '?', '#'],
                        UnescapeMode::ESCAPE_UNESCAPE,
                        self.iri_parsing(),
                        false,
                    );
                }
            } else {
                dest.push_str(&host);
            }
            if bits & UriComponents::SERIALIZATION_INFO_STRING.bits() != 0 && self.host_type() == fl::IPV6_HOST_TYPE {
                if let Some(scope) = &self.scope_id {
                    dest.pop();
                    dest.push_str(scope);
                    dest.push(']');
                }
            }
        }
        if bits & UriComponents::PORT.bits() != 0
            && (self.has(fl::NOT_DEFAULT_PORT)
                || (bits & UriComponents::STRONG_PORT.bits() != 0
                    && syntax.default_port != crate::syntax::NO_DEFAULT_PORT))
        {
            dest.push(':');
            dest.push_str(&self.offsets.port_value.to_string());
        }
        if bits & UriComponents::PATH.bits() != 0 {
            let start = dest.len();
            self.canonical_path(&mut dest, format);
            if parts == UriComponents::PATH {
                if self.has(fl::AUTHORITY_FOUND) && dest[start..].starts_with('/') {
                    return dest[start + 1..].to_owned();
                }
                return dest;
            }
        }
        let query = UriComponents::QUERY.bits();
        if bits & query != 0 && self.offsets.query < self.offsets.fragment {
            if parts != UriComponents::QUERY {
                dest.push('?');
            }
            let slice = &s[self.offsets.query + 1..self.offsets.fragment];
            self.format_query_or_fragment(slice, &mut dest, nc & u64::from(query) != 0, format, true);
        }
        let fragment = UriComponents::FRAGMENT.bits();
        if bits & fragment != 0 && self.offsets.fragment < self.offsets.end {
            if parts != UriComponents::FRAGMENT {
                dest.push('#');
            }
            let slice = &s[self.offsets.fragment + 1..self.offsets.end];
            self.format_query_or_fragment(slice, &mut dest, nc & u64::from(fragment) != 0, format, false);
        }
        dest
    }

    fn format_query_or_fragment(
        &self,
        slice: &[char],
        dest: &mut String,
        non_canonical: bool,
        format: Format,
        is_query: bool,
    ) {
        if !non_canonical {
            dest.extend(slice);
            return;
        }
        match format {
            Format::UriEscaped => escape::escape_string(
                slice,
                dest,
                true,
                if is_query { escape::is_unreserved_reserved_except_hash } else { escape::is_unreserved_reserved },
            ),
            Format::Unescaped => escape::unescape(slice, dest),
            _ => {
                let mut mode = UnescapeMode::ESCAPE_UNESCAPE;
                if format == Format::V1ToString {
                    mode = mode.with(UnescapeMode::V1_TO_STRING);
                }
                escape::unescape_string(slice, dest, ['#', DUMMY, DUMMY], mode, self.iri_parsing(), is_query);
            }
        }
    }

    /// The "not canonical" bits (as `UriComponents` bits) that
    /// `GetEscapedParts`/`GetUnescapedParts` pass to `RecreateParts`.
    fn non_canonical(&self, parts: UriComponents, format: Format) -> u64 {
        let mut nc = if format == Format::UriEscaped {
            let mut nc = (self.flags & (fl::CANNOT_DISPLAY_CANONICAL << 7)) >> 6;
            if self.has(fl::SCHEME_NOT_CANONICAL) {
                nc |= fl::SCHEME_NOT_CANONICAL;
            }
            nc
        } else {
            self.flags & fl::CANNOT_DISPLAY_CANONICAL
        };
        if parts.bits() & UriComponents::PATH.bits() != 0
            && (self.has(fl::SHOULD_BE_COMPRESSED | fl::FIRST_SLASH_ABSENT | fl::BACKSLASH_IN_PATH)
                || (self.is_dos_path() && self.string[self.offsets.path + self.secured_path_index() - 1] == '|'))
        {
            nc |= fl::PATH_NOT_CANONICAL;
        }
        nc & 0xFFFF
    }

    /// `GetComponentsHelper`.
    pub(crate) fn components(&self, mut parts: UriComponents, format: Format) -> String {
        if parts == UriComponents::SCHEME {
            return self.syntax().scheme_name().to_owned();
        }
        if parts.bits() & UriComponents::SERIALIZATION_INFO_STRING.bits() != 0 {
            parts |= UriComponents::ABSOLUTE_URI;
        }
        if parts.bits() & UriComponents::NORMALIZED_HOST.bits() != 0 {
            parts |= UriComponents::HOST;
        }
        if parts == UriComponents::PORT || parts == UriComponents::STRONG_PORT {
            if self.has(fl::NOT_DEFAULT_PORT)
                || (parts == UriComponents::STRONG_PORT && self.syntax().default_port != crate::syntax::NO_DEFAULT_PORT)
            {
                return self.offsets.port_value.to_string();
            }
            return String::new();
        }
        if parts.bits() & UriComponents::STRONG_PORT.bits() != 0 {
            parts |= UriComponents::PORT;
        }
        if parts == UriComponents::HOST
            && (format == Format::UriEscaped || self.not_any(fl::HOST_NOT_CANONICAL | fl::E_HOST_NOT_CANONICAL))
        {
            return self.host.clone();
        }
        self.recreate_parts(parts, format)
    }

    /// `GetLocalPath`.
    pub(crate) fn local_path(&self) -> String {
        if !self.is_unc_or_dos_path() {
            return self.components(UriComponents::PATH | UriComponents::KEEP_DELIMITER, Format::Unescaped);
        }
        let s = &self.string;
        let mut result: Vec<char> = Vec::new();
        let mut start = self.offsets.path;
        if self.is_unc_path() {
            result.extend(['\\', '\\']);
            result.extend(self.host.chars());
        } else if matches!(s.get(start), Some('/' | '\\')) {
            start += 1;
        }
        let path_start = result.len();
        let path = &s[start..self.offsets.query];
        if self.has(fl::PATH_NOT_CANONICAL) && !self.is_implicit_file() {
            let mut u = String::new();
            escape::unescape(path, &mut u);
            result.extend(u.chars());
        } else {
            result.extend_from_slice(path);
        }
        if result.get(1) == Some(&'|') {
            result[1] = ':';
        }
        if self.has(fl::SHOULD_BE_COMPRESSED) {
            let syntax = self.syntax();
            escape::compress(
                &mut result,
                if self.is_dos_path() { path_start + 2 } else { path_start },
                syntax.in_fact(sf::CONVERT_PATH_SLASHES),
                syntax.in_fact(sf::CANONICALIZE_AS_FILE_PATH),
            );
        }
        result.into_iter().map(|c| if c == '/' { '\\' } else { c }).collect()
    }

    /// `InternalIsWellFormedOriginalString`.
    pub(crate) fn is_well_formed_original_string(&self) -> bool {
        let s = &self.string;
        let Some(syntax) = &self.syntax else {
            if check_for_colon_in_first_path_segment(s) {
                return false;
            }
            let (r, _) = self.check_canonical(s, EOL);
            return r & (check::BACKSLASH_IN_PATH | check::ESCAPED_CANONICAL) == check::ESCAPED_CANONICAL;
        };
        if self.is_implicit_file() {
            return false;
        }
        let mut nc = self.flags & (fl::E_CANNOT_DISPLAY_CANONICAL | fl::IRI_CANONICAL);
        if nc & fl::IRI_CANONICAL != 0 {
            for (e, i) in [
                (fl::E_USER_NOT_CANONICAL, fl::USER_IRI_CANONICAL),
                (fl::E_PATH_NOT_CANONICAL, fl::PATH_IRI_CANONICAL),
                (fl::E_QUERY_NOT_CANONICAL, fl::QUERY_IRI_CANONICAL),
                (fl::E_FRAGMENT_NOT_CANONICAL, fl::FRAGMENT_IRI_CANONICAL),
            ] {
                if nc & (e | i) == e | i {
                    nc &= !(e | i);
                }
            }
        }
        if nc
            & fl::E_CANNOT_DISPLAY_CANONICAL
            & (fl::E_USER_NOT_CANONICAL
                | fl::E_PATH_NOT_CANONICAL
                | fl::E_QUERY_NOT_CANONICAL
                | fl::E_FRAGMENT_NOT_CANONICAL)
            != 0
        {
            return false;
        }
        if self.has(fl::AUTHORITY_FOUND) {
            let start = self.offsets.scheme + syntax.scheme_name().len();
            if !s[start..].starts_with(&[':', '/', '/']) {
                return false;
            }
            if self.has(fl::UNC_PATH | fl::DOS_PATH) {
                let idx = start + 3;
                if idx < self.offsets.user && matches!(s[idx], '/' | '\\') {
                    return false;
                }
            }
        }
        if self.has(fl::FIRST_SLASH_ABSENT) && self.offsets.query > self.offsets.path {
            return false;
        }
        if self.has(fl::BACKSLASH_IN_PATH) {
            return false;
        }
        if self.is_dos_path() && s[self.offsets.path + self.secured_path_index() - 1] == '|' {
            return false;
        }
        if self.not_any(fl::CANONICAL_DNS_HOST) && self.host_type() != fl::IPV6_HOST_TYPE {
            let (r, _) = self.check_canonical(&s[self.offsets.user..self.offsets.path], '/');
            if r & (check::RESERVED_FOUND | check::BACKSLASH_IN_PATH | check::ESCAPED_CANONICAL)
                != check::ESCAPED_CANONICAL
                && (!self.iri_parsing()
                    || r & (check::DISPLAY_CANONICAL | check::FOUND_NON_ASCII | check::NOT_IRI_CANONICAL)
                        != (check::DISPLAY_CANONICAL | check::FOUND_NON_ASCII))
            {
                return false;
            }
        }
        true
    }

    /// `GetRelativeSerializationString`: a relative URI's text in `format`.
    pub(crate) fn relative_string(&self, format: Format) -> String {
        let mut out = String::new();
        match format {
            Format::UriEscaped => escape::escape_string(&self.string, &mut out, true, escape::is_unreserved_reserved),
            Format::Unescaped => escape::unescape(&self.string, &mut out),
            _ => escape::unescape_string(
                &self.string,
                &mut out,
                [DUMMY, DUMMY, DUMMY],
                UnescapeMode::ESCAPE_UNESCAPE,
                true,
                false,
            ),
        }
        out
    }
}

/// `UnescapePathSlashesAndDots`.
fn unescape_path_slashes_and_dots(buf: &mut Vec<char>, unescape_backslashes: bool) {
    let mut out = Vec::with_capacity(buf.len());
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == '%' && i + 2 < buf.len() {
            if let Some(d) = escape::decode_hex(buf[i + 1], buf[i + 2]) {
                if d == '/' || d == '.' || (unescape_backslashes && d == '\\') {
                    out.push(d);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(buf[i]);
        i += 1;
    }
    *buf = out;
}

/// `CheckForColonInFirstPathSegment`.
pub(crate) fn check_for_colon_in_first_path_segment(s: &[char]) -> bool {
    s.iter().find(|c| matches!(c, ':' | '\\' | '/' | '?' | '#')) == Some(&':')
}

/// `DomainNameHelper.TryGetUnicodeEquivalent`: the Unicode form of an IDN
/// host (`xn--` labels decoded), or `None` if a label is invalid.
pub(crate) fn unicode_equivalent(host: &str) -> Option<String> {
    let mut out = String::with_capacity(host.len());
    let mut first = true;
    for label in host.split(['.', '\u{3002}', '\u{FF0E}', '\u{FF61}']) {
        if !first {
            out.push('.');
        }
        first = false;
        if !label.is_ascii() {
            let ascii = idna::domain_to_ascii(label).ok()?;
            let (unicode, result) = idna::domain_to_unicode(&ascii);
            result.ok()?;
            // Hardening beyond .NET: IDNA mapping can turn fullwidth
            // characters into delimiters (U+FF0F becomes '/'); such a host
            // must not come back as if it were a plain name.
            if unicode.chars().any(|c| c.is_ascii() && !is_host_ascii(c)) {
                return None;
            }
            out.push_str(&unicode);
        } else if label.len() > 4 && label[..4].eq_ignore_ascii_case("xn--") {
            let (unicode, result) = idna::domain_to_unicode(label);
            if result.is_ok() {
                out.push_str(&unicode);
            } else {
                out.push_str(&label.to_ascii_lowercase());
            }
        } else {
            out.push_str(&label.to_ascii_lowercase());
        }
    }
    Some(out)
}

/// The ASCII characters an IDNA result may contain in a host.
fn is_host_ascii(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_'
}

/// `DomainNameHelper.IdnEquivalent`: the ASCII (punycode) form of a host.
pub(crate) fn idn_equivalent(host: &str) -> Result<String, ()> {
    if host.is_ascii() {
        return Ok(host.to_ascii_lowercase());
    }
    let stripped: String = host.chars().filter(|&c| !escape::is_bidi_control(c)).collect();
    let ascii = idna::domain_to_ascii(&stripped).map_err(|_| ())?;
    // .NET rejects `s_unsafeForNormalizedHostChars`; anything outside the
    // host alphabet is rejected here, so mapped `%` or spaces cannot slip
    // through either.
    if !ascii.chars().all(is_host_ascii) {
        return Err(());
    }
    Ok(ascii)
}
