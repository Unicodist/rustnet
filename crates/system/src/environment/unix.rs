//! Unix implementation, ported from `Environment.Unix.cs`,
//! `Environment.UnixOrBrowser.cs`, `Environment.GetFolderPathCore.Unix.cs`
//! and the `System.Native` PAL functions they call.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io;

use super::{SpecialFolder, SpecialFolderOption, expand_percent, parse_release, vars};
use crate::environment::ProcessCpuUsage;
use crate::{Exception, OperatingSystem, PlatformID, Result, Version};

pub(super) const NEW_LINE: &str = "\n";

pub(super) fn processor_count() -> i32 {
    std::thread::available_parallelism().map_or(1, |n| i32::try_from(n.get()).unwrap_or(i32::MAX))
}

pub(super) fn is_privileged_process() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

pub(super) fn get_variable(variable: &str) -> Option<String> {
    vars::get(variable)
}

pub(super) fn set_variable(variable: &str, value: Option<&str>) -> Result<()> {
    vars::set(variable, value);
    Ok(())
}

pub(super) fn variables() -> HashMap<String, String> {
    vars::all()
}

// `Environment.NoRegistry.cs`: the User and Machine targets are empty.
pub(super) fn registry_get(_variable: &str, _machine: bool) -> Option<String> {
    None
}

pub(super) fn registry_set(_variable: &str, _value: Option<&str>, _machine: bool) -> Result<()> {
    Ok(())
}

pub(super) fn registry_variables(_machine: bool) -> HashMap<String, String> {
    HashMap::new()
}

pub(super) fn command_line_args() -> Vec<String> {
    std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect()
}

pub(super) fn expand_environment_variables(name: &str) -> String {
    expand_percent(name, vars::get)
}

pub(super) fn process_id() -> i32 {
    std::process::id() as i32
}

/// `GetProcessPath`: the executable with symbolic links resolved, as the
/// .NET PAL does with `realpath`.
pub(super) fn process_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    Some(exe.to_string_lossy().into_owned())
}

pub(super) fn is_64bit_os_when_32bit_process() -> bool {
    false
}

#[cfg(target_vendor = "apple")]
pub(super) fn os_version() -> OperatingSystem {
    // `NSProcessInfo.operatingSystemVersion`: major.minor.patch.
    let version = sysctl_string(c"kern.osproductversion").map_or([0; 4], |v| parse_release(&v));
    OperatingSystem::new(PlatformID::Unix, Version::from_parts(version[0], version[1], version[2], -1))
}

#[cfg(not(target_vendor = "apple"))]
pub(super) fn os_version() -> OperatingSystem {
    // SAFETY: utsname is plain data; uname fills it or fails.
    let release = unsafe {
        let mut name: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut name) == 0 { Some(c_chars(&name.release)) } else { None }
    };
    let v = release.map_or([0; 4], |r| parse_release(&r));
    OperatingSystem::new(PlatformID::Unix, Version::from_parts(v[0], v[1], v[2], v[3]))
}

