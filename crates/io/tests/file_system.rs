//! End-to-end tests against the real file system.

use rustnet_io::*;
use rustnet_system::{DateTime, Encoding, ExceptionKind, IDisposable, Result};
use std::io::{Read, Seek, SeekFrom, Write};

/// A temporary directory removed when dropped.
struct Sandbox(String);

impl Sandbox {
    fn new() -> Sandbox {
        Sandbox(Directory::create_temp_subdirectory(Some("rustnet-io-test-")).unwrap().full_name().to_owned())
    }

    fn path(&self, relative: &str) -> String {
        Path::combine(&self.0, relative)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn text_round_trips_with_encodings() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("t.txt");
    File::write_all_text(&p, "héllo")?;
    assert_eq!(File::read_all_bytes(&p)?, "héllo".as_bytes());
    assert_eq!(File::read_all_text(&p)?, "héllo");

    File::write_all_text_with_encoding(&p, "héllo", Encoding::UNICODE)?;
    assert_eq!(&File::read_all_bytes(&p)?[..2], [0xFF, 0xFE]);
    // The byte order mark wins over the default UTF-8.
    assert_eq!(File::read_all_text(&p)?, "héllo");

    File::write_all_text_with_encoding(&p, "x", Encoding::UTF8)?;
    File::append_all_text_with_encoding(&p, "y", Encoding::UTF8)?;
    assert_eq!(File::read_all_bytes(&p)?, b"\xEF\xBB\xBFxy");

    File::write_all_text_with_encoding(&p, "é", Encoding::LATIN1)?;
    assert_eq!(File::read_all_text_with_encoding(&p, Encoding::LATIN1)?, "é");
    Ok(())
}

#[test]
fn lines_and_appends() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("lines.txt");
    File::write_all_lines(&p, ["a", "b"])?;
    File::append_all_lines(&p, vec![String::from("c")])?;
    File::append_all_text(&p, "d")?;
    File::append_all_bytes(&p, b"\r\ne")?;
    assert_eq!(File::read_all_lines(&p)?, ["a", "b", "c", "d", "e"]);
    let mut lines = File::read_lines(&p)?;
    assert_eq!(lines.next().transpose()?.as_deref(), Some("a"));
    assert_eq!(lines.count(), 4);
    Ok(())
}

#[test]
fn missing_files_throw_dotnet_exceptions() {
    let sb = Sandbox::new();
    let missing = sb.path("nope.txt");
    let e = File::read_all_text(&missing).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::FileNotFoundException);
    assert_eq!(e.message(), format!("Could not find file '{missing}'."));
    assert!(e.is(&ExceptionKind::IOException));

    let deep = sb.path("no/such/dir/f.txt");
    assert_eq!(File::read_all_text(&deep).unwrap_err().kind(), &ExceptionKind::DirectoryNotFoundException);
    assert_eq!(File::write_all_text(&deep, "x").unwrap_err().kind(), &ExceptionKind::DirectoryNotFoundException);

    assert_eq!(File::read_all_text("").unwrap_err().kind(), &ExceptionKind::ArgumentException);
    assert_eq!(File::read_all_text("a\0b").unwrap_err().message(), "Null character in path. (Parameter 'path')");

    // Opening a directory as a file is access denied, as in .NET.
    assert_eq!(File::read_all_bytes(&sb.0).unwrap_err().kind(), &ExceptionKind::UnauthorizedAccessException);

    // Deleting a missing file is fine; a missing directory is not.
    File::delete(&missing).unwrap();
    assert_eq!(File::delete(&deep).unwrap_err().kind(), &ExceptionKind::DirectoryNotFoundException);
    assert!(!File::exists(&missing));
    assert!(!File::exists(&sb.0));
    assert!(!File::exists(""));
    assert_eq!(File::get_last_write_time_utc(&missing).unwrap().year(), 1601);
    assert_eq!(File::get_attributes(&missing).unwrap_err().kind(), &ExceptionKind::FileNotFoundException);
}

