//! `System.IO.Path`: string operations on file and directory paths.
//!
//! The functions follow .NET's rules for the platform they run on: on
//! Windows both `\` and `/` separate directories and paths can start with a
//! drive (`C:\`), a UNC share (`\\server\share`) or a device prefix
//! (`\\?\`); on Unix only `/` is a separator. Like .NET, most functions are
//! purely lexical and never touch the file system.

use crate::error;
use rustnet_system::{Exception, Result};

/// `System.IO.Path`
///
/// ```
/// use rustnet_io::Path;
///
/// let path = Path::combine("logs", "app.2026.log");
/// assert_eq!(Path::get_file_name(&path), "app.2026.log");
/// assert_eq!(Path::get_extension(&path), ".log");
/// assert_eq!(Path::get_file_name_without_extension(&path), "app.2026");
/// assert_eq!(Path::change_extension(&path, Some("txt")), Path::combine("logs", "app.2026.txt"));
/// assert_eq!(Path::get_directory_name(&path).as_deref(), Some("logs"));
/// ```
pub struct Path(());

#[cfg(windows)]
const WIN: bool = true;
#[cfg(not(windows))]
const WIN: bool = false;

/// Whether path comparisons ignore case, as .NET decides per platform.
pub(crate) const IGNORE_CASE: bool = cfg!(any(windows, target_vendor = "apple"));

impl Path {
    /// `Path.DirectorySeparatorChar`: `\` on Windows, `/` elsewhere.
    pub const DIRECTORY_SEPARATOR_CHAR: char = if WIN { '\\' } else { '/' };
    /// `Path.AltDirectorySeparatorChar`: always `/`.
    pub const ALT_DIRECTORY_SEPARATOR_CHAR: char = '/';
    /// `Path.VolumeSeparatorChar`: `:` on Windows, `/` elsewhere.
    pub const VOLUME_SEPARATOR_CHAR: char = if WIN { ':' } else { '/' };
    /// `Path.PathSeparator`: the separator in `PATH`-style lists, `;` on Windows and `:` elsewhere.
    pub const PATH_SEPARATOR: char = if WIN { ';' } else { ':' };

    /// `Path.Combine(path1, path2)`: joins two paths, returning `path2` when
    /// it is rooted.
    pub fn combine(path1: &str, path2: &str) -> String {
        combine::<WIN, _>(&[path1, path2])
    }

    /// `Path.Combine(params string[] paths)`: joins paths, restarting at the
    /// last rooted one. Empty segments are skipped.
    pub fn combine_all<S: AsRef<str>>(paths: &[S]) -> String {
        combine::<WIN, _>(paths)
    }

    /// `Path.Join(path1, path2)`: concatenates two paths with a separator,
    /// without the special handling of rooted paths that `combine` has.
    pub fn join(path1: &str, path2: &str) -> String {
        join::<WIN, _>(&[path1, path2])
    }

    /// `Path.Join(params string[] paths)`
    pub fn join_all<S: AsRef<str>>(paths: &[S]) -> String {
        join::<WIN, _>(paths)
    }

    /// `Path.GetFileName(path)`: the text after the last separator.
    pub fn get_file_name(path: &str) -> &str {
        get_file_name::<WIN>(path)
    }

    /// `Path.GetFileNameWithoutExtension(path)`
    pub fn get_file_name_without_extension(path: &str) -> &str {
        let name = Self::get_file_name(path);
        match name.rfind('.') {
            Some(i) => &name[..i],
            None => name,
        }
    }

    /// `Path.GetExtension(path)`: the extension including its period, or an
    /// empty string.
    pub fn get_extension(path: &str) -> &str {
        get_extension::<WIN>(path)
    }

    /// `Path.HasExtension(path)`
    pub fn has_extension(path: &str) -> bool {
        !Self::get_extension(path).is_empty()
    }

    /// `Path.ChangeExtension(path, extension)`: replaces the extension, or
    /// removes it when `extension` is `None`.
    pub fn change_extension(path: &str, extension: Option<&str>) -> String {
        change_extension::<WIN>(path, extension)
    }

    /// `Path.GetDirectoryName(path)`: the parent directory, with separators
    /// normalized, or `None` for a root or a path with no directory part.
    pub fn get_directory_name(path: &str) -> Option<String> {
        get_directory_name::<WIN>(path)
    }

    /// `Path.GetPathRoot(path)`: `C:\`, `\\server\share`, `/` or an empty
    /// string for a relative path; `None` for an effectively empty path.
    pub fn get_path_root(path: &str) -> Option<String> {
        get_path_root::<WIN>(path)
    }

