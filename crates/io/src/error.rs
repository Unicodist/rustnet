//! Maps operating-system errors to the exceptions and messages .NET throws.

use rustnet_system::{Exception, ExceptionKind};
use std::io;

/// What a path in an error message refers to, which decides between
/// `FileNotFoundException` and `DirectoryNotFoundException`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// A file: "not found" becomes `FileNotFoundException`, unless the
    /// parent directory is missing too.
    File,
    /// A directory: "not found" becomes `DirectoryNotFoundException`.
    Directory,
}

/// Converts `err`, raised while accessing `path`, to the .NET exception.
/// `path` should already be a full path, as in .NET messages.
pub(crate) fn map(err: io::Error, path: &str, target: Target) -> Exception {
    if err.get_ref().is_some_and(|inner| inner.is::<Exception>()) {
        return Exception::from(err);
    }
    match classify(&err) {
        Class::NotFound => {
            if target == Target::Directory || !parent_exists(path) {
                directory_not_found(path)
            } else {
                file_not_found(path)
            }
        }
        Class::PathNotFound => directory_not_found(path),
        Class::AccessDenied => access_denied(path),
        Class::AlreadyExists => already_exists(path),
        Class::TooLong => Exception::path_too_long(format!(
            "The path '{path}' is too long, or a component of the specified path is too long."
        )),
        Class::SharingViolation => sharing_violation(path),
        Class::InvalidDrive => Exception::of_kind(
            ExceptionKind::DriveNotFoundException,
            format!("Could not find a part of the path '{path}'."),
        ),
        Class::Other => {
            let message = os_message(&err);
            if path.is_empty() { Exception::io(message) } else { Exception::io(format!("{message} : '{path}'")) }
        }
    }
}

/// Like [`map`], for an error not tied to one path.
pub(crate) fn map_no_path(err: io::Error) -> Exception {
    map(err, "", Target::File)
}

pub(crate) fn file_not_found(path: &str) -> Exception {
    Exception::file_not_found(format!("Could not find file '{path}'.")).with_data("FileName", path)
}

pub(crate) fn directory_not_found(path: &str) -> Exception {
    Exception::directory_not_found(format!("Could not find a part of the path '{path}'."))
}

pub(crate) fn access_denied(path: &str) -> Exception {
    if path.is_empty() {
        Exception::unauthorized_access("Access to the path is denied.")
    } else {
        Exception::unauthorized_access(format!("Access to the path '{path}' is denied."))
    }
}

pub(crate) fn already_exists(path: &str) -> Exception {
    Exception::io(format!("The file '{path}' already exists."))
}

pub(crate) fn sharing_violation(path: &str) -> Exception {
    Exception::io(format!("The process cannot access the file '{path}' because it is being used by another process."))
}

pub(crate) fn stream_closed() -> Exception {
    disposed("Cannot access a closed Stream.")
}

pub(crate) fn file_closed() -> Exception {
    disposed("Cannot access a closed file.")
}

pub(crate) fn reader_closed() -> Exception {
    disposed("Cannot read from a closed TextReader.")
}

pub(crate) fn writer_closed() -> Exception {
    disposed("Cannot write to a closed TextWriter.")
}

pub(crate) fn unreadable() -> Exception {
    Exception::not_supported("Stream does not support reading.")
}

pub(crate) fn unwritable() -> Exception {
    Exception::not_supported("Stream does not support writing.")
}

pub(crate) fn unseekable() -> Exception {
    Exception::not_supported("Stream does not support seeking.")
}

pub(crate) fn seek_before_begin() -> Exception {
    Exception::io("An attempt was made to move the position before the beginning of the stream.")
}

/// The `ArgumentException`s .NET throws for an unusable path argument.
pub(crate) fn validate_path(path: &str, param_name: &str) -> rustnet_system::Result<()> {
    if path.is_empty() {
        return Err(Exception::argument(param_name, "The value cannot be an empty string."));
    }
    if path.as_bytes().contains(&0) {
        return Err(Exception::argument(param_name, "Null character in path."));
    }
    Ok(())
}

