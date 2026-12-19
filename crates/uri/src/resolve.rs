//! Relative resolution and comparison: ports of .NET's `ResolveHelper`,
//! `GetCombinedString`, `CombineUri`, `IsBaseOfHelper`,
//! `UriHelper.TestForSubPath`, `MakeRelativeUri` and `PathDifference`.

use rustnet_system::Result;

use crate::escape::{self, DUMMY, is_lws};
use crate::parser::{self, Format, fl};
use crate::syntax::flags as sf;
use crate::{Uri, UriComponents, UriKind};

fn is_slash(c: char) -> bool {
    c == '/' || c == '\\'
}

/// `new Uri(baseUri, relativeUri)` once both are parsed: `ResolveHelper`
/// and, when it produces a string, a re-parse as an absolute URI.
pub(crate) fn resolve(base: &Uri, relative: &Uri) -> Result<Uri> {
    if relative.is_absolute_uri() {
        return Ok(relative.clone());
    }
    let bp = base.parsed();
    let syntax = bp.syntax();
    let mut rel = relative.original_string();
    if rel.starts_with(is_lws) || rel.ends_with(is_lws) {
        rel = rel.trim_matches(is_lws);
    }
    let new_string = if rel.is_empty() {
        base.parts(UriComponents::ABSOLUTE_URI, Format::SafeUnescaped)
    } else if rel.starts_with('#') && !bp.is_implicit_file() && syntax.in_fact(sf::MAY_HAVE_FRAGMENT) {
        base.parts(UriComponents::ABSOLUTE_URI & !UriComponents::FRAGMENT, Format::UriEscaped) + rel
    } else if rel.starts_with('?') && !bp.is_implicit_file() && syntax.in_fact(sf::MAY_HAVE_QUERY) {
        base.parts(UriComponents::ABSOLUTE_URI & !UriComponents::QUERY & !UriComponents::FRAGMENT, Format::UriEscaped)
            + rel
    } else {
        let b = rel.as_bytes();
        let dos =
            b.len() >= 3 && matches!(b[1], b':' | b'|') && b[0].is_ascii_alphabetic() && matches!(b[2], b'\\' | b'/');
        if dos && bp.is_implicit_file() {
            // Kept as an implicit file path rather than `file:///`.
            rel.to_owned()
        } else if dos && syntax.in_fact(sf::ALLOW_DOS_PATH) {
            // The scheme stays; only the path is replaced.
            let rooted = syntax.in_fact(sf::PATH_IS_ROOTED);
            let prefix = match (bp.has(fl::AUTHORITY_FOUND), rooted) {
                (true, true) => ":///",
                (true, false) => "://",
                (false, true) => ":/",
                (false, false) => ":",
            };
            format!("{}{prefix}{rel}", syntax.scheme_name())
        } else {
            match combined_string(base, rel) {
                Some(s) => s,
                None => return Ok(base.clone()),
            }
        }
    };
    Uri::with_kind(&new_string, UriKind::Absolute)
}

/// `GetCombinedString`; `None` means the base URI itself.
fn combined_string(base: &Uri, rel: &str) -> Option<String> {
    let mut rel = rel;
    if let Some(i) = rel.find([':', '\\', '/', '?', '#']) {
        // One-letter schemes are not supported, so `x:y` is a path.
        if rel.as_bytes()[i] == b':' && i > 1 {
            let scheme: Vec<char> = escape::to_chars(&rel[..i]);
            if let Ok(syntax) = parser::check_scheme_syntax(&scheme) {
                // Equal syntaxes are .NET's same `UriParser` instance (built-in
                // entry or unknown scheme name).
                if *base.parsed().syntax() == syntax {
                    // Same scheme: dropped, for compatibility with old parsers.
                    rel = &rel[i + 1..];
                } else {
                    // A different scheme replaces the base entirely.
                    return Some(rel.to_owned());
                }
            }
        }
    }
    if rel.is_empty() {
        if base.parsed().has(fl::HAS_UNICODE) {
            return Some(base.original_string().to_owned());
        }
        return None;
    }
    Some(combine_uri(base, rel, Format::SafeUnescaped))
}