#[test]
fn file_stream_buffering_and_seeking() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("fs.bin");
    let mut fs =
        FileStream::with_buffer(&p, FileMode::Create, FileAccess::ReadWrite, FileShare::READ, 8, FileOptions::NONE)?;
    assert_eq!(fs.name(), Path::get_full_path(&p)?);
    fs.write_all(b"0123456789")?;
    assert_eq!(fs.position()?, 10);
    assert_eq!(fs.length()?, 10);
    fs.seek(SeekFrom::Start(2))?;
    let mut two = [0u8; 2];
    fs.read_exactly(&mut two)?;
    assert_eq!(&two, b"23");
    // Writing after a buffered read lands at the logical position.
    fs.write_all(b"ab")?;
    assert_eq!(fs.position()?, 6);
    fs.seek_origin(-1, SeekOrigin::End)?;
    assert_eq!(fs.read_byte()?, Some(b'9'));
    assert_eq!(fs.read_byte()?, None);
    fs.set_length(4)?;
    assert_eq!(fs.position()?, 4);
    assert_eq!(
        fs.seek(SeekFrom::Current(-10)).map_err(rustnet_system::Exception::from).unwrap_err().kind(),
        &ExceptionKind::IOException
    );
    fs.set_position(0)?;
    let mut all = String::new();
    fs.read_to_string(&mut all)?;
    assert_eq!(all, "0123");
    fs.flush_to_disk()?;
    fs.dispose();
    assert!(!fs.can_read());
    assert_eq!(fs.position().unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    assert_eq!(File::read_all_bytes(&p)?, b"0123");
    Ok(())
}

#[test]
fn file_stream_modes_and_access() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("modes.txt");
    assert_eq!(FileStream::new(&p, FileMode::Open).unwrap_err().kind(), &ExceptionKind::FileNotFoundException);
    drop(FileStream::new(&p, FileMode::CreateNew)?);
    let e = FileStream::new(&p, FileMode::CreateNew).unwrap_err();
    assert_eq!(e.message(), format!("The file '{}' already exists.", Path::get_full_path(&p)?));

    let e = FileStream::with_access(&p, FileMode::Truncate, FileAccess::Read).unwrap_err();
    assert_eq!(e.message(), "Combining FileMode: Truncate with FileAccess: Read is invalid. (Parameter 'access')");
    let e = FileStream::with_access(&p, FileMode::Append, FileAccess::ReadWrite).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentException);

    // Read-only OpenOrCreate creates the file without write access.
    let created = sb.path("created-read-only.txt");
    let mut ro = FileStream::with_access(&created, FileMode::OpenOrCreate, FileAccess::Read)?;
    assert!(File::exists(&created));
    assert!(!ro.can_write());
    let err = rustnet_system::Exception::from(ro.write(b"x").unwrap_err());
    assert_eq!(err.kind(), &ExceptionKind::NotSupportedException);
    assert_eq!(err.message(), "Stream does not support writing.");
    drop(ro);

    // Append mode protects existing data.
    File::write_all_text(&p, "keep")?;
    let mut app = FileStream::new(&p, FileMode::Append)?;
    assert_eq!(app.position()?, 4);
    app.write_all(b"+more")?;
    let back = rustnet_system::Exception::from(app.seek(SeekFrom::Start(1)).unwrap_err());
    assert!(back.message().starts_with("Unable seek backward"));
    assert!(app.set_length(2).is_err());
    app.seek(SeekFrom::Start(4))?;
    app.write_all(b"!")?;
    drop(app);
    assert_eq!(File::read_all_text(&p)?, "keep!more");
    Ok(())
}

#[cfg(unix)]
#[test]
fn file_share_none_is_exclusive() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("locked.txt");
    let held = File::open(&p, FileMode::Create)?; // FileShare.None
    let e = File::read_all_text(&p).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::IOException);
    assert!(e.message().contains("because it is being used by another process"));
    drop(held);
    assert_eq!(File::read_all_text(&p)?, "");
    // Two shared readers coexist.
    let _a = File::open_read(&p)?;
    let _b = File::open_read(&p)?;
    Ok(())
}

#[test]
fn delete_on_close_and_unbuffered() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("temp.dat");
    {
        let opts = FileStreamOptions::new(FileMode::Create, FileAccess::Write)
            .with_options(FileOptions::DELETE_ON_CLOSE)
            .with_buffer_size(0)
            .with_share(FileShare::READ_WRITE | FileShare::DELETE);
        let mut fs = File::open_with_options(&p, &opts)?;
        fs.write_all(b"scratch")?;
        assert_eq!(fs.buffer_size(), 0);
        assert!(File::exists(&p));
    }
    assert!(!File::exists(&p));
    Ok(())
}

