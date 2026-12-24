//! Windows implementation, ported from `Environment.Windows.cs` and
//! `Environment.Variables.Windows.cs`.

use std::collections::HashMap;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, ERROR_ENVVAR_NOT_FOUND, ERROR_FILE_NOT_FOUND,
    ERROR_FILENAME_EXCED_RANGE, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
    FILETIME, GetLastError, HANDLE, SetLastError,
};
use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows_sys::Win32::Security::{
    GetTokenInformation, LookupAccountNameW, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Environment::{
    ExpandEnvironmentStringsW, FreeEnvironmentStringsW, GetEnvironmentStringsW, GetEnvironmentVariableW,
    SetEnvironmentVariableW,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_QWORD,
    REG_SZ, RegCloseKey, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemInfo, OSVERSIONINFOEXW, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, OpenProcessToken};
use windows_sys::Win32::System::WindowsProgramming::{GetComputerNameW, QueryUnbiasedInterruptTime};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_NORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE, WSF_VISIBLE,
};
use windows_sys::core::GUID;

use super::{ProcessCpuUsage, SpecialFolder, SpecialFolderOption};
use crate::{Exception, ExceptionKind, OperatingSystem, PlatformID, Result, Version};

pub(super) const NEW_LINE: &str = "\r\n";

/// A NUL-terminated UTF-16 copy of `s` (truncated at an embedded NUL by the
/// API that reads it, as with .NET's marshalling).
pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(s: &[u16]) -> String {
    String::from_utf16_lossy(s)
}

/// `GetExceptionForWin32Error` for the cases this module meets.
fn win32_error(code: u32) -> Exception {
    Exception::from(std::io::Error::from_raw_os_error(code as i32))
}

