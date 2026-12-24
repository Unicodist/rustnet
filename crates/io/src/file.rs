//! `System.IO.File`: static operations on files.

use crate::Path;
use crate::error::{self, Target};
use crate::file_stream::{
    FileAccess, FileMode, FileOptions, FileShare, FileStream, FileStreamOptions, UnixFileMode, open_file,
};
use crate::file_system::{self, FileAttributes, TimeKind};
use crate::file_system_info::FileSystemInfo;
use crate::text_reader::{StreamReader, TextReader};
use crate::text_writer::{NEW_LINE, StreamWriter, TextWriter};
use rustnet_system::{DateTime, Encoding, Exception, Result};
use std::fs;
use std::io::{Read, Write};

/// `System.IO.File`: reading, writing, copying, moving and deleting files.
///
/// Paths may be relative to the current directory. Error messages carry
/// the full path, as in .NET.
///
/// ```
/// use rustnet_io::{File, Path};
///
/// let path = Path::combine(&Path::get_temp_path(), &Path::get_random_file_name());
/// File::write_all_lines(&path, ["alpha", "beta"])?;
/// File::append_all_text(&path, "gamma")?;
/// assert_eq!(File::read_all_lines(&path)?, ["alpha", "beta", "gamma"]);
/// assert!(File::exists(&path));
/// File::delete(&path)?;
/// assert!(!File::exists(&path));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct File(());

pub(crate) fn read_options() -> FileStreamOptions {
    FileStreamOptions::new(FileMode::Open, FileAccess::Read)
        .with_share(FileShare::READ)
        .with_options(FileOptions::SEQUENTIAL_SCAN)
        .with_buffer_size(0)
}

pub(crate) fn write_options(mode: FileMode) -> FileStreamOptions {
    FileStreamOptions::new(mode, FileAccess::Write).with_share(FileShare::READ).with_buffer_size(0)
}

/// Decodes a whole file's bytes the way `File.ReadAllText` does: a byte
/// order mark wins over `encoding` and is stripped.
pub(crate) fn decode(mut bytes: Vec<u8>, encoding: Encoding) -> String {
    match Encoding::detect_byte_order_mark(&bytes) {
        Some((detected, len)) => {
            bytes.drain(..len);
            detected.get_string_from_vec(bytes)
        }
        None => encoding.get_string_from_vec(bytes),
    }
}

impl File {
    /// `File.Exists(path)`: whether `path` names an existing file. Never
    /// throws: invalid paths, directories and inaccessible paths are `false`.
    pub fn exists(path: &str) -> bool {
        if path.is_empty() || path.as_bytes().contains(&0) || Path::ends_in_directory_separator(path) {
            return false;
        }
        fs::metadata(path).is_ok_and(|m| !m.is_dir())
    }

    /// `File.ReadAllBytes(path)`
    pub fn read_all_bytes(path: &str) -> Result<Vec<u8>> {
        let opened = open_file(path, &read_options())?;
        let mut file = opened.file;
        let hint = file.metadata().map_or(0, |m| m.len());
        let mut bytes = Vec::with_capacity(usize::try_from(hint).unwrap_or(0));
        file.read_to_end(&mut bytes).map_err(|e| error::map(e, &opened.full_path, Target::File))?;
        Ok(bytes)
    }

    /// `File.ReadAllText(path)`: UTF-8 unless a byte order mark says otherwise.
    pub fn read_all_text(path: &str) -> Result<String> {
        Ok(decode(Self::read_all_bytes(path)?, Encoding::UTF8))
    }

    /// `File.ReadAllText(path, encoding)`
    pub fn read_all_text_with_encoding(path: &str, encoding: Encoding) -> Result<String> {
        Ok(decode(Self::read_all_bytes(path)?, encoding))
    }

    /// `File.ReadAllLines(path)`
    pub fn read_all_lines(path: &str) -> Result<Vec<String>> {
        Self::read_lines(path)?.collect()
    }