#[test]
fn copy_move_replace() -> Result<()> {
    let sb = Sandbox::new();
    let a = sb.path("a.txt");
    let b = sb.path("b.txt");
    let c = sb.path("c.txt");
    File::write_all_text(&a, "A")?;
    File::copy(&a, &b)?;
    assert_eq!(File::read_all_text(&b)?, "A");
    assert_eq!(File::copy(&a, &b).unwrap_err().kind(), &ExceptionKind::IOException);
    File::write_all_text(&a, "A2")?;
    File::copy_with_overwrite(&a, &b, true)?;
    assert_eq!(File::read_all_text(&b)?, "A2");
    // Copying a file onto itself must not truncate it.
    assert!(File::copy_with_overwrite(&a, &a, true).is_err());
    assert_eq!(File::read_all_text(&a)?, "A2");

    File::move_(&b, &c)?;
    assert!(!File::exists(&b));
    assert_eq!(File::move_(&a, &c).unwrap_err().kind(), &ExceptionKind::IOException);
    File::move_with_overwrite(&a, &c, true)?;
    assert_eq!(File::read_all_text(&c)?, "A2");
    assert_eq!(File::move_(&a, &b).unwrap_err().kind(), &ExceptionKind::FileNotFoundException);

    File::write_all_text(&a, "new")?;
    let backup = sb.path("c.bak");
    File::replace(&a, &c, Some(&backup))?;
    assert_eq!(File::read_all_text(&c)?, "new");
    assert_eq!(File::read_all_text(&backup)?, "A2");
    assert!(!File::exists(&a));
    Ok(())
}

#[test]
fn directories_and_enumeration() -> Result<()> {
    let sb = Sandbox::new();
    Directory::create_directory(&sb.path("src/nested/deep"))?;
    for f in ["src/a.rs", "src/b.txt", "src/nested/c.rs", "src/nested/deep/d.rs", "src/.hidden.rs", "src/noext"] {
        File::write_all_text(&sb.path(f), f)?;
    }
    // Dot-files are hidden on Unix by name; Windows needs the attribute.
    let hidden = sb.path("src/.hidden.rs");
    File::set_attributes(&hidden, File::get_attributes(&hidden)? | FileAttributes::HIDDEN)?;
    let src = sb.path("src");
    let mut top = Directory::get_files_with_pattern(&src, "*.rs")?;
    top.sort();
    assert_eq!(top, [Path::combine(&src, ".hidden.rs"), Path::combine(&src, "a.rs")]);

    let all = Directory::get_files_with_search_option(&src, "*.rs", SearchOption::AllDirectories)?;
    assert_eq!(all.len(), 4);

    // EnumerationOptions skip hidden files by default.
    let opts = EnumerationOptions { recurse_subdirectories: true, ..EnumerationOptions::new() };
    assert_eq!(Directory::get_files_with_options(&src, "*.rs", &opts)?.len(), 3);
    let shallow = EnumerationOptions { max_recursion_depth: 1, ..opts.clone() };
    assert_eq!(Directory::get_files_with_options(&src, "*.rs", &shallow)?.len(), 2);

    // Win32 rules: "*." finds names without an extension.
    assert_eq!(Directory::get_files_with_pattern(&src, "*.")?, [Path::combine(&src, "noext")]);
    // A directory part in the pattern is followed.
    assert_eq!(Directory::get_files_with_pattern(&src, "nested/*.rs")?.len(), 1);

    let mut dirs = Directory::get_directories_with_search_option(&src, "*", SearchOption::AllDirectories)?;
    dirs.sort();
    assert_eq!(dirs, [Path::combine(&src, "nested"), Path::combine_all(&[src.as_str(), "nested", "deep"])]);
    assert_eq!(Directory::get_file_system_entries(&src)?.len(), 5);

    let specials = EnumerationOptions { return_special_directories: true, ..EnumerationOptions::new() };
    assert_eq!(Directory::get_directories_with_options(&src, "*", &specials)?.len(), 3);

    let e = Directory::get_files(&sb.path("missing")).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::DirectoryNotFoundException);
    assert!(Directory::enumerate_files(&sb.path("missing")).is_err());

    assert_eq!(Directory::delete(&src).unwrap_err().kind(), &ExceptionKind::IOException);
    let moved = sb.path("moved");
    Directory::move_(&src, &moved)?;
    assert!(!Directory::exists(&src));
    assert_eq!(
        Directory::move_(&moved, &moved).unwrap_err().message(),
        "Source and destination path must be different."
    );
    Directory::delete_recursive(&moved)?;
    assert!(!Directory::exists(&moved));
    assert_eq!(Directory::delete(&moved).unwrap_err().kind(), &ExceptionKind::DirectoryNotFoundException);

    // A file in the way of CreateDirectory.
    File::write_all_text(&sb.path("file"), "")?;
    assert_eq!(Directory::create_directory(&sb.path("file")).unwrap_err().kind(), &ExceptionKind::IOException);
    assert_eq!(Directory::get_parent(&sb.path("x"))?.unwrap().full_name(), sb.0);
    assert!(!Directory::get_logical_drives()?.is_empty());
    Ok(())
}