    /// `Path.IsPathRooted(path)`: whether the path starts with a root (which
    /// on Windows may still be relative to the current drive, as in `\dir`).
    pub fn is_path_rooted(path: &str) -> bool {
        is_path_rooted::<WIN>(path)
    }

    /// `Path.IsPathFullyQualified(path)`: whether the path is absolute and
    /// independent of the current drive or directory.
    pub fn is_path_fully_qualified(path: &str) -> bool {
        is_path_fully_qualified::<WIN>(path)
    }

    /// `Path.EndsInDirectorySeparator(path)`
    pub fn ends_in_directory_separator(path: &str) -> bool {
        path.as_bytes().last().is_some_and(|&b| is_sep::<WIN>(b))
    }

    /// `Path.TrimEndingDirectorySeparator(path)`: drops one trailing
    /// separator unless the path is a root.
    pub fn trim_ending_directory_separator(path: &str) -> &str {
        trim_ending_directory_separator::<WIN>(path)
    }

    /// `Path.GetFullPath(path)`: the absolute path, resolved against the
    /// current directory with `.` and `..` segments removed.
    ///
    /// Throws `ArgumentException` for an empty path or one containing a null
    /// character.
    pub fn get_full_path(path: &str) -> Result<String> {
        error::validate_path(path, "path")?;
        get_full_path_os(path)
    }

    /// `Path.GetFullPath(path, basePath)`: like
    /// [`get_full_path`](Self::get_full_path) but resolves relative paths
    /// against `base_path`, which must be fully qualified.
    pub fn get_full_path_with_base(path: &str, base_path: &str) -> Result<String> {
        if !Self::is_path_fully_qualified(base_path) {
            return Err(Exception::argument("basePath", "Basepath argument is not fully qualified."));
        }
        if path.as_bytes().contains(&0) || base_path.as_bytes().contains(&0) {
            return Err(Exception::argument("path", "Null character in path."));
        }
        if Self::is_path_fully_qualified(path) {
            return Self::get_full_path(path);
        }
        if is_effectively_empty::<WIN>(path) {
            return Ok(base_path.to_owned());
        }
        let combined = combine_with_base::<WIN>(path, base_path);
        if WIN && is_device::<WIN>(combined.as_bytes()) {
            return Ok(remove_relative_segments::<WIN>(&combined, root_length::<WIN>(combined.as_bytes())));
        }
        get_full_path_os(&combined)
    }

    /// `Path.GetRelativePath(relativeTo, path)`: the path from the directory
    /// `relative_to` to `path`. Both are made absolute first.
    pub fn get_relative_path(relative_to: &str, path: &str) -> Result<String> {
        error::validate_path(relative_to, "relativeTo")?;
        error::validate_path(path, "path")?;
        let relative_to = Self::get_full_path(relative_to)?;
        let path = Self::get_full_path(path)?;
        Ok(get_relative_path::<WIN>(&relative_to, &path, IGNORE_CASE))
    }

    /// `Path.Exists(path)`: whether a file or directory exists at `path`. A
    /// trailing separator requires a directory.
    pub fn exists(path: &str) -> bool {
        if path.is_empty() || path.as_bytes().contains(&0) {
            return false;
        }
        match std::fs::metadata(path) {
            Ok(meta) => meta.is_dir() || !Self::ends_in_directory_separator(path),
            Err(_) => false,
        }
    }

    /// `Path.GetTempPath()`: the temporary directory, ending in a separator.
    pub fn get_temp_path() -> String {
        let mut temp = std::env::temp_dir().to_string_lossy().into_owned();
        if !Self::ends_in_directory_separator(&temp) {
            temp.push(Self::DIRECTORY_SEPARATOR_CHAR);
        }
        temp
    }

    /// `Path.GetRandomFileName()`: a random 8.3 name such as `wctd2dhb.yfl`.
    pub fn get_random_file_name() -> String {
        const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz012345";
        let mut bytes = [0u8; 11];
        crate::random_bytes(&mut bytes);
        let mut name = String::with_capacity(12);
        for (i, b) in bytes.iter().enumerate() {
            if i == 8 {
                name.push('.');
            }
            name.push(char::from(ALPHABET[usize::from(b & 31)]));
        }
        name
    }