#[cfg(target_vendor = "apple")]
fn sysctl_string(name: &CStr) -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: buf/len describe a valid writable buffer; no new value is set.
    let rc = unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if rc != 0 {
        return None;
    }
    let bytes = &buf[..len.min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

#[cfg(not(target_vendor = "apple"))]
fn c_chars(chars: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(super) fn system_page_size() -> i32 {
    // SAFETY: sysconf has no preconditions.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size > 0 { i32::try_from(size).unwrap_or(i32::MAX) } else { 4096 }
}

/// `GetLowResolutionTimestamp`: a coarse monotonic clock in milliseconds.
pub(super) fn tick_count64() -> i64 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_COARSE;
    #[cfg(target_vendor = "apple")]
    const CLOCK: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;

    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is a valid timespec; the clock id is supported on the target.
    unsafe { libc::clock_gettime(CLOCK, &mut ts) };
    // `time_t`/`c_long` are 32-bit on some targets.
    #[allow(clippy::useless_conversion)]
    let (sec, nsec) = (i64::from(ts.tv_sec), i64::from(ts.tv_nsec));
    sec.saturating_mul(1000) + nsec / 1_000_000
}

/// `MachineName`: the host name up to the first `'.'`.
pub(super) fn machine_name() -> Result<String> {
    let mut buf = [0u8; 256];
    // SAFETY: buf is writable for its full length.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return Err(Exception::from(io::Error::last_os_error()));
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let host = String::from_utf8_lossy(&buf[..end]);
    Ok(match host.find('.') {
        Some(dot) => host[..dot].to_owned(),
        None => host.into_owned(),
    })
}

struct Passwd {
    name: String,
    dir: String,
}

/// `getpwuid_r` for the effective user.
fn passwd() -> Option<Passwd> {
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let mut buf = vec![0u8; 1024];
    loop {
        // SAFETY: passwd is plain data; buf outlives the strings read from it.
        unsafe {
            let mut pwd: libc::passwd = std::mem::zeroed();
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result);
            if rc == libc::ERANGE && buf.len() < 1 << 20 {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if rc != 0 || result.is_null() {
                return None;
            }
            let text = |p: *const libc::c_char| {
                if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            };
            return Some(Passwd { name: text(pwd.pw_name), dir: text(pwd.pw_dir) });
        }
    }
}

/// `UserName`: the passwd entry of the effective user; falls back to `$USER`
/// and then the numeric uid when there is none (for example in a container
/// running an unknown uid).
pub(super) fn user_name() -> String {
    if let Some(pw) = passwd() {
        if !pw.name.is_empty() {
            return pw.name;
        }
    }
    if let Some(user) = vars::get("USER").filter(|u| !u.is_empty()) {
        return user;
    }
    // SAFETY: geteuid cannot fail.
    unsafe { libc::geteuid() }.to_string()
}

pub(super) fn user_domain_name() -> Result<String> {
    machine_name()
}

pub(super) fn user_interactive() -> bool {
    true
}

pub(super) fn system_directory() -> String {
    folder_path(SpecialFolder::System, SpecialFolderOption::None).unwrap_or_default()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn logical_drives() -> Result<Vec<String>> {
    let mounts = std::fs::read_to_string("/proc/self/mounts").map_err(Exception::from)?;
    let mut points = Vec::new();
    for line in mounts.lines() {
        if let Some(point) = line.split(' ').nth(1) {
            points.push(unescape_mount(point));
        }
    }
    Ok(points)
}

/// Undoes the `\ooo` octal escapes the kernel uses for spaces, tabs,
/// newlines and backslashes in `/proc/self/mounts`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn unescape_mount(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 4 <= bytes.len() && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b)) {
            let value = bytes[i + 1..i + 4].iter().fold(0u32, |acc, b| acc * 8 + u32::from(b - b'0'));
            if let Ok(byte) = u8::try_from(value) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(target_vendor = "apple", target_os = "freebsd", target_os = "dragonfly", target_os = "openbsd"))]
pub(super) fn logical_drives() -> Result<Vec<String>> {
    let mut mounts: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo points `mounts` at an internal array of `count`
    // entries, valid until the next call on this thread.
    let count = unsafe { libc::getmntinfo(&mut mounts, libc::MNT_NOWAIT) };
    if count <= 0 || mounts.is_null() {
        return Err(Exception::from(io::Error::last_os_error()));
    }
    // SAFETY: see above.
    let entries = unsafe { std::slice::from_raw_parts(mounts, count as usize) };
    Ok(entries
        .iter()
        // SAFETY: f_mntonname is NUL-terminated.
        .map(|e| unsafe { CStr::from_ptr(e.f_mntonname.as_ptr()) }.to_string_lossy().into_owned())
        .collect())
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "openbsd"
)))]
pub(super) fn logical_drives() -> Result<Vec<String>> {
    Err(Exception::with_default_message(crate::ExceptionKind::PlatformNotSupportedException))
}

/// `WorkingSet`: `VmRSS` from `/proc/self/status`.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn working_set() -> i64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse::<i64>().ok())
        .map_or(0, |kb| kb.saturating_mul(1024))
}