fn disposed(message: &str) -> Exception {
    Exception::of_kind(ExceptionKind::ObjectDisposedException, message)
}

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
enum Class {
    NotFound,
    PathNotFound,
    AccessDenied,
    AlreadyExists,
    TooLong,
    SharingViolation,
    #[cfg_attr(not(windows), allow(dead_code))]
    InvalidDrive,
    Other,
}

#[cfg(unix)]
fn classify(err: &io::Error) -> Class {
    match err.raw_os_error() {
        Some(libc::ENOENT) => Class::NotFound,
        Some(libc::ENOTDIR) => Class::PathNotFound,
        Some(libc::EACCES | libc::EBADF | libc::EPERM) => Class::AccessDenied,
        Some(libc::EEXIST) => Class::AlreadyExists,
        Some(libc::ENAMETOOLONG) => Class::TooLong,
        Some(code) if code == libc::EWOULDBLOCK => Class::SharingViolation,
        Some(_) => Class::Other,
        None => classify_kind(err.kind()),
    }
}

#[cfg(windows)]
fn classify(err: &io::Error) -> Class {
    use windows_sys::Win32::Foundation as w;
    match err.raw_os_error().map(|c| c as u32) {
        Some(w::ERROR_FILE_NOT_FOUND) => Class::NotFound,
        Some(w::ERROR_PATH_NOT_FOUND) => Class::PathNotFound,
        Some(w::ERROR_ACCESS_DENIED) => Class::AccessDenied,
        Some(w::ERROR_ALREADY_EXISTS | w::ERROR_FILE_EXISTS) => Class::AlreadyExists,
        Some(w::ERROR_FILENAME_EXCED_RANGE) => Class::TooLong,
        Some(w::ERROR_SHARING_VIOLATION | w::ERROR_LOCK_VIOLATION) => Class::SharingViolation,
        Some(w::ERROR_INVALID_DRIVE) => Class::InvalidDrive,
        Some(_) => Class::Other,
        None => classify_kind(err.kind()),
    }
}

#[cfg(not(any(unix, windows)))]
fn classify(err: &io::Error) -> Class {
    classify_kind(err.kind())
}

fn classify_kind(kind: io::ErrorKind) -> Class {
    match kind {
        io::ErrorKind::NotFound => Class::NotFound,
        io::ErrorKind::PermissionDenied => Class::AccessDenied,
        io::ErrorKind::AlreadyExists => Class::AlreadyExists,
        _ => Class::Other,
    }
}

/// The OS error text without Rust's ` (os error N)` suffix, which .NET's
/// messages do not have.
fn os_message(err: &io::Error) -> String {
    let text = err.to_string();
    match text.rfind(" (os error ") {
        Some(i) if text.ends_with(')') => text[..i].to_owned(),
        _ => text,
    }
}

fn parent_exists(path: &str) -> bool {
    match crate::Path::get_directory_name(path) {
        Some(parent) => std::fs::metadata(&parent).is_ok_and(|m| m.is_dir()),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_match_dotnet() {
        let e = map(io::Error::from(io::ErrorKind::PermissionDenied), "/x", Target::File);
        assert_eq!(e.kind(), &ExceptionKind::UnauthorizedAccessException);
        assert_eq!(e.message(), "Access to the path '/x' is denied.");
        let e = map(io::Error::from(io::ErrorKind::AlreadyExists), "/x", Target::File);
        assert_eq!(e.message(), "The file '/x' already exists.");
        let e = map(io::Error::from(io::ErrorKind::NotFound), "/definitely/not/here/f", Target::File);
        assert_eq!(e.kind(), &ExceptionKind::DirectoryNotFoundException);
        let wrapped = io::Error::from(Exception::not_supported("nope"));
        assert_eq!(map(wrapped, "/x", Target::File).message(), "nope");
    }

    #[test]
    fn strips_os_error_suffix() {
        let err = io::Error::from_raw_os_error(39);
        assert!(!os_message(&err).contains("os error"));
    }
}