/// Calls a `(buffer, capacity) -> length` API that returns the required
/// capacity (including the NUL) when the buffer is too small, as most
/// string-returning Win32 functions do. `None` when it returns 0.
fn read_wide(initial: usize, mut call: impl FnMut(*mut u16, u32) -> u32) -> Option<Vec<u16>> {
    let mut buf = vec![0u16; initial];
    loop {
        let len = call(buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 {
            return None;
        }
        if len > buf.len() {
            buf.resize(len, 0);
            continue;
        }
        buf.truncate(len);
        return Some(buf);
    }
}

pub(super) fn processor_count() -> i32 {
    std::thread::available_parallelism().map_or(1, |n| i32::try_from(n.get()).unwrap_or(i32::MAX))
}

/// `IsPrivilegedProcessCore`: whether the process token is elevated.
pub(super) fn is_privileged_process() -> bool {
    // SAFETY: the token handle is closed before returning; elevation is
    // plain data of the size passed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

pub(super) fn get_variable(variable: &str) -> Option<String> {
    let name = wide(variable);
    let mut buf = vec![0u16; 128];
    loop {
        // A successful call does not reset the last error, and 0 is also
        // the length of an empty value, so clear it first.
        // SAFETY: SetLastError has no preconditions.
        unsafe { SetLastError(0) };
        // SAFETY: name is NUL-terminated; buf is writable for its length.
        let len = unsafe { GetEnvironmentVariableW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 {
            // 0 is both "not found" and "empty value".
            // SAFETY: GetLastError has no preconditions.
            return if unsafe { GetLastError() } == ERROR_ENVVAR_NOT_FOUND { None } else { Some(String::new()) };
        }
        if len > buf.len() {
            buf.resize(len, 0);
            continue;
        }
        return Some(from_wide(&buf[..len]));
    }
}

/// `SetEnvironmentVariableCore`.
pub(super) fn set_variable(variable: &str, value: Option<&str>) -> Result<()> {
    let name = wide(variable);
    let value = value.map(wide);
    let value_ptr = value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
    // SAFETY: both strings are NUL-terminated (or value is null).
    if unsafe { SetEnvironmentVariableW(name.as_ptr(), value_ptr) } != 0 {
        return Ok(());
    }
    // SAFETY: GetLastError has no preconditions.
    match unsafe { GetLastError() } {
        // Deleting a variable that does not exist.
        ERROR_ENVVAR_NOT_FOUND => Ok(()),
        ERROR_FILENAME_EXCED_RANGE => {
            Err(Exception::of_kind(ExceptionKind::ArgumentException, "Environment variable name or value is too long."))
        }
        code => Err(Exception::of_kind(
            ExceptionKind::ArgumentException,
            std::io::Error::from_raw_os_error(code as i32).to_string(),
        )),
    }
}

/// `GetEnvironmentVariables`: the process environment block. Entries whose
/// name is empty (the hidden `=C:=C:\dir` drive entries) are skipped.
pub(super) fn variables() -> HashMap<String, String> {
    let mut map = HashMap::new();
    // SAFETY: the block is a sequence of NUL-terminated strings ending with
    // an empty one, freed below.
    unsafe {
        let block = GetEnvironmentStringsW();
        if block.is_null() {
            return map;
        }
        let mut current = block;
        loop {
            let mut len = 0;
            while *current.add(len) != 0 {
                len += 1;
            }
            if len == 0 {
                break;
            }
            let entry = std::slice::from_raw_parts(current, len);
            if let Some(i) = entry.iter().position(|&c| c == u16::from(b'=')) {
                if i > 0 {
                    map.entry(from_wide(&entry[..i])).or_insert_with(|| from_wide(&entry[i + 1..]));
                }
            }
            current = current.add(len + 1);
        }
        FreeEnvironmentStringsW(block);
    }
    map
}

// ---- registry targets ---------------------------------------------------

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW.
        unsafe { RegCloseKey(self.0) };
    }
}

/// `OpenEnvironmentKeyIfExists`. `Ok(None)` when the key does not exist;
/// access denied is a `SecurityException`, as from `RegistryKey.OpenSubKey`.
fn open_environment_key(machine: bool, writable: bool) -> Result<Option<Key>> {
    let (root, path) = if machine {
        (HKEY_LOCAL_MACHINE, r"System\CurrentControlSet\Control\Session Manager\Environment")
    } else {
        (HKEY_CURRENT_USER, "Environment")
    };
    let path = wide(path);
    let access = if writable { KEY_QUERY_VALUE | KEY_SET_VALUE } else { KEY_QUERY_VALUE };
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: path is NUL-terminated; key receives the handle.
    match unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, access, &mut key) } {
        ERROR_SUCCESS => Ok(Some(Key(key))),
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_ACCESS_DENIED => {
            Err(Exception::of_kind(ExceptionKind::SecurityException, "Requested registry access is not allowed."))
        }
        code => Err(win32_error(code)),
    }
}

/// Reads one value as `RegistryKey.GetValue` would, converted to a string
/// the way `GetEnvironmentVariablesFromRegistry` calls `ToString()`:
/// `REG_EXPAND_SZ` is expanded, numbers are formatted, other types are
/// reported by their .NET type name.
fn value_to_string(kind: u32, data: &[u8]) -> Option<String> {
    let units = || -> Vec<u16> {
        let mut u: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if let Some(end) = u.iter().position(|&c| c == 0) {
            u.truncate(end);
        }
        u
    };
    match kind {
        REG_SZ => Some(from_wide(&units())),
        REG_EXPAND_SZ => Some(expand_environment_variables(&from_wide(&units()))),
        REG_DWORD if data.len() >= 4 => Some(i32::from_le_bytes([data[0], data[1], data[2], data[3]]).to_string()),
        REG_QWORD if data.len() >= 8 => {
            Some(i64::from_le_bytes(data[..8].try_into().unwrap_or([0; 8])).to_string())
        }
        7 /* REG_MULTI_SZ */ => Some("System.String[]".to_owned()),
        _ => Some("System.Byte[]".to_owned()),
    }
}