/// `CombineUri`: `rel` is not empty and `base` is absolute.
fn combine_uri(base: &Uri, rel: &str, format: Format) -> String {
    let bp = base.parsed();
    let syntax = bp.syntax();
    let rel_chars: Vec<char> = escape::to_chars(rel);
    let c1 = rel_chars[0];
    let second_is_slash = rel_chars.get(1).is_some_and(|&c| is_slash(c));

    // A DOS base and a rooted relative path: keep the drive.
    if bp.is_dos_path() && is_slash(c1) && !second_is_slash {
        let original = base.original_string();
        let mut idx = original.find(':').unwrap_or(0);
        if !bp.is_implicit_file() {
            // The explicit scheme's ':' comes first; take the drive's.
            idx = original[idx + 1..].find(':').map_or(idx, |j| idx + 1 + j);
        }
        return format!("{}{rel}", &original[..=idx]);
    }

    // A UNC or absolute path relative to a file URI.
    if syntax.in_fact(sf::FILE_LIKE_URI) && is_slash(c1) {
        if second_is_slash {
            return if bp.is_implicit_file() { rel.to_owned() } else { format!("file:{rel}") };
        }
        if bp.is_unc_path() {
            // Compression is limited to the share, like .NET 1.0.
            let full = base.parts(UriComponents::PATH | UriComponents::KEEP_DELIMITER, Format::Unescaped);
            let share = match full.get(1..).and_then(|s| s.find('/')) {
                Some(i) => &full[..=i],
                None => &full[..],
            };
            if bp.is_implicit_file() {
                return format!("\\\\{}{share}{rel}", base.parts(UriComponents::HOST, Format::Unescaped));
            }
            return format!("file://{}{share}{rel}", base.parts(UriComponents::HOST, format));
        }
        return format!("file://{rel}");
    }

    let convert_back_slashes = syntax.in_fact(sf::CONVERT_PATH_SLASHES);
    let ipv6_left = |base: &Uri| -> String {
        format!(
            "{}[{}]{}",
            base.parts(UriComponents::SCHEME | UriComponents::USER_INFO, format),
            base.dns_safe_host().unwrap_or_default(),
            base.parts(UriComponents::KEEP_DELIMITER | UriComponents::PORT, format),
        )
    };

    // A network path (`//host/...`) or an absolute path.
    if c1 == '/' || (c1 == '\\' && convert_back_slashes) {
        if rel_chars.get(1) == Some(&'/') {
            return format!("{}:{rel}", syntax.scheme_name());
        }
        let left = if bp.host_type() == fl::IPV6_HOST_TYPE {
            ipv6_left(base)
        } else {
            base.parts(UriComponents::SCHEME_AND_SERVER | UriComponents::USER_INFO, format)
        };
        return if convert_back_slashes && c1 == '\\' { format!("{left}/{}", &rel[1..]) } else { left + rel };
    }

    // A relative path: the base path up to its last '/', the relative
    // path, then dot-segment compression.
    let base_path = base.parts(
        UriComponents::PATH | UriComponents::KEEP_DELIMITER,
        if bp.is_implicit_file() { Format::Unescaped } else { format },
    );
    let mut path: Vec<char> = escape::to_chars(&base_path);
    let keep = path.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    path.truncate(keep);

    let q = if syntax.in_fact(sf::MAY_HAVE_QUERY) { '?' } else { DUMMY };
    let h = if !bp.is_implicit_file() && syntax.in_fact(sf::MAY_HAVE_FRAGMENT) { '#' } else { DUMMY };
    let split = if q == DUMMY && h == DUMMY {
        rel_chars.len()
    } else {
        rel_chars.iter().position(|&c| c == q || c == h).unwrap_or(rel_chars.len())
    };
    path.extend_from_slice(&rel_chars[..split]);
    let extra: String = rel_chars[split..].iter().collect();

    let left = if bp.host_type() == fl::IPV6_HOST_TYPE {
        if bp.is_implicit_file() {
            format!("\\\\[{}]", base.dns_safe_host().unwrap_or_default())
        } else {
            ipv6_left(base)
        }
    } else if bp.is_implicit_file() {
        if bp.is_dos_path() {
            // The implicit DOS path comes as `/c:/path`; the first three
            // characters are not compressed and the leading '/' is dropped.
            escape::compress(
                &mut path,
                3,
                syntax.in_fact(sf::CONVERT_PATH_SLASHES),
                syntax.in_fact(sf::CANONICALIZE_AS_FILE_PATH),
            );
            let mut out: String = path.iter().skip(1).collect();
            out.push_str(&extra);
            return out;
        } else if !cfg!(windows) && bp.has(fl::UNIX_PATH) {
            base.parts(UriComponents::HOST, Format::Unescaped)
        } else {
            format!("\\\\{}", base.parts(UriComponents::HOST, Format::Unescaped))
        }
    } else {
        base.parts(UriComponents::SCHEME_AND_SERVER | UriComponents::USER_INFO, format)
    };
    escape::compress(
        &mut path,
        bp.secured_path_index(),
        syntax.in_fact(sf::CONVERT_PATH_SLASHES),
        syntax.in_fact(sf::CANONICALIZE_AS_FILE_PATH),
    );
    let mut out = left;
    out.extend(path.iter());
    out.push_str(&extra);
    out
}