    /// `Path.GetTempFileName()`: creates an empty, uniquely named file in the
    /// temporary directory and returns its full path.
    pub fn get_temp_file_name() -> Result<String> {
        const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let dir = Self::get_temp_path();
        loop {
            let mut bytes = [0u8; 6];
            crate::random_bytes(&mut bytes);
            let mut path = dir.clone();
            path.push_str("tmp");
            path.extend(bytes.iter().map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()])));
            path.push_str(".tmp");
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                // Readable by the owner only, like mkstemp.
                open.mode(0o600);
            }
            match open.open(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(error::map(e, &path, error::Target::File)),
            }
        }
    }

    /// `Path.GetInvalidPathChars()`
    pub fn get_invalid_path_chars() -> &'static [char] {
        if WIN { &INVALID_PATH_CHARS_WINDOWS } else { &['\0'] }
    }

    /// `Path.GetInvalidFileNameChars()`
    pub fn get_invalid_file_name_chars() -> &'static [char] {
        if WIN { &INVALID_FILE_NAME_CHARS_WINDOWS } else { &['\0', '/'] }
    }
}

const INVALID_PATH_CHARS_WINDOWS: [char; 33] = {
    let mut chars = ['\0'; 33];
    chars[0] = '|';
    let mut i = 1;
    while i < 32 {
        chars[i + 1] = i as u8 as char;
        i += 1;
    }
    chars
};

const INVALID_FILE_NAME_CHARS_WINDOWS: [char; 41] = {
    let mut chars = ['\0'; 41];
    let specials = ['"', '<', '>', '|', ':', '*', '?', '\\', '/'];
    let mut i = 0;
    while i < specials.len() {
        chars[i] = specials[i];
        i += 1;
    }
    // chars[9] stays '\0'; 1..=31 follow.
    let mut c = 1;
    while c < 32 {
        chars[9 + c] = c as u8 as char;
        c += 1;
    }
    chars
};

// ---------------------------------------------------------------------------
// The platform-independent core. `W` selects Windows rules, so both flavours
// are unit-tested on every platform.
// ---------------------------------------------------------------------------

#[inline]
pub(crate) const fn is_sep<const W: bool>(b: u8) -> bool {
    b == b'/' || (W && b == b'\\')
}

const fn sep<const W: bool>() -> char {
    if W { '\\' } else { '/' }
}

