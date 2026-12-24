//! `System.Environment` and its nested types.
//!
//! Ported from the .NET 11 `System.Private.CoreLib` sources (`Environment*.cs`,
//! `PasteArguments*.cs`, MIT licensed; see `THIRD-PARTY-NOTICES.md`).

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::{Exception, OperatingSystem, Result, TimeSpan, Version};

mod paste;
#[cfg(not(windows))]
mod vars;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;
#[cfg(all(windows, target_env = "msvc"))]
mod windows_symbols;

#[cfg(not(any(unix, windows)))]
mod other;
#[cfg(not(any(unix, windows)))]
use other as sys;

#[cfg(test)]
mod tests;

/// `System.Environment`: information about, and means to manipulate, the
/// current process and platform.
///
/// Every member is an associated function, as in .NET (`Environment` is a
/// static class):
///
/// ```
/// use rustnet_system::{Environment, SpecialFolder};
///
/// Environment::set_environment_variable("RUSTNET_DOC_GREETING", Some("hello"))?;
/// assert_eq!(Environment::get_environment_variable("RUSTNET_DOC_GREETING").as_deref(), Some("hello"));
/// assert_eq!(Environment::expand_environment_variables("%RUSTNET_DOC_GREETING%, world"), "hello, world");
///
/// assert!(Environment::processor_count() >= 1);
/// let _home = Environment::get_folder_path(SpecialFolder::UserProfile);
/// println!("{} on {}", Environment::user_name(), Environment::os_version());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// # Environment variables on Unix
///
/// As in .NET, the first call to [`set_environment_variable`] takes a
/// private copy of the process environment, and every later read and write
/// goes to that copy. The real
/// environment of the process (`environ`) is never modified, because
/// `setenv` is not thread-safe (it is why `std::env::set_var` is `unsafe`).
/// So `std::env::var` does not see variables set here; read them with
/// [`get_environment_variable`], and hand them to child processes with
/// `Command::new(..).env_clear().envs(Environment::get_environment_variables())`.
/// On Windows the process environment block is updated directly, which is
/// thread-safe there, so `std::env::var` sees the change too.
///
/// [`set_environment_variable`]: Environment::set_environment_variable
/// [`get_environment_variable`]: Environment::get_environment_variable
#[derive(Debug, Clone, Copy)]
pub struct Environment;

/// `Environment.SpecialFolder`: the system special folders that
/// [`Environment::get_folder_path`] can locate.
///
/// The discriminants are the Windows `CSIDL` values, as in .NET.
/// `MyDocuments` is an alias for [`SpecialFolder::Personal`], as in .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
pub enum SpecialFolder {
    /// The common repository for application-specific data of the current roaming user.
    ApplicationData = 0x001a,
    /// The repository for application-specific data shared by all users.
    CommonApplicationData = 0x0023,
    /// The repository for application-specific data of the current non-roaming user.
    LocalApplicationData = 0x001c,
    /// Internet cookies.
    Cookies = 0x0021,
    /// The logical desktop, rather than the physical file system location.
    Desktop = 0x0000,
    /// The user's favorite items.
    Favorites = 0x0006,
    /// Internet history items.
    History = 0x0022,
    /// Temporary internet files.
    InternetCache = 0x0020,
    /// The user's program groups.
    Programs = 0x0002,
    /// The "My Computer" folder (always empty: it is a virtual folder).
    MyComputer = 0x0011,
    /// The "My Music" folder.
    MyMusic = 0x000d,
    /// The "My Pictures" folder.
    MyPictures = 0x0027,
    /// The "My Videos" folder.
    MyVideos = 0x000e,
    /// The user's most recently used documents.
    Recent = 0x0008,
    /// The "Send To" menu items.
    SendTo = 0x0009,
    /// The Start menu items.
    StartMenu = 0x000b,
    /// The user's Startup program group.
    Startup = 0x0007,
    /// The System directory.
    System = 0x0025,
    /// Document templates.
    Templates = 0x0015,
    /// The directory that physically stores the files on the desktop.
    DesktopDirectory = 0x0010,
    /// The "My Documents" folder (also [`SpecialFolder::MyDocuments`]).
    Personal = 0x0005,
    /// The program files directory.
    ProgramFiles = 0x0026,
    /// Components shared across applications.
    CommonProgramFiles = 0x002b,
    /// The user's administrative tools.
    AdminTools = 0x0030,
    /// The staging area for files waiting to be written to a CD.
    CDBurning = 0x003b,
    /// Administrative tools for all users.
    CommonAdminTools = 0x002f,
    /// Documents common to all users.
    CommonDocuments = 0x002e,
    /// Music common to all users.
    CommonMusic = 0x0035,
    /// Links to OEM-specific applications for all users.
    CommonOemLinks = 0x003a,
    /// Pictures common to all users.
    CommonPictures = 0x0036,
    /// Start menu items common to all users.
    CommonStartMenu = 0x0016,
    /// Program groups common to all users.
    CommonPrograms = 0x0017,
    /// Startup programs common to all users.
    CommonStartup = 0x0018,
    /// Desktop files common to all users.
    CommonDesktopDirectory = 0x0019,
    /// Templates common to all users.
    CommonTemplates = 0x002d,
    /// Videos common to all users.
    CommonVideos = 0x0037,
    /// Fonts.
    Fonts = 0x0014,
    /// Network shortcuts ("My Network Places").
    NetworkShortcuts = 0x0013,
    /// Printer shortcuts.
    PrinterShortcuts = 0x001b,
    /// The user's profile (home) directory.
    UserProfile = 0x0028,
    /// The x86 common program files directory on a 64-bit system.
    CommonProgramFilesX86 = 0x002c,
    /// The x86 program files directory on a 64-bit system.
    ProgramFilesX86 = 0x002a,
    /// The resources directory.
    Resources = 0x0038,
    /// The localized resources directory.
    LocalizedResources = 0x0039,
    /// The x86 System directory.
    SystemX86 = 0x0029,
    /// The Windows directory (`%windir%`).
    Windows = 0x0024,
}