/// `WorkingSet`: `pti_resident_size` from `proc_pidinfo`.
#[cfg(target_os = "macos")]
pub(super) fn working_set() -> i64 {
    // SAFETY: info is plain data of the size passed.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        );
        if got == size { i64::try_from(info.pti_resident_size).unwrap_or(i64::MAX) } else { 0 }
    }
}

/// `WorkingSet` is not read on this platform.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
pub(super) fn working_set() -> i64 {
    0
}

/// `CpuUsage`: `getrusage(RUSAGE_SELF)`.
pub(super) fn cpu_usage() -> ProcessCpuUsage {
    // SAFETY: rusage is plain data; RUSAGE_SELF is always valid.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let ticks = |tv: libc::timeval| (tv.tv_sec.max(0) as u64) * 10_000_000 + (tv.tv_usec.max(0) as u64) * 10;
    super::cpu_usage_from_ticks(ticks(usage.ru_utime), ticks(usage.ru_stime))
}

// ---- GetFolderPath ------------------------------------------------------

fn readable(path: &str) -> bool {
    let Ok(c) = CString::new(path) else {
        return false;
    };
    // SAFETY: c is a valid NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 }
}

/// `GetFolderPathCore` from `Environment.GetFolderPathCore.Unix.cs`.
pub(super) fn folder_path(folder: SpecialFolder, option: SpecialFolderOption) -> Result<String> {
    let path = special_folder(folder).unwrap_or_default();
    if path.is_empty() || option == SpecialFolderOption::DoNotVerify || readable(&path) {
        return Ok(path);
    }
    if option == SpecialFolderOption::None {
        return Ok(String::new());
    }
    std::fs::create_dir_all(&path).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => {
            Exception::unauthorized_access(format!("Access to the path '{path}' is denied."))
        }
        _ => Exception::from(e),
    })?;
    Ok(path)
}

/// `Path.Combine` for an absolute `base` and relative parts.
fn combine(base: &str, parts: &[&str]) -> String {
    let mut out = base.to_owned();
    for part in parts {
        if !out.ends_with('/') {
            out.push('/');
        }
        out.push_str(part);
    }
    out
}

/// `PersistedFiles.GetHomeDirectory`: `$HOME`, else the passwd entry.
fn home_directory() -> String {
    if let Some(home) = vars::get("HOME").filter(|h| !h.is_empty()) {
        return home;
    }
    match passwd() {
        Some(pw) if !pw.dir.is_empty() => pw.dir,
        _ => "/".to_owned(),
    }
}

fn special_folder(folder: SpecialFolder) -> Option<String> {
    use SpecialFolder as F;
    match folder {
        F::CommonApplicationData => return Some("/usr/share".to_owned()),
        F::CommonTemplates => return Some("/usr/share/templates".to_owned()),
        #[cfg(target_vendor = "apple")]
        F::ProgramFiles => return Some("/Applications".to_owned()),
        #[cfg(target_vendor = "apple")]
        F::System => return Some("/System".to_owned()),
        _ => {}
    }
    let home = home_directory();
    match folder {
        F::UserProfile => Some(home),
        F::Templates => Some(read_xdg_directory(&home, "XDG_TEMPLATES_DIR", "Templates")),
        #[cfg(target_vendor = "apple")]
        F::Desktop | F::DesktopDirectory => Some(combine(&home, &["Desktop"])),
        #[cfg(target_vendor = "apple")]
        F::ApplicationData | F::LocalApplicationData => Some(combine(&home, &["Library", "Application Support"])),
        #[cfg(target_vendor = "apple")]
        F::Personal => Some(combine(&home, &["Documents"])),
        #[cfg(target_vendor = "apple")]
        F::MyMusic => Some(combine(&home, &["Music"])),
        #[cfg(target_vendor = "apple")]
        F::MyVideos => Some(combine(&home, &["Movies"])),
        #[cfg(target_vendor = "apple")]
        F::MyPictures => Some(combine(&home, &["Pictures"])),
        #[cfg(target_vendor = "apple")]
        F::Fonts => Some(combine(&home, &["Library", "Fonts"])),
        #[cfg(target_vendor = "apple")]
        F::Favorites => Some(combine(&home, &["Library", "Favorites"])),
        #[cfg(target_vendor = "apple")]
        F::InternetCache => Some(combine(&home, &["Library", "Caches"])),
        #[cfg(not(target_vendor = "apple"))]
        F::Desktop | F::DesktopDirectory => Some(read_xdg_directory(&home, "XDG_DESKTOP_DIR", "Desktop")),
        #[cfg(not(target_vendor = "apple"))]
        F::ApplicationData => Some(xdg_config(&home)),
        #[cfg(not(target_vendor = "apple"))]
        F::LocalApplicationData => Some(match vars::get("XDG_DATA_HOME") {
            Some(data) if data.starts_with('/') => data,
            _ => combine(&home, &[".local", "share"]),
        }),
        #[cfg(not(target_vendor = "apple"))]
        F::Personal => Some(read_xdg_directory(&home, "XDG_DOCUMENTS_DIR", "Documents")),
        #[cfg(not(target_vendor = "apple"))]
        F::MyMusic => Some(read_xdg_directory(&home, "XDG_MUSIC_DIR", "Music")),
        #[cfg(not(target_vendor = "apple"))]
        F::MyVideos => Some(read_xdg_directory(&home, "XDG_VIDEOS_DIR", "Videos")),
        #[cfg(not(target_vendor = "apple"))]
        F::MyPictures => Some(read_xdg_directory(&home, "XDG_PICTURES_DIR", "Pictures")),
        #[cfg(not(target_vendor = "apple"))]
        F::Fonts => Some(combine(&home, &[".fonts"])),
        _ => None,
    }
}