fn query_value(key: &Key, name: &[u16]) -> Option<(u32, Vec<u8>)> {
    let mut size = 0u32;
    let mut kind = 0u32;
    loop {
        let mut data = vec![0u8; size as usize];
        let ptr = if data.is_empty() { std::ptr::null_mut() } else { data.as_mut_ptr() };
        // SAFETY: name is NUL-terminated; data is writable for `size` bytes.
        let rc = unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut kind, ptr, &mut size) };
        match rc {
            ERROR_SUCCESS if !ptr.is_null() || size == 0 => {
                data.truncate(size as usize);
                return Some((kind, data));
            }
            ERROR_SUCCESS | ERROR_MORE_DATA => continue,
            _ => return None,
        }
    }
}

pub(super) fn registry_get(variable: &str, machine: bool) -> Option<String> {
    let key = open_environment_key(machine, false).ok().flatten()?;
    let (kind, data) = query_value(&key, &wide(variable))?;
    // `GetValue(variable) as string`: only string values.
    match kind {
        REG_SZ | REG_EXPAND_SZ => value_to_string(kind, &data),
        _ => None,
    }
}

pub(super) fn registry_variables(machine: bool) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(Some(key)) = open_environment_key(machine, false) else {
        return map;
    };
    let mut max_name = 0u32;
    // SAFETY: only the requested counters are written.
    let rc = unsafe {
        RegQueryInfoKeyW(
            key.0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut max_name,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return map;
    }
    let mut name = vec![0u16; max_name as usize + 1];
    let mut index = 0;
    loop {
        let mut len = name.len() as u32;
        // SAFETY: name is writable for `len` units; no data is requested.
        let rc = unsafe {
            RegEnumValueW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        match rc {
            ERROR_SUCCESS => {
                let mut z = name[..len as usize].to_vec();
                z.push(0);
                if let Some((kind, data)) = query_value(&key, &z) {
                    if let Some(value) = value_to_string(kind, &data) {
                        map.entry(from_wide(&name[..len as usize])).or_insert(value);
                    }
                }
                index += 1;
            }
            ERROR_MORE_DATA => {
                // A value was added with a longer name since we sized the buffer.
                let bigger = name.len() * 2;
                name.resize(bigger, 0);
            }
            ERROR_NO_MORE_ITEMS => break,
            _ => break,
        }
    }
    map
}

/// `SetEnvironmentVariableFromRegistry`.
pub(super) fn registry_set(variable: &str, value: Option<&str>, machine: bool) -> Result<()> {
    // User-wide variable names are limited to 255 UTF-16 units.
    if !machine && variable.encode_utf16().count() >= 255 {
        return Err(Exception::argument("variable", "Environment variable name or value is too long."));
    }
    if let Some(key) = open_environment_key(machine, true)? {
        let name = wide(variable);
        // SAFETY: name/data are NUL-terminated buffers of the sizes passed.
        let rc = unsafe {
            match value {
                None => match RegDeleteValueW(key.0, name.as_ptr()) {
                    ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                    rc => rc,
                },
                Some(value) => {
                    let data = wide(value);
                    RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
                }
            }
        };
        match rc {
            ERROR_SUCCESS => {}
            ERROR_ACCESS_DENIED => {
                return Err(Exception::unauthorized_access(format!(
                    "Access to the registry key '{variable}' is denied."
                )));
            }
            code => return Err(win32_error(code)),
        }
    }
    // Tell running applications (Explorer in particular) to reload.
    let lparam = wide("Environment");
    let mut result = 0usize;
    // SAFETY: lparam outlives the call, which times out after one second.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            lparam.as_ptr() as isize,
            SMTO_NORMAL,
            1000,
            &mut result,
        )
    };
    Ok(())
}

// ---- process and system information ------------------------------------

pub(super) fn command_line_args() -> Vec<String> {
    std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect()
}

/// `ExpandEnvironmentVariablesCore`: `ExpandEnvironmentStringsW`. Falls back
/// to the portable `%NAME%` algorithm if the API fails (inputs longer than
/// 32K characters), where .NET would throw.
pub(super) fn expand_environment_variables(name: &str) -> String {
    let src = wide(name);
    // SAFETY: src is NUL-terminated; the buffer is writable for its length.
    match read_wide(128, |buf, cap| unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf, cap) }) {
        Some(mut out) => {
            // The returned length includes the terminating NUL.
            out.pop();
            from_wide(&out)
        }
        None => super::expand_percent(name, get_variable),
    }
}