fn is_valid_drive_char(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

fn is_effectively_empty<const W: bool>(path: &str) -> bool {
    if W { path.bytes().all(|b| b == b' ') } else { path.is_empty() }
}

/// `\\?\` or `\??\`
fn is_extended(p: &[u8]) -> bool {
    p.len() >= 4 && p[0] == b'\\' && (p[1] == b'\\' || p[1] == b'?') && p[2] == b'?' && p[3] == b'\\'
}

/// `\\?\`, `\??\` or `\\.\`
fn is_device<const W: bool>(p: &[u8]) -> bool {
    W && (is_extended(p)
        || (p.len() >= 4
            && is_sep::<W>(p[0])
            && is_sep::<W>(p[1])
            && (p[2] == b'.' || p[2] == b'?')
            && is_sep::<W>(p[3])))
}

/// `\\?\UNC\` or `\\.\UNC\`
fn is_device_unc<const W: bool>(p: &[u8]) -> bool {
    p.len() >= 8 && is_device::<W>(p) && is_sep::<W>(p[7]) && &p[4..7] == b"UNC"
}

/// The length of the root of `path` (`PathInternal.GetRootLength`).
pub(crate) fn root_length<const W: bool>(p: &[u8]) -> usize {
    if !W {
        return usize::from(p.first() == Some(&b'/'));
    }
    let len = p.len();
    let device = is_device::<W>(p);
    let device_unc = device && is_device_unc::<W>(p);
    if (!device || device_unc) && len > 0 && is_sep::<W>(p[0]) {
        if device_unc || (len > 1 && is_sep::<W>(p[1])) {
            // UNC: skip past `\\server\share`.
            let mut i = if device_unc { 8 } else { 2 };
            let mut separators = 2;
            while i < len {
                if is_sep::<W>(p[i]) {
                    separators -= 1;
                    if separators == 0 {
                        break;
                    }
                }
                i += 1;
            }
            i
        } else {
            1
        }
    } else if device {
        let mut i = 4;
        while i < len && !is_sep::<W>(p[i]) {
            i += 1;
        }
        if i < len && i > 4 && is_sep::<W>(p[i]) {
            i += 1;
        }
        i
    } else if len >= 2 && p[1] == b':' && is_valid_drive_char(p[0]) {
        if len > 2 && is_sep::<W>(p[2]) { 3 } else { 2 }
    } else {
        0
    }
}

fn is_path_rooted<const W: bool>(path: &str) -> bool {
    let p = path.as_bytes();
    if W {
        (!p.is_empty() && is_sep::<W>(p[0])) || (p.len() >= 2 && is_valid_drive_char(p[0]) && p[1] == b':')
    } else {
        p.first() == Some(&b'/')
    }
}

fn is_path_fully_qualified<const W: bool>(path: &str) -> bool {
    let p = path.as_bytes();
    if !W {
        return is_path_rooted::<W>(path);
    }
    if p.len() < 2 {
        return false;
    }
    if is_sep::<W>(p[0]) {
        return p[1] == b'?' || is_sep::<W>(p[1]);
    }
    p.len() >= 3 && p[1] == b':' && is_sep::<W>(p[2]) && is_valid_drive_char(p[0])
}

fn combine<const W: bool, S: AsRef<str>>(paths: &[S]) -> String {
    let start = paths.iter().rposition(|p| is_path_rooted::<W>(p.as_ref())).unwrap_or(0);
    let parts = &paths[start..];
    let mut out = String::with_capacity(parts.iter().map(|p| p.as_ref().len() + 1).sum());
    for part in parts {
        let part = part.as_ref();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() && !is_sep::<W>(*out.as_bytes().last().expect("non-empty")) {
            out.push(sep::<W>());
        }
        out.push_str(part);
    }
    out
}

fn join<const W: bool, S: AsRef<str>>(paths: &[S]) -> String {
    let mut out = String::with_capacity(paths.iter().map(|p| p.as_ref().len() + 1).sum());
    for part in paths {
        let part = part.as_ref();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty()
            && !is_sep::<W>(*out.as_bytes().last().expect("non-empty"))
            && !is_sep::<W>(part.as_bytes()[0])
        {
            out.push(sep::<W>());
        }
        out.push_str(part);
    }
    out
}

fn path_root_length<const W: bool>(path: &str) -> usize {
    if W {
        if is_effectively_empty::<W>(path) { 0 } else { root_length::<W>(path.as_bytes()) }
    } else {
        usize::from(is_path_rooted::<W>(path))
    }
}

fn get_file_name<const W: bool>(path: &str) -> &str {
    let root = path_root_length::<W>(path);
    let p = path.as_bytes();
    match p.iter().rposition(|&b| is_sep::<W>(b)) {
        Some(i) if i + 1 >= root => &path[i + 1..],
        _ => &path[root..],
    }
}

fn get_extension<const W: bool>(path: &str) -> &str {
    let p = path.as_bytes();
    for i in (0..p.len()).rev() {
        if p[i] == b'.' {
            return if i + 1 == p.len() { "" } else { &path[i..] };
        }
        if is_sep::<W>(p[i]) {
            break;
        }
    }
    ""
}

fn change_extension<const W: bool>(path: &str, extension: Option<&str>) -> String {
    let p = path.as_bytes();
    let mut stem = path;
    for i in (0..p.len()).rev() {
        if p[i] == b'.' {
            stem = &path[..i];
            break;
        }
        if is_sep::<W>(p[i]) {
            break;
        }
    }
    match extension {
        None => stem.to_owned(),
        Some(ext) if ext.starts_with('.') => [stem, ext].concat(),
        Some(ext) => [stem, ".", ext].concat(),
    }
}

fn get_directory_name<const W: bool>(path: &str) -> Option<String> {
    if is_effectively_empty::<W>(path) {
        return None;
    }
    let p = path.as_bytes();
    let root = root_length::<W>(p);
    let mut end = p.len();
    if end <= root {
        return None;
    }
    loop {
        end -= 1;
        if end <= root || is_sep::<W>(p[end]) {
            break;
        }
    }
    while end > root && is_sep::<W>(p[end - 1]) {
        end -= 1;
    }
    Some(normalize_directory_separators::<W>(&path[..end]))
}

fn get_path_root<const W: bool>(path: &str) -> Option<String> {
    if is_effectively_empty::<W>(path) {
        return None;
    }
    let len = path_root_length::<W>(path);
    Some(if W { normalize_directory_separators::<W>(&path[..len]) } else { path[..len].to_owned() })
}

fn trim_ending_directory_separator<const W: bool>(path: &str) -> &str {
    let p = path.as_bytes();
    if p.last().is_some_and(|&b| is_sep::<W>(b)) && root_length::<W>(p) != p.len() {
        &path[..p.len() - 1]
    } else {
        path
    }
}

/// `PathInternal.NormalizeDirectorySeparators`: converts `/` to `\` on
/// Windows and collapses repeated separators (keeping a leading `\\`).
fn normalize_directory_separators<const W: bool>(path: &str) -> String {
    let p = path.as_bytes();
    let normalized = (0..p.len()).all(|i| {
        let b = p[i];
        !(is_sep::<W>(b) && (b != sep::<W>() as u8 || (i + 1 < p.len() && is_sep::<W>(p[i + 1]) && (!W || i > 0))))
    });
    if normalized {
        return path.to_owned();
    }
    let mut out = Vec::with_capacity(p.len());
    let mut start = 0;
    if W && is_sep::<W>(p[0]) {
        out.push(b'\\');
        start = 1;
    }
    for i in start..p.len() {
        let mut b = p[i];
        if is_sep::<W>(b) {
            if i + 1 < p.len() && is_sep::<W>(p[i + 1]) {
                continue;
            }
            b = sep::<W>() as u8;
        }
        out.push(b);
    }
    // Only ASCII separators were dropped or replaced.
    String::from_utf8(out).expect("separator edits keep UTF-8 valid")
}

/// `PathInternal.RemoveRelativeSegments`: removes `//`, `/./` and `/../`
/// past the root, which is kept as is.
pub(crate) fn remove_relative_segments<const W: bool>(path: &str, root_length: usize) -> String {
    let p = path.as_bytes();
    let mut skip = root_length;
    if skip > 0 && is_sep::<W>(p[skip - 1]) {
        skip -= 1;
    }
    let mut out: Vec<u8> = Vec::with_capacity(p.len());
    out.extend_from_slice(&p[..skip]);
    let mut i = skip;
    while i < p.len() {
        let mut c = p[i];
        if is_sep::<W>(c) && i + 1 < p.len() {
            if is_sep::<W>(p[i + 1]) {
                i += 1;
                continue;
            }
            if (i + 2 == p.len() || is_sep::<W>(p[i + 2])) && p[i + 1] == b'.' {
                i += 2;
                continue;
            }
            if i + 2 < p.len() && (i + 3 == p.len() || is_sep::<W>(p[i + 3])) && p[i + 1] == b'.' && p[i + 2] == b'.' {
                let mut s = out.len();
                let mut found = false;
                while s > skip {
                    s -= 1;
                    if is_sep::<W>(out[s]) {
                        let keep = if i + 3 >= p.len() && s == skip { s + 1 } else { s };
                        out.truncate(keep);
                        found = true;
                        break;
                    }
                }
                if !found {
                    out.truncate(skip);
                }
                i += 3;
                continue;
            }
        }
        if W && c == b'/' {
            c = b'\\';
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).expect("segment removal keeps UTF-8 valid")
}

fn combine_with_base<const W: bool>(path: &str, base_path: &str) -> String {
    let p = path.as_bytes();
    if !W {
        return combine::<W, _>(&[base_path, path]);
    }
    if is_sep::<W>(p[0]) {
        // "\Foo" against "C:\Bar" is "C:\Foo".
        let root = &base_path[..root_length::<W>(base_path.as_bytes())];
        return join::<W, _>(&[root, &path[1..]]);
    }
    if p.len() >= 2 && is_valid_drive_char(p[0]) && p[1] == b':' {
        let base = base_path.as_bytes();
        let base_volume = if is_device::<W>(base) && base.len() >= 6 && base[5] == b':' {
            Some(&base[4..6])
        } else if base.len() >= 2 && base[1] == b':' {
            Some(&base[..2])
        } else {
            None
        };
        if base_volume == Some(&p[..2]) {
            return join::<W, _>(&[base_path, &path[2..]]);
        }
        return if !is_device::<W>(base) {
            format!("{}\\{}", &path[..2], &path[2..])
        } else if p.len() == 2 {
            format!("{}{}\\", &base_path[..4], path)
        } else {
            format!("{}{}\\{}", &base_path[..4], &path[..2], &path[2..])
        };
    }
    join::<W, _>(&[base_path, path])
}

#[cfg(windows)]
fn get_full_path_os(path: &str) -> Result<String> {
    if is_device::<true>(path.as_bytes()) && is_extended(path.as_bytes()) {
        // `\\?\` paths are passed through unchanged, as in .NET.
        return Ok(path.to_owned());
    }
    let full = std::path::absolute(path).map_err(|e| error::map(e, path, error::Target::File))?;
    Ok(full.to_string_lossy().into_owned())
}

#[cfg(not(windows))]
fn get_full_path_os(path: &str) -> Result<String> {
    let rooted;
    let path = if is_path_rooted::<false>(path) {
        path
    } else {
        let cwd = std::env::current_dir().map_err(error::map_no_path)?;
        rooted = combine::<false, _>(&[cwd.to_string_lossy().as_ref(), path]);
        &rooted
    };
    let collapsed = remove_relative_segments::<false>(path, 1);
    Ok(if collapsed.is_empty() { "/".to_owned() } else { collapsed })
}

/// Whether two strings are equal ignoring case, char by char.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().count() == b.chars().count() && a.chars().zip(b.chars()).all(|(x, y)| eq_ignore_case_char(x, y))
}

pub(crate) fn eq_ignore_case_char(a: char, b: char) -> bool {
    a == b || {
        let mut ua = a.to_uppercase();
        let mut ub = b.to_uppercase();
        match (ua.next(), ua.next(), ub.next(), ub.next()) {
            (Some(x), None, Some(y), None) => x == y,
            _ => false,
        }
    }
}

/// The byte length of the common prefix of `a` and `b`, in whole characters.
fn equal_starting_length(a: &str, b: &str, ignore_case: bool) -> usize {
    let mut len = 0;
    for ((i, ca), cb) in a.char_indices().zip(b.chars()) {
        let same = if ignore_case { eq_ignore_case_char(ca, cb) } else { ca == cb };
        if !same || ca.len_utf8() != cb.len_utf8() {
            return i;
        }
        len = i + ca.len_utf8();
    }
    len
}

fn get_common_path_length<const W: bool>(first: &str, second: &str, ignore_case: bool) -> usize {
    let mut common = equal_starting_length(first, second, ignore_case);
    let (f, s) = (first.as_bytes(), second.as_bytes());
    if common == 0 {
        return 0;
    }
    if common == f.len() && (common == s.len() || is_sep::<W>(s[common])) {
        return common;
    }
    if common == s.len() && is_sep::<W>(f[common]) {
        return common;
    }
    while common > 0 && !is_sep::<W>(f[common - 1]) {
        common -= 1;
    }
    common
}

pub(crate) fn get_relative_path<const W: bool>(relative_to: &str, path: &str, ignore_case: bool) -> String {
    let root_a = &relative_to[..root_length::<W>(relative_to.as_bytes())];
    let root_b = &path[..root_length::<W>(path.as_bytes())];
    if root_a.len() != root_b.len() || equal_starting_length(root_a, root_b, ignore_case) != root_a.len() {
        return path.to_owned();
    }
    let mut common = get_common_path_length::<W>(relative_to, path, ignore_case);
    if common == 0 {
        return path.to_owned();
    }
    let (r, p) = (relative_to.as_bytes(), path.as_bytes());
    let mut relative_to_len = r.len();
    if r.last().is_some_and(|&b| is_sep::<W>(b)) {
        relative_to_len -= 1;
    }
    let path_ends_in_sep = p.last().is_some_and(|&b| is_sep::<W>(b));
    let mut path_len = p.len();
    if path_ends_in_sep {
        path_len -= 1;
    }
    if relative_to_len == path_len && common >= relative_to_len {
        return ".".to_owned();
    }
    let mut out = String::with_capacity(r.len().max(p.len()));
    if common < relative_to_len {
        out.push_str("..");
        for &b in &r[common + 1..relative_to_len] {
            if is_sep::<W>(b) {
                out.push(sep::<W>());
                out.push_str("..");
            }
        }
    } else if is_sep::<W>(p[common]) {
        common += 1;
    }
    let mut difference = path_len.saturating_sub(common);
    if path_ends_in_sep {
        difference += 1;
    }
    if difference > 0 {
        if !out.is_empty() {
            out.push(sep::<W>());
        }
        out.push_str(&path[common..common + difference]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: bool = false;
    const W: bool = true;

    #[test]
    fn unix_rules() {
        assert_eq!(combine::<U, _>(&["a", "b"]), "a/b");
        assert_eq!(combine::<U, _>(&["a/", "b"]), "a/b");
        assert_eq!(combine::<U, _>(&["a", "/b"]), "/b");
        assert_eq!(combine::<U, _>(&["a", "", "b", "/c", "d"]), "/c/d");
        assert_eq!(join::<U, _>(&["a", "/b"]), "a/b");
        assert_eq!(join::<U, _>(&["a/", "/b"]), "a//b");
        assert_eq!(get_file_name::<U>("/a/b.txt"), "b.txt");
        assert_eq!(get_file_name::<U>("/a/"), "");
        assert_eq!(get_file_name::<U>("a\\b"), "a\\b");
        assert_eq!(get_extension::<U>("/a.b/c"), "");
        assert_eq!(get_extension::<U>("c.tar.gz"), ".gz");
        assert_eq!(get_extension::<U>("c."), "");
        assert_eq!(change_extension::<U>("a.txt", Some("md")), "a.md");
        assert_eq!(change_extension::<U>("a.txt", Some(".md")), "a.md");
        assert_eq!(change_extension::<U>("a.txt", Some("")), "a.");
        assert_eq!(change_extension::<U>("dir.d/a", None), "dir.d/a");
        assert_eq!(get_directory_name::<U>("/a/b/c").as_deref(), Some("/a/b"));
        assert_eq!(get_directory_name::<U>("/a//b").as_deref(), Some("/a"));
        assert_eq!(get_directory_name::<U>("a//b/c").as_deref(), Some("a/b"));
        assert_eq!(get_directory_name::<U>("/a").as_deref(), Some("/"));
        assert_eq!(get_directory_name::<U>("/"), None);
        assert_eq!(get_directory_name::<U>("a").as_deref(), Some(""));
        assert_eq!(get_directory_name::<U>(""), None);
        assert_eq!(get_path_root::<U>("/x").as_deref(), Some("/"));
        assert_eq!(get_path_root::<U>("x").as_deref(), Some(""));
        assert!(is_path_fully_qualified::<U>("/x"));
        assert!(!is_path_fully_qualified::<U>("x"));
        assert_eq!(trim_ending_directory_separator::<U>("/a/"), "/a");
        assert_eq!(trim_ending_directory_separator::<U>("/"), "/");
    }

    #[test]
    fn windows_roots() {
        assert_eq!(root_length::<W>(br"C:\a"), 3);
        assert_eq!(root_length::<W>(b"C:a"), 2);
        assert_eq!(root_length::<W>(br"\a"), 1);
        assert_eq!(root_length::<W>(br"\\server\share\a"), 14);
        assert_eq!(root_length::<W>(br"\\server"), 8);
        assert_eq!(root_length::<W>(br"\\?\C:\a"), 7);
        assert_eq!(root_length::<W>(br"\\?\UNC\server\share\a"), 20);
        assert_eq!(root_length::<W>(br"\\.\pipe\x"), 9);
        assert_eq!(root_length::<W>(b"a"), 0);
        assert_eq!(get_path_root::<W>("C:/a/b").as_deref(), Some(r"C:\"));
        assert_eq!(get_path_root::<W>(r"\\server\share\a").as_deref(), Some(r"\\server\share"));
        assert_eq!(get_path_root::<W>("   "), None);
        assert!(is_path_rooted::<W>("C:a"));
        assert!(!is_path_fully_qualified::<W>("C:a"));
        assert!(!is_path_fully_qualified::<W>(r"\a"));
        assert!(is_path_fully_qualified::<W>(r"C:\a"));
        assert!(is_path_fully_qualified::<W>(r"\\s\x"));
    }

    #[test]
    fn windows_names() {
        assert_eq!(combine::<W, _>(&["C:", "a"]), r"C:\a");
        assert_eq!(combine::<W, _>(&[r"C:\x", "a/b"]), r"C:\x\a/b");
        assert_eq!(combine::<W, _>(&[r"C:\x", r"D:\y"]), r"D:\y");
        assert_eq!(get_file_name::<W>(r"C:\a\b.txt"), "b.txt");
        assert_eq!(get_file_name::<W>("C:b.txt"), "b.txt");
        assert_eq!(get_file_name::<W>("C:/a/b"), "b");
        assert_eq!(get_extension::<W>(r"a.b\c"), "");
        assert_eq!(get_directory_name::<W>(r"C:\a\b").as_deref(), Some(r"C:\a"));
        assert_eq!(get_directory_name::<W>("C:/a//b/c").as_deref(), Some(r"C:\a\b"));
        assert_eq!(get_directory_name::<W>(r"C:\a").as_deref(), Some(r"C:\"));
        assert_eq!(get_directory_name::<W>(r"C:\"), None);
        assert_eq!(get_directory_name::<W>(r"\\server\share\a").as_deref(), Some(r"\\server\share"));
        assert_eq!(get_directory_name::<W>(r"\\server\share"), None);
        assert_eq!(trim_ending_directory_separator::<W>(r"C:\"), r"C:\");
        assert_eq!(trim_ending_directory_separator::<W>(r"C:\a\"), r"C:\a");
    }

    #[test]
    fn relative_segments() {
        assert_eq!(remove_relative_segments::<U>("/a/./b/../c", 1), "/a/c");
        assert_eq!(remove_relative_segments::<U>("/a//b/", 1), "/a/b/");
        // GetFullPath turns the empty result into "/".
        assert_eq!(remove_relative_segments::<U>("/..", 1), "");
        assert_eq!(remove_relative_segments::<U>("/a/..", 1), "/");
        assert_eq!(remove_relative_segments::<U>("/a/b/..", 1), "/a");
        assert_eq!(remove_relative_segments::<U>("/a/b/../", 1), "/a/");
        assert_eq!(remove_relative_segments::<U>("/a/.hidden/..x", 1), "/a/.hidden/..x");
        assert_eq!(remove_relative_segments::<W>(r"C:\a\..\..\b", 3), r"C:\b");
        assert_eq!(remove_relative_segments::<W>(r"\\?\C:\tmp\..", 7), r"\\?\C:\");
        assert_eq!(remove_relative_segments::<W>("C:/a/./b", 3), r"C:\a\b");
    }

    #[test]
    fn base_path_combination() {
        assert_eq!(combine_with_base::<W>(r"\Foo", r"C:\Bar"), r"C:\Foo");
        assert_eq!(combine_with_base::<W>("C:Foo", r"C:\Bar"), r"C:\Bar\Foo");
        assert_eq!(combine_with_base::<W>("D:Foo", r"C:\Bar"), r"D:\Foo");
        assert_eq!(combine_with_base::<W>("D:Foo", r"\\?\C:\Bar"), r"\\?\D:\Foo");
        assert_eq!(combine_with_base::<W>("Foo", r"\\?\C:\Bar"), r"\\?\C:\Bar\Foo");
        assert_eq!(combine_with_base::<U>("x/../y", "/base"), "/base/x/../y");
    }

    #[test]
    fn relative_paths() {
        assert_eq!(get_relative_path::<U>("/a/b", "/a/b/c"), "c");
        assert_eq!(get_relative_path::<U>("/a/b", "/a/c"), "../c");
        assert_eq!(get_relative_path::<U>("/a/b/", "/a/b"), ".");
        assert_eq!(get_relative_path::<U>("/a/foo", "/a/foobar"), "../foobar");
        assert_eq!(get_relative_path::<U>("/a/b/c", "/x/"), "../../../x/");
        assert_eq!(get_relative_path::<U>("/a", "/A/b"), "../A/b");
        assert_eq!(get_relative_path::<W>(r"C:\Foo", r"C:\Bar"), r"..\Bar");
        assert_eq!(get_relative_path::<W>(r"C:\Foo", r"c:\foo\Bar"), r"Bar");
        assert_eq!(get_relative_path::<W>(r"C:\Foo", r"D:\Bar"), r"D:\Bar");
    }

    fn get_relative_path<const W: bool>(a: &str, b: &str) -> String {
        super::get_relative_path::<W>(a, b, W)
    }

    #[test]
    fn invalid_chars() {
        assert_eq!(INVALID_PATH_CHARS_WINDOWS.len(), 33);
        assert!(INVALID_FILE_NAME_CHARS_WINDOWS.contains(&'\u{1f}'));
        assert!(INVALID_FILE_NAME_CHARS_WINDOWS.contains(&'\0'));
        assert!(INVALID_FILE_NAME_CHARS_WINDOWS.contains(&'*'));
    }

    #[test]
    fn random_names() {
        let name = Path::get_random_file_name();
        assert_eq!(name.len(), 12);
        assert_eq!(&name[8..9], ".");
        assert_ne!(name, Path::get_random_file_name());
    }

    #[test]
    fn full_paths() {
        assert!(Path::get_full_path("").is_err());
        assert!(Path::get_full_path("a\0b").is_err());
        let full = Path::get_full_path("x").unwrap();
        assert!(Path::is_path_fully_qualified(&full));
        assert!(full.ends_with("x"));
        #[cfg(unix)]
        {
            assert_eq!(Path::get_full_path("/a/b/../c/./d").unwrap(), "/a/c/d");
            assert_eq!(Path::get_full_path("/..").unwrap(), "/");
            assert_eq!(Path::get_full_path_with_base("x/../y", "/base").unwrap(), "/base/y");
            assert_eq!(Path::get_full_path_with_base("/abs", "/base").unwrap(), "/abs");
            assert_eq!(Path::get_relative_path("/a/b", "/a/c/d").unwrap(), "../c/d");
        }
        assert!(Path::get_full_path_with_base("x", "relative").is_err());
    }
}