#[test]
fn file_and_directory_info() -> Result<()> {
    let sb = Sandbox::new();
    let mut dir = DirectoryInfo::new(&sb.path("info"))?;
    assert!(!dir.exists());
    dir.create()?;
    assert!(dir.exists(), "Create() invalidates the cached state, as in .NET");
    assert_eq!(dir.name(), "info");
    assert!(dir.attributes()?.has_flag(FileAttributes::DIRECTORY));
    let sub = dir.create_subdirectory("child")?;
    assert_eq!(sub.parent().unwrap(), dir);
    assert!(dir.create_subdirectory("../escape").is_err());

    let mut file = FileInfo::new(&Path::combine(dir.full_name(), "data.json"))?;
    assert_eq!(file.extension(), ".json");
    assert_eq!(file.length().unwrap_err().kind(), &ExceptionKind::FileNotFoundException);
    {
        let mut w = file.create_text()?;
        w.write("{}")?;
    }
    file.refresh();
    assert_eq!(file.length()?, 2);
    assert_eq!(file.directory().unwrap(), dir);
    assert!(!file.is_read_only()?);

    let stamp = DateTime::new_hms(2020, 5, 17, 10, 30, 0)?.specify_kind(rustnet_system::DateTimeKind::Utc);
    file.set_last_write_time_utc(stamp)?;
    assert_eq!(file.last_write_time_utc()?, stamp);
    file.set_last_access_time_utc(stamp)?;
    assert_eq!(File::get_last_access_time_utc(file.full_name())?, stamp);

    let copy = file.copy_to(&Path::combine(dir.full_name(), "copy.json"))?;
    assert!(copy.exists());
    file.move_to(&Path::combine(sub.full_name(), "moved.json"))?;
    assert_eq!(file.name(), "moved.json");

    let infos = dir.get_file_system_infos()?;
    assert_eq!(infos.len(), 2);
    assert!(infos.iter().any(|i| matches!(i, FileSystemInfo::Directory(d) if d.name() == "child")));
    assert!(infos.iter().any(|i| i.as_file().is_some_and(|f| f.name() == "copy.json")));
    let all = dir.get_files_with_search_option("*.json", SearchOption::AllDirectories)?;
    assert_eq!(all.len(), 2);

    file.set_is_read_only(true)?;
    file.refresh();
    assert!(file.attributes()?.has_flag(FileAttributes::READ_ONLY));
    file.set_is_read_only(false)?;
    file.delete()?;
    assert!(!file.exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn unix_modes_links_and_hidden() -> Result<()> {
    let sb = Sandbox::new();
    let target = sb.path("target.txt");
    File::write_all_text(&target, "t")?;
    File::set_unix_file_mode(&target, UnixFileMode::USER_READ | UnixFileMode::USER_WRITE)?;
    assert_eq!(File::get_unix_file_mode(&target)?, UnixFileMode::USER_READ | UnixFileMode::USER_WRITE);

    let link = sb.path("link.txt");
    let info = File::create_symbolic_link(&link, &target)?;
    assert_eq!(info.link_target().as_deref(), Some(target.as_str()));
    assert!(File::get_attributes(&link)?.has_flag(FileAttributes::REPARSE_POINT));
    let resolved = File::resolve_link_target(&link, true)?.unwrap();
    assert_eq!(resolved.full_name(), target);
    assert!(File::resolve_link_target(&target, false)?.is_none());

    let hidden = sb.path(".secret");
    File::write_all_text(&hidden, "")?;
    assert!(File::get_attributes(&hidden)?.has_flag(FileAttributes::HIDDEN));

    let dir_link = sb.path("dirlink");
    Directory::create_symbolic_link(&dir_link, &sb.0)?;
    // Recursion does not follow directory links (no infinite loop).
    let entries = Directory::get_file_system_entries_with_search_option(&sb.0, "*", SearchOption::AllDirectories)?;
    assert_eq!(entries.len(), 4);
    Directory::delete_recursive(&dir_link)?;
    assert!(File::exists(&target), "deleting a link leaves the target");

    let created = Directory::create_directory_with_mode(
        &sb.path("private"),
        UnixFileMode::USER_READ | UnixFileMode::USER_WRITE | UnixFileMode::USER_EXECUTE,
    )?;
    assert_eq!(created.unix_file_mode()?.bits() & 0o777, 0o700);
    Ok(())
}

#[test]
fn readers_and_writers_over_files() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("rw.txt");
    {
        let mut w = StreamWriter::from_path_with_encoding(&p, false, Encoding::UTF8)?;
        w.set_new_line("\n");
        for i in 0..1000 {
            w.write_line(i)?;
        }
    }
    let mut r = File::open_text(&p)?;
    assert_eq!(r.current_encoding(), Encoding::UTF8);
    let mut count = 0;
    let mut line = String::new();
    while r.read_line_into(&mut line)? {
        assert_eq!(line, count.to_string());
        line.clear();
        count += 1;
    }
    assert_eq!(count, 1000);
    assert!(r.end_of_stream()?);
    // Like .NET, the open reader (FileShare.Read) blocks writers on Windows.
    drop(r);

    {
        let mut w = File::append_text(&p)?;
        w.write("tail")?;
    }
    assert!(File::read_all_text(&p)?.ends_with("999\ntail"));

    let mut bw = BinaryWriter::new(File::create(&sb.path("data.bin"))?);
    bw.write(7u32)?;
    bw.write("text")?;
    drop(bw);
    let mut br = BinaryReader::new(File::open_read(&sb.path("data.bin"))?);
    assert_eq!(br.read_uint32()?, 7);
    assert_eq!(br.read_string()?, "text");
    Ok(())
}

#[test]
fn buffered_stream_over_memory() -> Result<()> {
    let mut bs = BufferedStream::with_buffer_size(MemoryStream::new(), 4)?;
    bs.write_all(b"abcdefgh")?;
    bs.set_position(1)?;
    let mut buf = [0u8; 3];
    bs.read_exactly(&mut buf)?;
    assert_eq!(&buf, b"bcd");
    bs.write_all(b"XY")?;
    assert_eq!(bs.length()?, 8);
    let inner = bs.into_inner()?;
    assert_eq!(inner.to_array(), b"abcdXYgh");

    let mut ms = MemoryStream::from_buffer(vec![0; 4]);
    assert_eq!(ms.get_buffer().unwrap_err().kind(), &ExceptionKind::UnauthorizedAccessException);
    ms.write_all(b"1234")?;
    let err = rustnet_system::Exception::from(ms.write_all(b"5").unwrap_err());
    assert_eq!(err.message(), "Memory stream is not expandable.");
    let mut sink = Vec::new();
    let mut src = MemoryStream::from(b"copy me".to_vec());
    assert_eq!(src.copy_to(&mut sink)?, 7);
    assert_eq!(sink, b"copy me");
    Ok(())
}

#[cfg(unix)]
#[test]
fn locked_file_is_not_truncated_by_create() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("precious.txt");
    File::write_all_text(&p, "precious")?;
    let held = File::open(&p, FileMode::Open)?; // exclusive
    let e = File::open_with_share(&p, FileMode::Create, FileAccess::Write, FileShare::READ).unwrap_err();
    assert!(e.message().contains("being used by another process"));
    drop(held);
    assert_eq!(File::read_all_text(&p)?, "precious");
    Ok(())
}