pub(super) fn process_id() -> i32 {
    std::process::id() as i32
}

pub(super) fn process_path() -> Option<String> {
    std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned())
}

#[cfg(target_pointer_width = "64")]
pub(super) fn is_64bit_os_when_32bit_process() -> bool {
    false
}

#[cfg(not(target_pointer_width = "64"))]
pub(super) fn is_64bit_os_when_32bit_process() -> bool {
    use windows_sys::Win32::System::Threading::IsWow64Process;
    let mut wow64 = 0;
    // SAFETY: the pseudo-handle is always valid.
    unsafe { IsWow64Process(GetCurrentProcess(), &mut wow64) != 0 && wow64 != 0 }
}

/// `GetOSVersion`: `RtlGetVersion`, which, unlike `GetVersionEx`, is not
/// subject to the application-manifest compatibility shim.
pub(super) fn os_version() -> OperatingSystem {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    // SAFETY: OSVERSIONINFOEXW is plain data; its size field is set as required.
    let info = unsafe {
        let mut info: OSVERSIONINFOEXW = std::mem::zeroed();
        info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOEXW>() as u32;
        if RtlGetVersion((&mut info as *mut OSVERSIONINFOEXW).cast()) != 0 {
            return OperatingSystem::new(PlatformID::Win32NT, Version::from_parts(0, 0, 0, 0));
        }
        info
    };
    let version =
        Version::from_parts(info.dwMajorVersion as i32, info.dwMinorVersion as i32, info.dwBuildNumber as i32, 0);
    let csd = &info.szCSDVersion;
    let end = csd.iter().position(|&c| c == 0).unwrap_or(csd.len());
    if end > 0 {
        OperatingSystem::with_service_pack(PlatformID::Win32NT, version, from_wide(&csd[..end]))
    } else {
        OperatingSystem::new(PlatformID::Win32NT, version)
    }
}

pub(super) fn system_page_size() -> i32 {
    // SAFETY: SYSTEM_INFO is plain data filled by the call.
    unsafe {
        let mut info: SYSTEM_INFO = std::mem::zeroed();
        GetSystemInfo(&mut info);
        info.dwPageSize as i32
    }
}

/// `TickCount64`: `QueryUnbiasedInterruptTime` (excludes sleep) in ms.
pub(super) fn tick_count64() -> i64 {
    let mut time = 0u64;
    // SAFETY: time is a valid out pointer.
    unsafe { QueryUnbiasedInterruptTime(&mut time) };
    (time / 10_000) as i64
}

/// `MachineName`: `GetComputerNameW`.
pub(super) fn machine_name() -> Result<String> {
    let mut buf = vec![0u16; 64];
    loop {
        let mut len = buf.len() as u32;
        // SAFETY: buf is writable for `len` units.
        if unsafe { GetComputerNameW(buf.as_mut_ptr(), &mut len) } != 0 {
            return Ok(from_wide(&buf[..len as usize]));
        }
        // SAFETY: GetLastError has no preconditions.
        if unsafe { GetLastError() } == ERROR_BUFFER_OVERFLOW && (len as usize) > buf.len() {
            buf.resize(len as usize, 0);
            continue;
        }
        return Err(Exception::invalid_operation("Computer name could not be obtained."));
    }
}

/// `GetUserNameExW(NameSamCompatible)`: `DOMAIN\user`, or empty on failure.
fn sam_compatible_name() -> Vec<u16> {
    let mut buf = vec![0u16; 40];
    loop {
        let mut size = buf.len() as u32;
        // SAFETY: buf is writable for `size` units.
        if unsafe { GetUserNameExW(NameSamCompatible, buf.as_mut_ptr(), &mut size) } {
            buf.truncate(size as usize);
            return buf;
        }
        // SAFETY: GetLastError has no preconditions.
        if unsafe { GetLastError() } == ERROR_MORE_DATA && (size as usize) > buf.len() {
            buf.resize(size as usize, 0);
            continue;
        }
        return Vec::new();
    }
}