    /// `File.ReadAllLines(path, encoding)`
    pub fn read_all_lines_with_encoding(path: &str, encoding: Encoding) -> Result<Vec<String>> {
        Self::read_lines_with_encoding(path, encoding)?.collect()
    }

    /// `File.ReadLines(path)`: opens the file now (so a missing file throws
    /// here) and reads lines lazily as the iterator is consumed.
    pub fn read_lines(path: &str) -> Result<ReadLines> {
        Self::read_lines_with_encoding(path, Encoding::UTF8)
    }

    /// `File.ReadLines(path, encoding)`
    pub fn read_lines_with_encoding(path: &str, encoding: Encoding) -> Result<ReadLines> {
        Ok(ReadLines { reader: StreamReader::from_path_with_encoding(path, encoding, true)?, done: false })
    }

    /// `File.WriteAllBytes(path, bytes)`: creates or overwrites the file.
    pub fn write_all_bytes(path: &str, bytes: &[u8]) -> Result<()> {
        write_bytes(path, FileMode::Create, &[bytes])
    }

    /// `File.AppendAllBytes(path, bytes)`
    pub fn append_all_bytes(path: &str, bytes: &[u8]) -> Result<()> {
        write_bytes(path, FileMode::Append, &[bytes])
    }

    /// `File.WriteAllText(path, contents)`: UTF-8 without a byte order mark.
    pub fn write_all_text(path: &str, contents: &str) -> Result<()> {
        write_bytes(path, FileMode::Create, &[contents.as_bytes()])
    }

    /// `File.WriteAllText(path, contents, encoding)`: the encoding's
    /// preamble, then the text.
    pub fn write_all_text_with_encoding(path: &str, contents: &str, encoding: Encoding) -> Result<()> {
        let bytes = encoding.get_bytes(contents);
        write_bytes(path, FileMode::Create, &[encoding.get_preamble(), &bytes])
    }

    /// `File.AppendAllText(path, contents)`: creates the file if needed.
    pub fn append_all_text(path: &str, contents: &str) -> Result<()> {
        write_bytes(path, FileMode::Append, &[contents.as_bytes()])
    }

    /// `File.AppendAllText(path, contents, encoding)`: the preamble is
    /// written only when the file is empty.
    pub fn append_all_text_with_encoding(path: &str, contents: &str, encoding: Encoding) -> Result<()> {
        let mut writer = StreamWriter::from_path_with_encoding(path, true, encoding)?;
        writer.write_str(contents)?;
        writer.flush()
    }

