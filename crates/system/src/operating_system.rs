//! `System.OperatingSystem` and `System.PlatformID`, ported from the .NET 11
//! sources (MIT, see `THIRD-PARTY-NOTICES.md`).

use std::fmt;
use std::sync::OnceLock;

use crate::{Environment, Version};

/// `System.PlatformID`: the platform family reported by
/// [`OperatingSystem::platform`]. Current systems report only `Win32NT`,
/// `Unix` (Linux, macOS and the other Unixes) and `Other` (WebAssembly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
pub enum PlatformID {
    /// Win32s (obsolete).
    Win32S = 0,
    /// Windows 95/98 (obsolete).
    Win32Windows = 1,
    /// Windows NT and later: every supported Windows version.
    Win32NT = 2,
    /// Windows CE (obsolete).
    WinCE = 3,
    /// Unix, including Linux and macOS.
    Unix = 4,
    /// Xbox 360 (obsolete).
    Xbox = 5,
    /// Mac OS X before .NET Core reported `Unix` for it (obsolete).
    MacOSX = 6,
    /// Any other platform.
    Other = 7,
}

impl fmt::Display for PlatformID {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// `OSPlatformName`: the name [`OperatingSystem::is_os_platform`] matches.
const OS_PLATFORM_NAME: &str = if cfg!(all(target_family = "wasm", target_os = "unknown")) {
    "BROWSER"
} else if cfg!(target_os = "wasi") {
    "WASI"
} else if cfg!(windows) {
    "WINDOWS"
} else if cfg!(target_os = "macos") {
    "OSX"
} else if cfg!(all(target_os = "ios", target_abi = "macabi")) {
    "MACCATALYST"
} else if cfg!(target_os = "ios") {
    "IOS"
} else if cfg!(target_os = "tvos") {
    "TVOS"
} else if cfg!(target_os = "watchos") {
    "WATCHOS"
} else if cfg!(target_os = "android") {
    "ANDROID"
} else if cfg!(target_os = "linux") {
    "LINUX"
} else if cfg!(target_os = "freebsd") {
    "FREEBSD"
} else if cfg!(target_os = "netbsd") {
    "NETBSD"
} else if cfg!(target_os = "openbsd") {
    "OPENBSD"
} else if cfg!(target_os = "illumos") {
    "ILLUMOS"
} else if cfg!(target_os = "solaris") {
    "SOLARIS"
} else if cfg!(target_os = "haiku") {
    "HAIKU"
} else {
    std::env::consts::OS
};

/// `System.OperatingSystem`: a platform identifier and version, as returned
/// by [`Environment::os_version`], plus the `OperatingSystem.IsXxx()`
/// platform checks.
///
/// ```
/// use rustnet_system::{OperatingSystem, PlatformID, Version};
///
/// let os = OperatingSystem::new(PlatformID::Win32NT, Version::parse("10.0.22631.0")?);
/// assert_eq!(os.version_string(), "Microsoft Windows NT 10.0.22631.0");
///
/// if OperatingSystem::is_windows_version_at_least(10, 0, 17763, 0) {
///     // use an API that needs Windows 10 1809
/// }
/// assert_eq!(OperatingSystem::is_linux(), cfg!(target_os = "linux"));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone)]
pub struct OperatingSystem {
    platform: PlatformID,
    version: Version,
    service_pack: Option<String>,
    version_string: OnceLock<String>,
}

impl PartialEq for OperatingSystem {
    fn eq(&self, other: &Self) -> bool {
        self.platform == other.platform && self.version == other.version && self.service_pack == other.service_pack
    }
}

impl Eq for OperatingSystem {}

impl std::hash::Hash for OperatingSystem {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.platform, self.version, &self.service_pack).hash(state);
    }
}

impl OperatingSystem {
    /// `new OperatingSystem(platform, version)`.
    pub fn new(platform: PlatformID, version: Version) -> Self {
        OperatingSystem { platform, version, service_pack: None, version_string: OnceLock::new() }
    }

    /// The internal .NET constructor that also records a service pack
    /// (Windows `szCSDVersion`).
    pub fn with_service_pack(platform: PlatformID, version: Version, service_pack: impl Into<String>) -> Self {
        let service_pack = service_pack.into();
        OperatingSystem {
            platform,
            version,
            service_pack: if service_pack.is_empty() { None } else { Some(service_pack) },
            version_string: OnceLock::new(),
        }
    }

    /// `Platform`.
    pub const fn platform(&self) -> PlatformID {
        self.platform
    }

    /// `ServicePack`: the service pack name, or `""`.
    pub fn service_pack(&self) -> &str {
        self.service_pack.as_deref().unwrap_or("")
    }

    /// `Version`.
    pub const fn version(&self) -> &Version {
        &self.version
    }