#[allow(non_upper_case_globals)]
impl SpecialFolder {
    /// `SpecialFolder.MyDocuments`: the same folder as [`SpecialFolder::Personal`].
    pub const MyDocuments: SpecialFolder = SpecialFolder::Personal;

    /// Every distinct value, in declaration order (`MyDocuments` is
    /// [`Personal`](SpecialFolder::Personal)).
    pub const ALL: [SpecialFolder; 46] = {
        use SpecialFolder::*;
        [
            ApplicationData,
            CommonApplicationData,
            LocalApplicationData,
            Cookies,
            Desktop,
            Favorites,
            History,
            InternetCache,
            Programs,
            MyComputer,
            MyMusic,
            MyPictures,
            MyVideos,
            Recent,
            SendTo,
            StartMenu,
            Startup,
            System,
            Templates,
            DesktopDirectory,
            Personal,
            ProgramFiles,
            CommonProgramFiles,
            AdminTools,
            CDBurning,
            CommonAdminTools,
            CommonDocuments,
            CommonMusic,
            CommonOemLinks,
            CommonPictures,
            CommonStartMenu,
            CommonPrograms,
            CommonStartup,
            CommonDesktopDirectory,
            CommonTemplates,
            CommonVideos,
            Fonts,
            NetworkShortcuts,
            PrinterShortcuts,
            UserProfile,
            CommonProgramFilesX86,
            ProgramFilesX86,
            Resources,
            LocalizedResources,
            SystemX86,
            Windows,
        ]
    };
}

impl fmt::Display for SpecialFolder {
    /// The .NET enum name (`Personal` for [`SpecialFolder::MyDocuments`],
    /// as `Enum.ToString` picks the first declared name).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// `Environment.SpecialFolderOption`: how [`Environment::get_folder_path_with_option`]
/// treats a folder that does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum SpecialFolderOption {
    /// Return the path only if the folder exists, else an empty string.
    #[default]
    None = 0,
    /// Create the folder if it does not exist.
    Create = 0x8000,
    /// Return the path without checking that the folder exists.
    DoNotVerify = 0x4000,
}