    /// `File.WriteAllLines(path, contents)`: each line followed by
    /// `Environment.NewLine`.
    pub fn write_all_lines<I>(path: &str, contents: I) -> Result<()>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        Self::write_all_lines_with_encoding(path, contents, Encoding::DEFAULT)
    }

    /// `File.WriteAllLines(path, contents, encoding)`
    pub fn write_all_lines_with_encoding<I>(path: &str, contents: I, encoding: Encoding) -> Result<()>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(StreamWriter::from_path_with_encoding(path, false, encoding)?, contents)
    }

    /// `File.AppendAllLines(path, contents)`
    pub fn append_all_lines<I>(path: &str, contents: I) -> Result<()>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        Self::append_all_lines_with_encoding(path, contents, Encoding::DEFAULT)
    }

    /// `File.AppendAllLines(path, contents, encoding)`
    pub fn append_all_lines_with_encoding<I>(path: &str, contents: I, encoding: Encoding) -> Result<()>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(StreamWriter::from_path_with_encoding(path, true, encoding)?, contents)
    }

    /// `File.Open(path, mode)`: read/write access (write-only for
    /// [`FileMode::Append`]), not shared.
    pub fn open(path: &str, mode: FileMode) -> Result<FileStream> {
        let access = if mode == FileMode::Append { FileAccess::Write } else { FileAccess::ReadWrite };
        Self::open_with_share(path, mode, access, FileShare::NONE)
    }

    /// `File.Open(path, mode, access)`: not shared.
    pub fn open_with_access(path: &str, mode: FileMode, access: FileAccess) -> Result<FileStream> {
        Self::open_with_share(path, mode, access, FileShare::NONE)
    }

    /// `File.Open(path, mode, access, share)`
    pub fn open_with_share(path: &str, mode: FileMode, access: FileAccess, share: FileShare) -> Result<FileStream> {
        FileStream::with_options(path, &FileStreamOptions::new(mode, access).with_share(share))
    }

    /// `File.Open(path, FileStreamOptions)`
    pub fn open_with_options(path: &str, options: &FileStreamOptions) -> Result<FileStream> {
        FileStream::with_options(path, options)
    }

    /// `File.OpenRead(path)`: read access, shared for reading.
    pub fn open_read(path: &str) -> Result<FileStream> {
        Self::open_with_share(path, FileMode::Open, FileAccess::Read, FileShare::READ)
    }

    /// `File.OpenWrite(path)`: opens or creates the file for writing, not
    /// shared. Existing content is not truncated.
    pub fn open_write(path: &str) -> Result<FileStream> {
        Self::open_with_share(path, FileMode::OpenOrCreate, FileAccess::Write, FileShare::NONE)
    }

    /// `File.OpenText(path)`: a UTF-8 [`StreamReader`].
    pub fn open_text(path: &str) -> Result<StreamReader<FileStream>> {
        StreamReader::from_path(path)
    }

    /// `File.Create(path)`: creates or truncates the file, read/write, not shared.
    pub fn create(path: &str) -> Result<FileStream> {
        Self::open_with_share(path, FileMode::Create, FileAccess::ReadWrite, FileShare::NONE)
    }

    /// `File.Create(path, bufferSize, options)`
    pub fn create_with_options(path: &str, buffer_size: usize, options: FileOptions) -> Result<FileStream> {
        FileStream::with_buffer(path, FileMode::Create, FileAccess::ReadWrite, FileShare::NONE, buffer_size, options)
    }

    /// `File.CreateText(path)`: a UTF-8 [`StreamWriter`] over a new or
    /// truncated file.
    pub fn create_text(path: &str) -> Result<StreamWriter<FileStream>> {
        StreamWriter::from_path(path)
    }

    /// `File.AppendText(path)`: a UTF-8 [`StreamWriter`] that appends.
    pub fn append_text(path: &str) -> Result<StreamWriter<FileStream>> {
        StreamWriter::from_path_append(path, true)
    }

    /// `File.Copy(source, dest)`: fails with `IOException` if `dest` exists.
    pub fn copy(source_file_name: &str, dest_file_name: &str) -> Result<()> {
        Self::copy_with_overwrite(source_file_name, dest_file_name, false)
    }

    /// `File.Copy(source, dest, overwrite)`
    pub fn copy_with_overwrite(source_file_name: &str, dest_file_name: &str, overwrite: bool) -> Result<()> {
        error::validate_path(source_file_name, "sourceFileName")?;
        error::validate_path(dest_file_name, "destFileName")?;
        let source = Path::get_full_path(source_file_name)?;
        let dest = Path::get_full_path(dest_file_name)?;
        copy_file(&source, &dest, overwrite)
    }

    /// `File.Move(source, dest)`: fails with `IOException` if `dest` exists.
    pub fn move_(source_file_name: &str, dest_file_name: &str) -> Result<()> {
        Self::move_with_overwrite(source_file_name, dest_file_name, false)
    }

    /// `File.Move(source, dest, overwrite)`. As in .NET, when `dest` is a
    /// hard link to the source the move is a plain rename: on Unix that
    /// does nothing and both names remain; on Windows only `dest` remains.
    pub fn move_with_overwrite(source_file_name: &str, dest_file_name: &str, overwrite: bool) -> Result<()> {
        error::validate_path(source_file_name, "sourceFileName")?;
        error::validate_path(dest_file_name, "destFileName")?;
        let source = Path::get_full_path(source_file_name)?;
        let dest = Path::get_full_path(dest_file_name)?;
        if !Self::exists(&source) {
            return Err(error::file_not_found(&source));
        }
        move_file(&source, &dest, overwrite)
    }

    /// `File.Replace(source, destination, backup)`: replaces `destination`
    /// with `source`, keeping the old `destination` as `backup` if given.
    pub fn replace(source_file_name: &str, destination_file_name: &str, backup_file_name: Option<&str>) -> Result<()> {
        error::validate_path(source_file_name, "sourceFileName")?;
        error::validate_path(destination_file_name, "destinationFileName")?;
        let source = Path::get_full_path(source_file_name)?;
        let dest = Path::get_full_path(destination_file_name)?;
        let backup = backup_file_name.map(Path::get_full_path).transpose()?;
        for path in [&source, &dest] {
            match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => return Err(error::access_denied(path)),
                Ok(_) => {}
                Err(e) => return Err(error::map(e, path, Target::File)),
            }
        }
        if let Some(backup) = &backup {
            match fs::remove_file(backup) {
                Ok(()) => {}
                Err(e) if file_system::is_not_found(&e) => {}
                Err(e) => return Err(error::map(e, backup, Target::File)),
            }
            if fs::hard_link(&dest, backup).is_err() {
                fs::copy(&dest, backup).map_err(|e| error::map(e, backup, Target::File))?;
            }
        }
        fs::rename(&source, &dest).map_err(|e| error::map(e, &dest, Target::File))
    }

    /// `File.Delete(path)`: deleting a file that does not exist is not an
    /// error, but a missing directory is (`DirectoryNotFoundException`).
    pub fn delete(path: &str) -> Result<()> {
        error::validate_path(path, "path")?;
        let full = Path::get_full_path(path)?;
        match fs::remove_file(&full) {
            Ok(()) => Ok(()),
            Err(e) if file_system::is_not_found(&e) => {
                let parent_missing =
                    Path::get_directory_name(&full).is_some_and(|d| !fs::metadata(d).is_ok_and(|m| m.is_dir()));
                if parent_missing { Err(error::directory_not_found(&full)) } else { Ok(()) }
            }
            Err(e) => {
                if fs::symlink_metadata(&full).is_ok_and(|m| m.is_dir()) {
                    return Err(error::access_denied(&full));
                }
                Err(error::map(e, &full, Target::File))
            }
        }
    }

    /// `File.GetAttributes(path)`
    pub fn get_attributes(path: &str) -> Result<FileAttributes> {
        let full = checked_full_path(path)?;
        match file_system::status(&full)? {
            Some(status) => Ok(status.attributes),
            None => Err(missing(&full)),
        }
    }

    /// `File.SetAttributes(path, attributes)`
    pub fn set_attributes(path: &str, attributes: FileAttributes) -> Result<()> {
        let full = checked_full_path(path)?;
        file_system::set_attributes(&full, attributes)
    }

    /// `File.GetCreationTimeUtc(path)`. A missing file reports
    /// 1601-01-01 UTC, as in .NET.
    pub fn get_creation_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.creation_time)
    }

    /// `File.GetLastAccessTimeUtc(path)`
    pub fn get_last_access_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.last_access_time)
    }

    /// `File.GetLastWriteTimeUtc(path)`
    pub fn get_last_write_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.last_write_time)
    }

    /// `File.SetCreationTimeUtc(path, value)`. On Linux, which cannot set a
    /// birth time, this sets the last write time, as .NET does.
    pub fn set_creation_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::Creation, value, Target::File)
    }

    /// `File.SetLastAccessTimeUtc(path, value)`
    pub fn set_last_access_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::LastAccess, value, Target::File)
    }

    /// `File.SetLastWriteTimeUtc(path, value)`
    pub fn set_last_write_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::LastWrite, value, Target::File)
    }

    /// `File.GetCreationTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_creation_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_creation_time_utc(path)?.to_local_time())
    }

    /// `File.GetLastAccessTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_last_access_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_last_access_time_utc(path)?.to_local_time())
    }

    /// `File.GetLastWriteTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_last_write_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_last_write_time_utc(path)?.to_local_time())
    }

    /// `File.SetCreationTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_creation_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_creation_time_utc(path, value.to_universal_time())
    }

    /// `File.SetLastAccessTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_last_access_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_last_access_time_utc(path, value.to_universal_time())
    }

    /// `File.SetLastWriteTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_last_write_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_last_write_time_utc(path, value.to_universal_time())
    }

    /// `File.GetUnixFileMode(path)`. Throws `PlatformNotSupportedException`
    /// on Windows.
    pub fn get_unix_file_mode(path: &str) -> Result<UnixFileMode> {
        file_system::get_unix_file_mode(&checked_full_path(path)?, Target::File)
    }

    /// `File.SetUnixFileMode(path, mode)`
    pub fn set_unix_file_mode(path: &str, mode: UnixFileMode) -> Result<()> {
        file_system::set_unix_file_mode(&checked_full_path(path)?, mode, Target::File)
    }

    /// `File.CreateSymbolicLink(path, pathToTarget)`: creates a link at
    /// `path` pointing to the file `path_to_target`.
    pub fn create_symbolic_link(path: &str, path_to_target: &str) -> Result<FileSystemInfo> {
        file_system::create_symbolic_link(path, path_to_target, false)?;
        Ok(FileSystemInfo::File(crate::FileInfo::new(path)?))
    }

    /// `File.ResolveLinkTarget(linkPath, returnFinalTarget)`: the link's
    /// target, or `None` when `link_path` is not a link.
    pub fn resolve_link_target(link_path: &str, return_final_target: bool) -> Result<Option<FileSystemInfo>> {
        let full = checked_full_path(link_path)?;
        let target = file_system::resolve_link_target(&full, return_final_target, Target::File)?;
        target.map(|t| crate::FileInfo::new(&t).map(FileSystemInfo::File)).transpose()
    }
}