#[cfg(unix)]
#[test]
fn root_subdirectory_and_private_temp_files() -> Result<()> {
    let tmp = DirectoryInfo::new("/")?.create_subdirectory("tmp")?;
    assert_eq!(tmp.full_name(), "/tmp");
    let temp = Path::get_temp_file_name()?;
    assert_eq!(File::get_unix_file_mode(&temp)?.bits() & 0o777, 0o600);
    File::delete(&temp)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn timestamps_need_no_read_access() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("write-only");
    File::write_all_text(&p, "x")?;
    File::set_unix_file_mode(&p, UnixFileMode::USER_WRITE)?;
    let stamp = DateTime::new(2001, 2, 3)?.specify_kind(rustnet_system::DateTimeKind::Utc);
    File::set_last_write_time_utc(&p, stamp)?;
    assert_eq!(File::get_last_write_time_utc(&p)?, stamp);
    File::set_creation_time_utc(&p, stamp)?;
    Ok(())
}

#[test]
fn borrowed_streams_stay_open() -> Result<()> {
    let mut ms = MemoryStream::new();
    {
        let mut bs = BufferedStream::new(&mut ms)?;
        bs.write_all(b"abc")?;
    }
    assert!(ms.can_read());
    assert_eq!(ms.to_array(), b"abc");
    Ok(())
}