impl fmt::Display for SpecialFolderOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// `System.EnvironmentVariableTarget`: where an environment variable is
/// stored.
///
/// `User` and `Machine` are the Windows registry; on other platforms they
/// hold no variables and setting one does nothing, as in .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum EnvironmentVariableTarget {
    /// The environment block of the current process.
    #[default]
    Process = 0,
    /// `HKEY_CURRENT_USER\Environment` (Windows only).
    User = 1,
    /// `HKEY_LOCAL_MACHINE\System\CurrentControlSet\Control\Session Manager\Environment` (Windows only).
    Machine = 2,
}

impl fmt::Display for EnvironmentVariableTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// `Environment.ProcessCpuUsage`: the processor time used by the current
/// process, from [`Environment::cpu_usage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ProcessCpuUsage {
    user_time: TimeSpan,
    privileged_time: TimeSpan,
}

impl ProcessCpuUsage {
    /// `UserTime`: time spent running application code.
    pub const fn user_time(&self) -> TimeSpan {
        self.user_time
    }

    /// `PrivilegedTime`: time spent running operating-system (kernel) code.
    pub const fn privileged_time(&self) -> TimeSpan {
        self.privileged_time
    }

    /// `TotalTime`: `user_time() + privileged_time()`.
    pub fn total_time(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.user_time.ticks().saturating_add(self.privileged_time.ticks()))
    }
}

/// Builds a [`ProcessCpuUsage`] from user and kernel times in 100 ns ticks.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
pub(crate) fn cpu_usage_from_ticks(user: u64, kernel: u64) -> ProcessCpuUsage {
    let clamp = |t: u64| TimeSpan::from_ticks(t.min(i64::MAX as u64) as i64);
    ProcessCpuUsage { user_time: clamp(user), privileged_time: clamp(kernel) }
}

static EXIT_CODE: AtomicI32 = AtomicI32::new(0);
static NEXT_THREAD_ID: AtomicI32 = AtomicI32::new(1);

thread_local! {
    static MANAGED_THREAD_ID: i32 = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
}

impl Environment {
    /// `Environment.NewLine`: `"\r\n"` on Windows, `"\n"` elsewhere.
    pub const NEW_LINE: &'static str = sys::NEW_LINE;