fn checked_full_path(path: &str) -> Result<String> {
    error::validate_path(path, "path")?;
    Path::get_full_path(path)
}

fn missing(full: &str) -> Exception {
    error::map(std::io::Error::from(std::io::ErrorKind::NotFound), full, Target::File)
}

fn time_of(path: &str, pick: impl Fn(&file_system::Status) -> DateTime) -> Result<DateTime> {
    let full = checked_full_path(path)?;
    Ok(file_system::status(&full)?.as_ref().map_or_else(file_system::missing_time, pick))
}

fn write_bytes(path: &str, mode: FileMode, parts: &[&[u8]]) -> Result<()> {
    let opened = open_file(path, &write_options(mode))?;
    let mut file = opened.file;
    for part in parts {
        file.write_all(part).map_err(|e| error::map(e, &opened.full_path, Target::File))?;
    }
    Ok(())
}

fn write_lines<I>(mut writer: StreamWriter<FileStream>, contents: I) -> Result<()>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    for line in contents {
        writer.write_str(line.as_ref())?;
        writer.write_str(NEW_LINE)?;
    }
    writer.flush()
}

#[cfg(unix)]
fn copy_file(source: &str, dest: &str, overwrite: bool) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let src = open_file(source, &read_options())?;
    let mut src_file = src.file;
    let src_meta = src_file.metadata().map_err(|e| error::map(e, source, Target::File))?;
    let mut open = fs::OpenOptions::new();
    open.write(true);
    if overwrite {
        open.create(true);
    } else {
        open.create_new(true);
    }
    let mut dst_file = open.open(dest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            error::already_exists(dest)
        } else {
            error::map(e, dest, Target::File)
        }
    })?;
    let dst_meta = dst_file.metadata().map_err(|e| error::map(e, dest, Target::File))?;
    if overwrite && dst_meta.dev() == src_meta.dev() && dst_meta.ino() == src_meta.ino() {
        return Err(error::sharing_violation(dest));
    }
    let created = !overwrite;
    let result = (|| -> std::io::Result<()> {
        dst_file.set_len(0)?;
        std::io::copy(&mut src_file, &mut dst_file)?;
        dst_file.set_permissions(src_meta.permissions())?;
        Ok(())
    })();
    if let Err(e) = result {
        if created {
            let _ = fs::remove_file(dest);
        }
        return Err(error::map(e, dest, Target::File));
    }
    Ok(())
}