    /// `VersionString`: for example `"Unix 6.8.0.1012"` or
    /// `"Microsoft Windows NT 10.0.22631.0"`.
    pub fn version_string(&self) -> &str {
        self.version_string.get_or_init(|| {
            let os = match self.platform {
                PlatformID::Win32S => "Microsoft Win32S ",
                PlatformID::Win32Windows => {
                    if self.version.major() > 4 || (self.version.major() == 4 && self.version.minor() > 0) {
                        "Microsoft Windows 98 "
                    } else {
                        "Microsoft Windows 95 "
                    }
                }
                PlatformID::Win32NT => "Microsoft Windows NT ",
                PlatformID::WinCE => "Microsoft Windows CE ",
                PlatformID::Unix => "Unix ",
                PlatformID::Xbox => "Xbox ",
                PlatformID::MacOSX => "Mac OS X ",
                PlatformID::Other => "Other ",
            };
            match &self.service_pack {
                None => format!("{os}{}", self.version),
                Some(sp) => {
                    // `Version.ToString(3)`; a version without a build
                    // component prints what it has rather than throwing.
                    let fields = if self.version.build() < 0 { 2 } else { 3 };
                    let v = self.version.to_string_fields(fields).unwrap_or_else(|_| self.version.to_string());
                    format!("{os}{v} {sp}")
                }
            }
        })
    }

    /// `OperatingSystem.IsOSPlatform(platform)`: whether the process runs on
    /// the named platform, compared ignoring ASCII case (`"Windows"`,
    /// `"Linux"`, `"OSX"` or `"macOS"`, `"FreeBSD"`, `"Android"`, `"iOS"`,
    /// `"Browser"`, ...).
    pub fn is_os_platform(platform: &str) -> bool {
        platform.eq_ignore_ascii_case(OS_PLATFORM_NAME)
            || (cfg!(target_os = "macos") && platform.eq_ignore_ascii_case("MACOS"))
            || (cfg!(all(target_os = "ios", target_abi = "macabi")) && platform.eq_ignore_ascii_case("IOS"))
    }

    /// `OperatingSystem.IsOSPlatformVersionAtLeast(platform, major, minor, build, revision)`.
    pub fn is_os_platform_version_at_least(platform: &str, major: i32, minor: i32, build: i32, revision: i32) -> bool {
        Self::is_os_platform(platform) && is_os_version_at_least(major, minor, build, revision)
    }

    /// `OperatingSystem.IsBrowser()`: WebAssembly without WASI.
    pub const fn is_browser() -> bool {
        cfg!(all(target_family = "wasm", target_os = "unknown"))
    }

    /// `OperatingSystem.IsWasi()`.
    pub const fn is_wasi() -> bool {
        cfg!(target_os = "wasi")
    }

    /// `OperatingSystem.IsLinux()` (not Android).
    pub const fn is_linux() -> bool {
        cfg!(target_os = "linux")
    }

    /// `OperatingSystem.IsFreeBSD()`.
    pub const fn is_free_bsd() -> bool {
        cfg!(target_os = "freebsd")
    }

    /// `OperatingSystem.IsFreeBSDVersionAtLeast(major, minor, build, revision)`.
    pub fn is_free_bsd_version_at_least(major: i32, minor: i32, build: i32, revision: i32) -> bool {
        Self::is_free_bsd() && is_os_version_at_least(major, minor, build, revision)
    }

    /// `OperatingSystem.IsAndroid()`.
    pub const fn is_android() -> bool {
        cfg!(target_os = "android")
    }

    /// `OperatingSystem.IsAndroidVersionAtLeast(major, minor, build, revision)`
    /// (compared with the kernel version, as in .NET).
    pub fn is_android_version_at_least(major: i32, minor: i32, build: i32, revision: i32) -> bool {
        Self::is_android() && is_os_version_at_least(major, minor, build, revision)
    }

    /// `OperatingSystem.IsIOS()`: iOS, including Mac Catalyst.
    pub const fn is_ios() -> bool {
        cfg!(target_os = "ios")
    }

    /// `OperatingSystem.IsIOSVersionAtLeast(major, minor, build)`.
    pub fn is_ios_version_at_least(major: i32, minor: i32, build: i32) -> bool {
        Self::is_ios() && is_os_version_at_least(major, minor, build, 0)
    }

    /// `OperatingSystem.IsMacOS()`.
    pub const fn is_mac_os() -> bool {
        cfg!(target_os = "macos")
    }

    /// `OperatingSystem.IsMacOSVersionAtLeast(major, minor, build)`.
    pub fn is_mac_os_version_at_least(major: i32, minor: i32, build: i32) -> bool {
        Self::is_mac_os() && is_os_version_at_least(major, minor, build, 0)
    }

    /// `OperatingSystem.IsMacCatalyst()`.
    pub const fn is_mac_catalyst() -> bool {
        cfg!(all(target_os = "ios", target_abi = "macabi"))
    }

    /// `OperatingSystem.IsMacCatalystVersionAtLeast(major, minor, build)`.
    pub fn is_mac_catalyst_version_at_least(major: i32, minor: i32, build: i32) -> bool {
        Self::is_mac_catalyst() && is_os_version_at_least(major, minor, build, 0)
    }