    /// `Environment.NewLine`: `"\r\n"` on Windows, `"\n"` elsewhere.
    pub const fn new_line() -> &'static str {
        sys::NEW_LINE
    }

    /// `Environment.ProcessorCount`: the number of processors available to
    /// the process, honouring CPU affinity and (on Linux) cgroup quotas.
    /// Read once and cached, as in .NET.
    pub fn processor_count() -> i32 {
        static COUNT: OnceLock<i32> = OnceLock::new();
        *COUNT.get_or_init(sys::processor_count)
    }

    /// `Environment.IsPrivilegedProcess`: whether the process runs elevated
    /// (as root on Unix, with an elevated token on Windows). Cached.
    pub fn is_privileged_process() -> bool {
        static PRIVILEGED: OnceLock<bool> = OnceLock::new();
        *PRIVILEGED.get_or_init(sys::is_privileged_process)
    }

    /// `Environment.HasShutdownStarted`: always `false`, as in .NET Core.
    pub const fn has_shutdown_started() -> bool {
        false
    }

    /// `Environment.GetEnvironmentVariable(variable)`: the value of a
    /// process environment variable, or `None` if it is not set.
    ///
    /// Names are case-sensitive on Unix and case-insensitive on Windows.
    pub fn get_environment_variable(variable: &str) -> Option<String> {
        sys::get_variable(variable)
    }

    /// `Environment.GetEnvironmentVariable(variable, target)`.
    pub fn get_environment_variable_with_target(variable: &str, target: EnvironmentVariableTarget) -> Option<String> {
        match target {
            EnvironmentVariableTarget::Process => Self::get_environment_variable(variable),
            EnvironmentVariableTarget::User => sys::registry_get(variable, false),
            EnvironmentVariableTarget::Machine => sys::registry_get(variable, true),
        }
    }

    /// `Environment.GetEnvironmentVariables()`: a snapshot of every process
    /// environment variable.
    pub fn get_environment_variables() -> HashMap<String, String> {
        sys::variables()
    }

    /// `Environment.GetEnvironmentVariables(target)`.
    pub fn get_environment_variables_with_target(target: EnvironmentVariableTarget) -> HashMap<String, String> {
        match target {
            EnvironmentVariableTarget::Process => Self::get_environment_variables(),
            EnvironmentVariableTarget::User => sys::registry_variables(false),
            EnvironmentVariableTarget::Machine => sys::registry_variables(true),
        }
    }

    /// `Environment.SetEnvironmentVariable(variable, value)`: creates or
    /// changes a process environment variable, or deletes it when `value` is
    /// `None`. `Some("")` stores an empty value, as since .NET 9.
    ///
    /// Fails with `ArgumentException` if `variable` is empty, starts with
    /// `'\0'` or contains `'='`. See the [type docs](Environment) for how
    /// this interacts with `std::env` on Unix.
    pub fn set_environment_variable(variable: &str, value: Option<&str>) -> Result<()> {
        validate_variable(variable)?;
        sys::set_variable(variable, value)
    }

    /// `Environment.SetEnvironmentVariable(variable, value, target)`.
    ///
    /// The `User` and `Machine` targets write the Windows registry and
    /// broadcast `WM_SETTINGCHANGE`; elsewhere they do nothing, as in .NET.
    pub fn set_environment_variable_with_target(
        variable: &str,
        value: Option<&str>,
        target: EnvironmentVariableTarget,
    ) -> Result<()> {
        validate_variable(variable)?;
        match target {
            EnvironmentVariableTarget::Process => sys::set_variable(variable, value),
            EnvironmentVariableTarget::User => sys::registry_set(variable, value, false),
            EnvironmentVariableTarget::Machine => sys::registry_set(variable, value, true),
        }
    }

    /// `Environment.GetCommandLineArgs()`: the program name followed by the
    /// command-line arguments (`std::env::args_os`, decoded lossily).
    pub fn get_command_line_args() -> Vec<String> {
        sys::command_line_args()
    }

    /// `Environment.CommandLine`: the command line, re-quoted from
    /// [`get_command_line_args`](Environment::get_command_line_args) with the
    /// .NET `PasteArguments` rules.
    pub fn command_line() -> String {
        paste::paste(&Self::get_command_line_args(), cfg!(windows))
    }

    /// `Environment.CurrentDirectory` (get): the fully qualified current
    /// working directory.
    pub fn current_directory() -> Result<String> {
        match std::env::current_dir() {
            Ok(path) => Ok(path.to_string_lossy().into_owned()),
            Err(e) => Err(Exception::from(e)),
        }
    }

    /// `Environment.CurrentDirectory` (set). Fails with `ArgumentException`
    /// for an empty path, `DirectoryNotFoundException` if it does not exist,
    /// `UnauthorizedAccessException` if it cannot be entered.
    pub fn set_current_directory(value: &str) -> Result<()> {
        if value.is_empty() {
            return Err(Exception::argument("value", "The value cannot be an empty string."));
        }
        std::env::set_current_dir(value).map_err(|e| directory_error(e, value))
    }

    /// `Environment.ExpandEnvironmentVariables(name)`: replaces each
    /// `%NAME%` with the value of that environment variable. References to
    /// unset variables are left as they are.
    pub fn expand_environment_variables(name: &str) -> String {
        if name.is_empty() {
            return String::new();
        }
        sys::expand_environment_variables(name)
    }

    /// `Environment.GetFolderPath(folder)`: the path of a special folder, or
    /// an empty string if the folder does not exist or has no meaning on
    /// this platform.
    pub fn get_folder_path(folder: SpecialFolder) -> String {
        // `None` never creates a directory, so it cannot fail.
        sys::folder_path(folder, SpecialFolderOption::None).unwrap_or_default()
    }

    /// `Environment.GetFolderPath(folder, option)`. With
    /// [`SpecialFolderOption::Create`] the folder is created when missing,
    /// which can fail with the usual IO exceptions.
    pub fn get_folder_path_with_option(folder: SpecialFolder, option: SpecialFolderOption) -> Result<String> {
        sys::folder_path(folder, option)
    }

    /// `Environment.ProcessId`.
    pub fn process_id() -> i32 {
        static ID: OnceLock<i32> = OnceLock::new();
        *ID.get_or_init(sys::process_id)
    }

    /// `Environment.ProcessPath`: the full path of the executable that
    /// started the process, with symbolic links resolved on Unix, or `None`
    /// if it cannot be determined. Cached.
    pub fn process_path() -> Option<&'static str> {
        static PATH: OnceLock<Option<String>> = OnceLock::new();
        PATH.get_or_init(sys::process_path).as_deref()
    }

    /// `Environment.Is64BitProcess`.
    pub const fn is_64bit_process() -> bool {
        cfg!(target_pointer_width = "64")
    }

    /// `Environment.Is64BitOperatingSystem`: also `true` for a 32-bit process
    /// under WOW64 on 64-bit Windows.
    pub fn is_64bit_operating_system() -> bool {
        Self::is_64bit_process() || sys::is_64bit_os_when_32bit_process()
    }

    /// `Environment.OSVersion`: the platform and version of the operating
    /// system (the kernel release on Unix, `RtlGetVersion` on Windows, the
    /// product version on macOS). Cached.
    pub fn os_version() -> &'static OperatingSystem {
        static OS: OnceLock<OperatingSystem> = OnceLock::new();
        OS.get_or_init(sys::os_version)
    }

    /// `Environment.StackTrace`: the current call stack, captured whatever
    /// `RUST_BACKTRACE` says.
    #[inline(never)]
    pub fn stack_trace() -> String {
        #[cfg(all(windows, target_env = "msvc"))]
        windows_symbols::prepare();
        std::backtrace::Backtrace::force_capture().to_string()
    }

    /// `Environment.SystemPageSize`: the memory page size in bytes. Cached.
    pub fn system_page_size() -> i32 {
        static SIZE: OnceLock<i32> = OnceLock::new();
        *SIZE.get_or_init(sys::system_page_size)
    }

    /// `Environment.TickCount`: milliseconds since the system started,
    /// truncated to 32 bits (wraps every 49.7 days).
    pub fn tick_count() -> i32 {
        Self::tick_count64() as i32
    }

    /// `Environment.TickCount64`: milliseconds since the system started
    /// (monotonic; on Windows it excludes time spent asleep, as in .NET).
    pub fn tick_count64() -> i64 {
        sys::tick_count64()
    }

    /// `Environment.MachineName`: the NetBIOS name of the computer (Windows)
    /// or the host name up to the first `'.'` (elsewhere).
    pub fn machine_name() -> Result<String> {
        sys::machine_name()
    }

    /// `Environment.UserName`: the name of the user the process runs as.
    pub fn user_name() -> String {
        sys::user_name()
    }

    /// `Environment.UserDomainName`: the user's network domain on Windows,
    /// the machine name elsewhere.
    pub fn user_domain_name() -> Result<String> {
        sys::user_domain_name()
    }

    /// `Environment.UserInteractive`: `false` only for a Windows service
    /// running without a visible window station.
    pub fn user_interactive() -> bool {
        sys::user_interactive()
    }

    /// `Environment.SystemDirectory`: `C:\Windows\system32` on Windows,
    /// `/System` on macOS, and empty on other Unix systems.
    pub fn system_directory() -> String {
        sys::system_directory()
    }

    /// `Environment.GetLogicalDrives()`: the drive roots (`C:\`) on Windows,
    /// the mount points elsewhere.
    pub fn get_logical_drives() -> Result<Vec<String>> {
        sys::logical_drives()
    }

    /// `Environment.WorkingSet`: the resident memory of the process in
    /// bytes, or `0` if it cannot be read.
    pub fn working_set() -> i64 {
        sys::working_set()
    }

    /// `Environment.CpuUsage`: the processor time used by the process so far.
    pub fn cpu_usage() -> ProcessCpuUsage {
        sys::cpu_usage()
    }

    /// `Environment.Version`: the version of the runtime, which for rustnet
    /// is the version of this crate.
    pub fn version() -> Version {
        static VERSION: OnceLock<Version> = OnceLock::new();
        *VERSION.get_or_init(|| {
            let parse = |s: &str| s.parse::<i32>().unwrap_or(0);
            Version::from_parts(
                parse(env!("CARGO_PKG_VERSION_MAJOR")),
                parse(env!("CARGO_PKG_VERSION_MINOR")),
                parse(env!("CARGO_PKG_VERSION_PATCH")),
                -1,
            )
        })
    }

    /// `Environment.CurrentManagedThreadId`: a small positive id, unique for
    /// the life of the process, assigned to each thread the first time it
    /// asks (so the main thread is `1` only if it asks first).
    pub fn current_managed_thread_id() -> i32 {
        MANAGED_THREAD_ID.with(|id| *id)
    }

    /// `Environment.ExitCode` (get): the code [`exit_with_exit_code`]
    /// passes to the operating system.
    ///
    /// Rust cannot apply it when `main` returns, so either return
    /// `std::process::ExitCode::from(Environment::exit_code() as u8)` from
    /// `main` or end with [`Environment::exit_with_exit_code`].
    ///
    /// [`exit_with_exit_code`]: Environment::exit_with_exit_code
    pub fn exit_code() -> i32 {
        EXIT_CODE.load(Ordering::Relaxed)
    }

    /// `Environment.ExitCode` (set).
    pub fn set_exit_code(value: i32) {
        EXIT_CODE.store(value, Ordering::Relaxed);
    }

    /// `Environment.Exit(exitCode)`: ends the process with `exit_code`.
    ///
    /// Like `std::process::exit`, destructors of live values on any stack
    /// do not run.
    pub fn exit(exit_code: i32) -> ! {
        std::process::exit(exit_code)
    }

    /// Ends the process with the code last stored by
    /// [`set_exit_code`](Environment::set_exit_code), as a .NET program does
    /// when a `void Main` returns.
    pub fn exit_with_exit_code() -> ! {
        std::process::exit(Self::exit_code())
    }

    /// `Environment.FailFast(message)`: writes `message` to standard error
    /// and aborts the process immediately, without unwinding.
    pub fn fail_fast(message: &str) -> ! {
        eprintln!("Process terminated. {message}");
        std::process::abort()
    }
}