/// `IsBaseOf` / `IsBaseOfHelper`.
pub(crate) fn is_base_of(this: &Uri, uri: &Uri) -> bool {
    if !this.is_absolute_uri() {
        return false;
    }
    let resolved;
    let link = if uri.is_absolute_uri() {
        uri
    } else {
        match resolve(this, uri) {
            Ok(u) => {
                resolved = u;
                &resolved
            }
            Err(_) => return false,
        }
    };
    let (a, b) = (this.parsed(), link.parsed());
    if a.syntax().scheme_name() != b.syntax().scheme_name() {
        return false;
    }
    const COMPARE: UriComponents = UriComponents::from_bits(0x7F & !0x40 & !0x2);
    let self_parts: Vec<char> = escape::to_chars(&this.parts(COMPARE, Format::SafeUnescaped));
    let other_parts: Vec<char> = escape::to_chars(&link.parts(COMPARE, Format::SafeUnescaped));
    test_for_sub_path(&self_parts, &other_parts, a.is_unc_or_dos_path() || b.is_unc_or_dos_path())
}

fn lower(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// `UriHelper.TestForSubPath`.
fn test_for_sub_path(this: &[char], other: &[char], ignore_case: bool) -> bool {
    let mut all_same_before_slash = true;
    let mut i = 0;
    while i < this.len() && i < other.len() {
        let (s, o) = (this[i], other[i]);
        if s == '?' || s == '#' {
            // No more path segments in `this`.
            return true;
        }
        if s == '/' {
            if o != '/' || !all_same_before_slash {
                return false;
            }
            all_same_before_slash = true;
            i += 1;
            continue;
        }
        if o == '?' || o == '#' {
            break;
        }
        let same = if ignore_case { lower(s) == lower(o) } else { s == o };
        if !same {
            all_same_before_slash = false;
        }
        i += 1;
    }
    // Whatever `this` has left must not contain another segment.
    for &s in &this[i..] {
        if s == '?' || s == '#' {
            return true;
        }
        if s == '/' {
            return false;
        }
    }
    true
}

/// `MakeRelativeUri`.
pub(crate) fn make_relative_uri(this: &Uri, uri: &Uri) -> Result<Uri> {
    if !this.is_absolute_uri() || !uri.is_absolute_uri() {
        return Err(crate::not_absolute());
    }
    if this.scheme()? == uri.scheme()? && this.host()? == uri.host()? && this.port()? == uri.port()? {
        let other_path = uri.absolute_path()?;
        let mut rel = path_difference(this.absolute_path()?, other_path, !this.parsed().is_unc_or_dos_path());
        let rel_chars: Vec<char> = escape::to_chars(&rel);
        if parser::check_for_colon_in_first_path_segment(&rel_chars)
            && !(uri.parsed().is_dos_path() && other_path == rel)
        {
            rel.insert_str(0, "./");
        }
        rel.push_str(&uri.parts(UriComponents::QUERY | UriComponents::FRAGMENT, Format::UriEscaped));
        return Uri::with_kind(&rel, UriKind::Relative);
    }
    Ok(uri.clone())
}

/// `PathDifference`: the relative path that leads from `path1` to `path2`.
fn path_difference(path1: &str, path2: &str, compare_case: bool) -> String {
    let p1: Vec<char> = escape::to_chars(path1);
    let p2: Vec<char> = escape::to_chars(path2);
    let mut i = 0;
    let mut last_slash: Option<usize> = None;
    while i < p1.len() && i < p2.len() {
        if p1[i] != p2[i] && (compare_case || lower(p1[i]) != lower(p2[i])) {
            break;
        } else if p1[i] == '/' {
            last_slash = Some(i);
        }
        i += 1;
    }
    if i == 0 {
        return path2.to_owned();
    }
    if i == p1.len() && i == p2.len() {
        return String::new();
    }
    let mut rel = String::new();
    for &c in &p1[i..] {
        if c == '/' {
            rel.push_str("../");
        }
    }
    let after = last_slash.map_or(0, |s| s + 1);
    // Same directory, but path1 ended with a file name and path2 did not.
    if rel.is_empty() && last_slash.is_some_and(|s| p2.len() == s + 1) {
        return "./".to_owned();
    }
    rel.extend(&p2[after..]);
    rel
}