    /// `OperatingSystem.IsTvOS()`.
    pub const fn is_tv_os() -> bool {
        cfg!(target_os = "tvos")
    }

    /// `OperatingSystem.IsTvOSVersionAtLeast(major, minor, build)`.
    pub fn is_tv_os_version_at_least(major: i32, minor: i32, build: i32) -> bool {
        Self::is_tv_os() && is_os_version_at_least(major, minor, build, 0)
    }

    /// `OperatingSystem.IsWatchOS()`.
    pub const fn is_watch_os() -> bool {
        cfg!(target_os = "watchos")
    }

    /// `OperatingSystem.IsWatchOSVersionAtLeast(major, minor, build)`.
    pub fn is_watch_os_version_at_least(major: i32, minor: i32, build: i32) -> bool {
        Self::is_watch_os() && is_os_version_at_least(major, minor, build, 0)
    }

    /// `OperatingSystem.IsWindows()`.
    pub const fn is_windows() -> bool {
        cfg!(windows)
    }

    /// `OperatingSystem.IsWindowsVersionAtLeast(major, minor, build, revision)`,
    /// for example `(10, 0, 22000, 0)` for Windows 11.
    pub fn is_windows_version_at_least(major: i32, minor: i32, build: i32, revision: i32) -> bool {
        Self::is_windows() && is_os_version_at_least(major, minor, build, revision)
    }
}

/// `IsOSVersionAtLeast`: unset (negative) build and revision count as `0`.
fn is_os_version_at_least(major: i32, minor: i32, build: i32, revision: i32) -> bool {
    version_at_least(Environment::os_version().version(), major, minor, build, revision)
}

pub(crate) fn version_at_least(current: &Version, major: i32, minor: i32, build: i32, revision: i32) -> bool {
    if current.major() != major {
        return current.major() > major;
    }
    if current.minor() != minor {
        return current.minor() > minor;
    }
    let (current_build, build) = (current.build().max(0), build.max(0));
    if current_build != build {
        return current_build > build;
    }
    current.revision().max(0) >= revision.max(0)
}

impl fmt::Display for OperatingSystem {
    /// `ToString()`: the [`version_string`](OperatingSystem::version_string).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.version_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn version_string_matches_dotnet() {
        let cases = [
            (PlatformID::Unix, "6.8.0.1012", "Unix 6.8.0.1012"),
            (PlatformID::Win32NT, "10.0.22631.0", "Microsoft Windows NT 10.0.22631.0"),
            (PlatformID::Win32Windows, "4.10", "Microsoft Windows 98 4.10"),
            (PlatformID::Win32Windows, "4.0", "Microsoft Windows 95 4.0"),
            (PlatformID::Win32S, "1.0", "Microsoft Win32S 1.0"),
            (PlatformID::WinCE, "5.0", "Microsoft Windows CE 5.0"),
            (PlatformID::Xbox, "1.0", "Xbox 1.0"),
            (PlatformID::MacOSX, "10.4", "Mac OS X 10.4"),
            (PlatformID::Other, "1.0.0.0", "Other 1.0.0.0"),
        ];
        for (platform, version, expected) in cases {
            let os = OperatingSystem::new(platform, v(version));
            assert_eq!(os.version_string(), expected);
            assert_eq!(os.to_string(), expected);
            assert_eq!(os.service_pack(), "");
        }
        let sp = OperatingSystem::with_service_pack(PlatformID::Win32NT, v("6.1.7601.0"), "Service Pack 1");
        assert_eq!(sp.version_string(), "Microsoft Windows NT 6.1.7601 Service Pack 1");
        assert_eq!(sp.service_pack(), "Service Pack 1");
        assert_eq!(
            OperatingSystem::with_service_pack(PlatformID::Win32NT, v("6.1"), ""),
            OperatingSystem::new(PlatformID::Win32NT, v("6.1"))
        );
        assert_eq!(sp.clone(), sp);
        assert_eq!(PlatformID::Win32NT as i32, 2);
        assert_eq!(PlatformID::Unix.to_string(), "Unix");
    }

    #[test]
    fn version_at_least_treats_unset_parts_as_zero() {
        let current = v("10.0.19045");
        assert!(version_at_least(&current, 10, 0, 19045, 0));
        assert!(version_at_least(&current, 10, 0, 17763, 0));
        assert!(version_at_least(&current, 9, 9, 99999, 9));
        assert!(!version_at_least(&current, 10, 0, 22000, 0));
        assert!(!version_at_least(&current, 10, 0, 19045, 1));
        assert!(!version_at_least(&current, 11, 0, 0, 0));
        assert!(!version_at_least(&current, 10, 1, 0, 0));
        assert!(version_at_least(&v("10.0"), 10, 0, -1, -1));
        assert!(version_at_least(&v("10.0.0.5"), 10, 0, 0, 5));
    }
}