#[cfg(unix)]
#[test]
fn moving_between_hard_links() -> Result<()> {
    let sb = Sandbox::new();
    let (a, b) = (sb.path("a"), sb.path("b"));
    File::write_all_text(&a, "x")?;
    std::fs::hard_link(&a, &b).unwrap();
    // Two names of one file are still two files for Move.
    assert_eq!(File::move_(&a, &b).unwrap_err().kind(), &ExceptionKind::IOException);
    assert!(Directory::move_(&a, &b).is_err());
    // Overwriting is rename(), which leaves both links (as in .NET).
    File::move_with_overwrite(&a, &b, true)?;
    assert_eq!(File::read_all_text(&b)?, "x");
    Ok(())
}

#[cfg(unix)]
#[test]
fn create_mode_on_character_devices() -> Result<()> {
    File::write_all_text("/dev/null", "ignored")?;
    let mut w = StreamWriter::from_path("/dev/null")?;
    w.write("x")?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn hard_links_differing_in_case_are_two_files() -> Result<()> {
    let sb = Sandbox::new();
    let (a, upper) = (sb.path("a"), sb.path("A"));
    File::write_all_text(&a, "x")?;
    if File::exists(&upper) {
        return Ok(()); // case-insensitive volume: nothing to test
    }
    std::fs::hard_link(&a, &upper).unwrap();
    assert!(File::move_(&a, &upper).is_err());
    assert!(File::exists(&a));
    Ok(())
}

#[cfg(unix)]
#[test]
fn move_through_symlinked_parent_keeps_the_file() -> Result<()> {
    let sb = Sandbox::new();
    Directory::create_directory(&sb.path("real"))?;
    std::os::unix::fs::symlink(sb.path("real"), sb.path("link")).unwrap();
    let (a, b) = (sb.path("real/f"), sb.path("link/f"));
    File::write_all_text(&a, "keep")?;
    File::move_with_overwrite(&a, &b, true)?;
    assert_eq!(File::read_all_text(&a)?, "keep");
    Ok(())
}

#[cfg(unix)]
#[test]
fn moving_onto_itself_through_symlinked_parent() -> Result<()> {
    let sb = Sandbox::new();
    Directory::create_directory(&sb.path("real/d"))?;
    std::os::unix::fs::symlink(sb.path("real"), sb.path("link")).unwrap();
    File::write_all_text(&sb.path("real/f"), "keep")?;
    assert!(File::move_(&sb.path("real/f"), &sb.path("link/f")).is_err());
    assert!(Directory::move_(&sb.path("real/d"), &sb.path("link/d")).is_err());
    assert!(Directory::exists(&sb.path("real/d")));
    Ok(())
}

#[test]
fn local_times_match_utc_times() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("t");
    File::write_all_text(&p, "x")?;
    let summer = DateTime::new_hms(2021, 7, 1, 12, 0, 0)?; // Unspecified: a local time
    File::set_last_write_time(&p, summer)?;
    let read = File::get_last_write_time(&p)?;
    assert_eq!(read, summer);
    assert_eq!(read.kind(), rustnet_system::DateTimeKind::Local);
    assert_eq!(File::get_last_write_time_utc(&p)?, summer.to_universal_time());
    // A UTC value is converted, not reinterpreted.
    let utc = summer.specify_kind(rustnet_system::DateTimeKind::Utc);
    File::set_last_access_time(&p, utc)?;
    assert_eq!(File::get_last_access_time_utc(&p)?, utc);
    assert_eq!(File::get_creation_time(&p)?, File::get_creation_time_utc(&p)?.to_local_time());
    assert_eq!(File::get_last_write_time(&sb.path("missing"))?.to_universal_time().year(), 1601);

    let mut info = FileInfo::new(&p)?;
    info.set_last_write_time(utc)?;
    assert_eq!(info.last_write_time()?, utc.to_local_time());
    let mut info = FileSystemInfo::from(DirectoryInfo::new(&sb.0)?);
    info.set_last_access_time(summer)?;
    assert_eq!(info.last_access_time()?, summer);
    Directory::set_last_write_time(&sb.0, summer)?;
    assert_eq!(Directory::get_last_write_time(&sb.0)?, summer);
    Ok(())
}