/// `ValidateVariable` from `Environment.cs`.
fn validate_variable(variable: &str) -> Result<()> {
    if variable.is_empty() {
        return Err(Exception::argument("variable", "The value cannot be an empty string."));
    }
    if variable.starts_with('\0') {
        return Err(Exception::argument("variable", "The first char in the string is the null character."));
    }
    if variable.contains('=') {
        return Err(Exception::argument("variable", "Environment variable name cannot contain equal character."));
    }
    Ok(())
}

/// Maps a `chdir`/`SetCurrentDirectory` failure the way .NET does.
fn directory_error(e: std::io::Error, path: &str) -> Exception {
    match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            Exception::directory_not_found(format!("Could not find a part of the path '{path}'."))
        }
        std::io::ErrorKind::PermissionDenied => {
            Exception::unauthorized_access(format!("Access to the path '{path}' is denied."))
        }
        _ => Exception::from(e),
    }
}

/// The Unix `ExpandEnvironmentVariablesCore` algorithm, shared with the
/// targets that have no native expansion.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn expand_percent(name: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let bytes = name.as_bytes();
    let mut result = String::with_capacity(name.len());
    let mut last = 0;
    while last < bytes.len() {
        // `IndexOf('%', lastPos + 1)`: '%' is ASCII, so byte offsets are char boundaries.
        let Some(offset) = bytes[last + 1..].iter().position(|&b| b == b'%') else {
            break;
        };
        let pos = last + 1 + offset;
        if bytes[last] == b'%' {
            if let Some(value) = lookup(&name[last + 1..pos]) {
                result.push_str(&value);
                last = pos + 1;
                continue;
            }
        }
        result.push_str(&name[last..pos]);
        last = pos;
    }
    result.push_str(&name[last..]);
    result
}

/// `FindAndParseNextNumber` from `Environment.OSVersion.Unix.cs`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn parse_release(release: &str) -> [i32; 4] {
    let bytes = release.as_bytes();
    let mut pos = 0;
    let mut next = || {
        pos += bytes[pos..].iter().position(u8::is_ascii_digit).unwrap_or(bytes.len() - pos);
        let mut num: i32 = 0;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            match num.checked_mul(10).and_then(|n| n.checked_add(i32::from(bytes[pos] - b'0'))) {
                Some(n) => num = n,
                None => return i32::MAX,
            }
            pos += 1;
        }
        num
    };
    [next(), next(), next(), next()]
}