pub(super) fn user_name() -> String {
    let name = sam_compatible_name();
    let start = name.iter().position(|&c| c == u16::from(b'\\')).map_or(0, |i| i + 1);
    from_wide(&name[start..])
}

pub(super) fn user_domain_name() -> Result<String> {
    let mut name = sam_compatible_name();
    if let Some(i) = name.iter().position(|&c| c == u16::from(b'\\')) {
        return Ok(from_wide(&name[..i]));
    }
    name.push(0);
    let mut domain = vec![0u16; 64];
    let mut sid = vec![0u8; 68];
    loop {
        let mut domain_len = domain.len() as u32;
        let mut sid_len = sid.len() as u32;
        let mut sid_use = 0;
        // SAFETY: all buffers are writable for the lengths passed.
        let ok = unsafe {
            LookupAccountNameW(
                std::ptr::null(),
                name.as_ptr(),
                sid.as_mut_ptr().cast(),
                &mut sid_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut sid_use,
            )
        };
        if ok != 0 {
            return Ok(from_wide(&domain[..domain_len as usize]));
        }
        // SAFETY: GetLastError has no preconditions.
        let error = unsafe { GetLastError() };
        if error != ERROR_INSUFFICIENT_BUFFER {
            return Err(Exception::invalid_operation(std::io::Error::from_raw_os_error(error as i32).to_string()));
        }
        domain.resize((domain_len as usize).max(domain.len()), 0);
        sid.resize((sid_len as usize).max(sid.len()), 0);
    }
}

/// `UserInteractive`: whether the window station is visible.
pub(super) fn user_interactive() -> bool {
    // SAFETY: flags is plain data of the size passed.
    unsafe {
        let station = GetProcessWindowStation();
        if !station.is_null() {
            let mut flags: USEROBJECTFLAGS = std::mem::zeroed();
            let mut needed = 0u32;
            if GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                (&mut flags as *mut USEROBJECTFLAGS).cast(),
                std::mem::size_of::<USEROBJECTFLAGS>() as u32,
                &mut needed,
            ) != 0
            {
                return flags.dwFlags & WSF_VISIBLE as u32 != 0;
            }
        }
        true
    }
}

pub(super) fn system_directory() -> String {
    static DIR: OnceLock<String> = OnceLock::new();
    DIR.get_or_init(|| {
        // SAFETY: the buffer is writable for its length.
        read_wide(32, |buf, cap| unsafe { GetSystemDirectoryW(buf, cap) }).map(|d| from_wide(&d)).unwrap_or_default()
    })
    .clone()
}

/// `GetLogicalDrives`: `"C:\"` for each bit of the drive mask.
pub(super) fn logical_drives() -> Result<Vec<String>> {
    // SAFETY: no preconditions.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        // SAFETY: GetLastError has no preconditions.
        return Err(win32_error(unsafe { GetLastError() }));
    }
    Ok((0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", char::from(b'A' + i))).collect())
}

pub(super) fn working_set() -> i64 {
    // SAFETY: counters is plain data of the size passed.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) == 0 {
            return 0;
        }
        counters.WorkingSetSize as i64
    }
}

pub(super) fn cpu_usage() -> ProcessCpuUsage {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the pseudo-handle is valid; all out pointers are valid.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return ProcessCpuUsage::default();
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    super::cpu_usage_from_ticks(ticks(user), ticks(kernel))
}

// ---- GetFolderPath ------------------------------------------------------