#[cfg(not(unix))]
fn copy_file(source: &str, dest: &str, overwrite: bool) -> Result<()> {
    let meta = fs::metadata(source).map_err(|e| error::map(e, source, Target::File))?;
    if meta.is_dir() {
        return Err(error::access_denied(source));
    }
    if crate::path::eq_ignore_case(source, dest) {
        return Err(error::sharing_violation(dest));
    }
    if !overwrite && fs::symlink_metadata(dest).is_ok() {
        return Err(error::already_exists(dest));
    }
    fs::copy(source, dest).map(drop).map_err(|e| error::map(e, dest, Target::File))
}

fn move_file(source: &str, dest: &str, overwrite: bool) -> Result<()> {
    if source == dest {
        return Ok(());
    }
    // Changing only the case of the name on a case-insensitive volume:
    // `dest` is the source itself, so just rename.
    if file_system::is_respelling(source, dest) {
        return fs::rename(source, dest).map_err(|e| error::map(e, dest, Target::File));
    }
    if !overwrite {
        if fs::symlink_metadata(dest).is_ok() {
            return Err(error::already_exists(dest));
        }
        #[cfg(unix)]
        {
            // link + unlink fails atomically if `dest` appeared meanwhile.
            match fs::hard_link(source, dest) {
                Ok(()) => {
                    return fs::remove_file(source).map_err(|e| error::map(e, source, Target::File));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(error::already_exists(dest)),
                Err(e) if file_system::is_not_found(&e) => return Err(error::map(e, dest, Target::File)),
                // Hard links unsupported (or cross-device): fall through to rename.
                Err(_) => {}
            }
        }
    }
    // As in .NET, overwriting a hard link to the source is rename(), which
    // POSIX defines as doing nothing: both names stay. Unlinking the source
    // instead would risk deleting a file's only name when `dest` is merely
    // another path to it (a symlinked parent, another Unicode form).
    match fs::rename(source, dest) {
        Ok(()) => Ok(()),
        Err(e) if is_cross_device(&e) => {
            copy_file(source, dest, overwrite)?;
            fs::remove_file(source).map_err(|e| error::map(e, source, Target::File))
        }
        Err(e) if fs::metadata(dest).is_ok_and(|m| m.is_dir()) => {
            let _ = e;
            Err(error::access_denied(dest))
        }
        Err(e) => Err(error::map(e, dest, Target::File)),
    }
}

fn is_cross_device(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EXDEV)
    }
    #[cfg(windows)]
    {
        e.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = e;
        false
    }
}

/// The iterator returned by [`File::read_lines`]: yields each line, or the
/// error that stopped reading.
#[derive(Debug)]
pub struct ReadLines {
    reader: StreamReader<FileStream>,
    done: bool,
}

impl Iterator for ReadLines {
    type Item = Result<String>;

    fn next(&mut self) -> Option<Result<String>> {
        if self.done {
            return None;
        }
        let line = self.reader.read_line().transpose();
        if !matches!(line, Some(Ok(_))) {
            self.done = true;
        }
        line
    }
}

impl std::iter::FusedIterator for ReadLines {}