fn xdg_config(home: &str) -> String {
    match vars::get("XDG_CONFIG_HOME") {
        Some(config) if config.starts_with('/') => config,
        _ => combine(home, &[".config"]),
    }
}

/// `ReadXdgDirectory`: the `$KEY` environment variable if absolute, else the
/// `KEY="..."` line of `user-dirs.dirs`, else `home/fallback`.
pub(super) fn read_xdg_directory(home: &str, key: &str, fallback: &str) -> String {
    if let Some(path) = vars::get(key) {
        if path.starts_with('/') {
            return path;
        }
    }
    let user_dirs = combine(&xdg_config(home), &["user-dirs.dirs"]);
    if readable(&user_dirs) {
        if let Ok(content) = std::fs::read_to_string(&user_dirs) {
            if let Some(path) = parse_user_dirs(&content, home, key) {
                return path;
            }
        }
    }
    combine(home, &[fallback])
}

/// The line-matching loop of `ReadXdgDirectory`, index for index.
pub(super) fn parse_user_dirs(content: &str, home: &str, key: &str) -> Option<String> {
    const RELATIVE_TO_HOME: &str = "$HOME/";
    for line in content.lines() {
        let line: Vec<char> = line.chars().collect();
        let len = line.len();
        let skip_ws = |mut pos: usize| {
            while pos < len && line[pos].is_whitespace() {
                pos += 1;
            }
            pos
        };
        let starts_with = |pos: usize, s: &str| {
            let n = s.chars().count();
            pos + n <= len && line[pos..pos + n].iter().copied().eq(s.chars())
        };
        let mut pos = skip_ws(0);
        if pos >= len || !starts_with(pos, key) {
            continue;
        }
        pos = skip_ws(pos + key.chars().count());
        // 4 for `=""` and at least one char between the quotes.
        if pos + 4 >= len || line[pos] != '=' {
            continue;
        }
        pos = skip_ws(pos + 1);
        if pos + 3 >= len || line[pos] != '"' {
            continue;
        }
        pos += 1;
        let relative = starts_with(pos, RELATIVE_TO_HOME);
        if relative {
            pos += RELATIVE_TO_HOME.len();
        } else if line[pos] != '/' {
            continue;
        }
        let Some(end) = line[pos..].iter().position(|&c| c == '"').map(|i| i + pos) else {
            continue;
        };
        if end <= pos {
            continue;
        }
        let value: String = line[pos..end].iter().collect();
        return Some(if relative { combine(home, &[&value]) } else { value });
    }
    None
}