/// `GetFolderPathCore`: `SHGetKnownFolderPath`, with the .NET environment
/// variable fallbacks for the folders that have one.
pub(super) fn folder_path(folder: SpecialFolder, option: SpecialFolderOption) -> Result<String> {
    use SpecialFolder as F;
    let (id, fallback): (&GUID, Option<&str>) = match folder {
        F::System => return Ok(system_directory()),
        F::ApplicationData => (&FOLDERID_RoamingAppData, Some("APPDATA")),
        F::CommonApplicationData => (&FOLDERID_ProgramData, Some("ProgramData")),
        F::LocalApplicationData => (&FOLDERID_LocalAppData, Some("LOCALAPPDATA")),
        F::Cookies => (&FOLDERID_Cookies, None),
        F::Desktop | F::DesktopDirectory => (&FOLDERID_Desktop, None),
        F::Favorites => (&FOLDERID_Favorites, None),
        F::History => (&FOLDERID_History, None),
        F::InternetCache => (&FOLDERID_InternetCache, None),
        F::Programs => (&FOLDERID_Programs, None),
        F::MyComputer => (&FOLDERID_ComputerFolder, None),
        F::MyMusic => (&FOLDERID_Music, None),
        F::MyPictures => (&FOLDERID_Pictures, None),
        F::MyVideos => (&FOLDERID_Videos, None),
        F::Recent => (&FOLDERID_Recent, None),
        F::SendTo => (&FOLDERID_SendTo, None),
        F::StartMenu => (&FOLDERID_StartMenu, None),
        F::Startup => (&FOLDERID_Startup, None),
        F::Templates => (&FOLDERID_Templates, None),
        F::Personal => (&FOLDERID_Documents, None),
        F::ProgramFiles => (&FOLDERID_ProgramFiles, Some("ProgramFiles")),
        F::CommonProgramFiles => (&FOLDERID_ProgramFilesCommon, Some("CommonProgramFiles")),
        F::AdminTools => (&FOLDERID_AdminTools, None),
        F::CDBurning => (&FOLDERID_CDBurning, None),
        F::CommonAdminTools => (&FOLDERID_CommonAdminTools, None),
        F::CommonDocuments => (&FOLDERID_PublicDocuments, None),
        F::CommonMusic => (&FOLDERID_PublicMusic, None),
        F::CommonOemLinks => (&FOLDERID_CommonOEMLinks, None),
        F::CommonPictures => (&FOLDERID_PublicPictures, None),
        F::CommonStartMenu => (&FOLDERID_CommonStartMenu, None),
        F::CommonPrograms => (&FOLDERID_CommonPrograms, None),
        F::CommonStartup => (&FOLDERID_CommonStartup, None),
        F::CommonDesktopDirectory => (&FOLDERID_PublicDesktop, None),
        F::CommonTemplates => (&FOLDERID_CommonTemplates, None),
        F::CommonVideos => (&FOLDERID_PublicVideos, None),
        F::Fonts => (&FOLDERID_Fonts, None),
        F::NetworkShortcuts => (&FOLDERID_NetHood, None),
        F::PrinterShortcuts => (&FOLDERID_PrintersFolder, None),
        F::UserProfile => (&FOLDERID_Profile, Some("USERPROFILE")),
        F::CommonProgramFilesX86 => (&FOLDERID_ProgramFilesCommonX86, Some("CommonProgramFiles(x86)")),
        F::ProgramFilesX86 => (&FOLDERID_ProgramFilesX86, Some("ProgramFiles(x86)")),
        F::Resources => (&FOLDERID_ResourceDir, None),
        F::LocalizedResources => (&FOLDERID_LocalizedResourcesDir, None),
        F::SystemX86 => (&FOLDERID_SystemX86, None),
        F::Windows => (&FOLDERID_Windows, Some("windir")),
    };
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: id is a valid GUID; the returned buffer is freed with
    // CoTaskMemFree whether or not the call succeeded, as documented.
    let result = unsafe {
        let hr = SHGetKnownFolderPath(id, option as i32 as u32, std::ptr::null_mut(), &mut path);
        let result = if hr == 0 && !path.is_null() {
            let mut len = 0;
            while *path.add(len) != 0 {
                len += 1;
            }
            Some(from_wide(std::slice::from_raw_parts(path, len)))
        } else {
            None
        };
        CoTaskMemFree(path as *const core::ffi::c_void);
        result
    };
    Ok(match result {
        Some(path) => path,
        None => fallback.and_then(get_variable).unwrap_or_default(),
    })
}
