//! Loading zones from the IANA database on Unix, like .NET's
//! `TimeZoneInfo.Unix.cs`: `$TZDIR` (default `/usr/share/zoneinfo/`), the
//! `TZ` environment variable and `/etc/localtime`.

use super::{TimeZoneInfo, from_posix, from_tzif, not_found};
use crate::{Exception, Result};
use std::path::{Path, PathBuf};

/// Larger files are not time zone data.
const MAX_FILE_SIZE: u64 = 1 << 20;

fn zone_directory() -> PathBuf {
    match crate::Environment::get_environment_variable("TZDIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/usr/share/zoneinfo/"),
    }
}

fn read_zone_file(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FILE_SIZE {
        return None;
    }
    std::fs::read(path).ok()
}

/// Ids are relative paths of ASCII letters, digits and `/_-+`, never `..`.
fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('/')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
        && !id.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

pub(super) fn load_system(id: &str) -> Result<TimeZoneInfo> {
    if !is_valid_id(id) {
        return Err(not_found(id));
    }
    let path = zone_directory().join(id);
    let Some(data) = read_zone_file(&path) else {
        return Err(not_found(id));
    };
    from_tzif(id, &data).ok_or_else(|| {
        Exception::invalid_time_zone(format!(
            "The time zone ID '{id}' was found on the local computer, but the file at '{}' was corrupt.",
            path.display()
        ))
    })
}

/// The id of the zone a symlink such as `/etc/localtime` points into.
fn id_from_link(path: &Path) -> Option<String> {
    let target = std::fs::read_link(path).ok()?;
    let target = if target.is_absolute() { target } else { path.parent()?.join(target) };
    let text = target.to_str()?;
    let directory = zone_directory();
    let directory = directory.to_str()?.trim_end_matches('/');
    if let Some(rest) = text.strip_prefix(directory) {
        return Some(rest.trim_start_matches('/').to_owned()).filter(|id| is_valid_id(id));
    }
    // macOS links to /var/db/timezone/zoneinfo/…; take what follows "zoneinfo/".
    let index = text.rfind("zoneinfo/")?;
    Some(text[index + "zoneinfo/".len()..].to_owned()).filter(|id| is_valid_id(id))
}

/// The id for local data that is not a symlink: `/etc/timezone` (Debian),
/// else the zone whose file has the same bytes.
fn id_from_content(data: &[u8]) -> Option<String> {
    if let Ok(text) = std::fs::read_to_string("/etc/timezone") {
        let id = text.trim();
        if is_valid_id(id) && read_zone_file(&zone_directory().join(id)).as_deref() == Some(data) {
            return Some(id.to_owned());
        }
    }
    let directory = zone_directory();
    system_ids().into_iter().find(|id| read_zone_file(&directory.join(id)).as_deref() == Some(data))
}

fn local_from_file(path: &Path, id: Option<String>) -> Option<TimeZoneInfo> {
    let data = read_zone_file(path)?;
    let id = id.or_else(|| id_from_link(path)).or_else(|| id_from_content(&data)).unwrap_or_else(|| "Local".into());
    if super::is_utc_alias(&id) {
        return Some(TimeZoneInfo::utc());
    }
    from_tzif(&id, &data)
}

pub(super) fn load_local() -> TimeZoneInfo {
    match crate::Environment::get_environment_variable("TZ") {
        Some(tz) => {
            let tz = tz.strip_prefix(':').unwrap_or(&tz);
            if tz.is_empty() {
                return TimeZoneInfo::utc();
            }
            if super::is_utc_alias(tz) {
                return TimeZoneInfo::utc();
            }
            let zone = if tz.starts_with('/') {
                local_from_file(Path::new(tz), None)
            } else if is_valid_id(tz) {
                local_from_file(&zone_directory().join(tz), Some(tz.to_owned()))
            } else {
                None
            };
            // `TZ` may also hold a POSIX rule such as `EST5EDT,M3.2.0,M11.1.0`.
            zone.or_else(|| from_posix(tz, tz)).unwrap_or_else(TimeZoneInfo::utc)
        }
        None => local_from_file(Path::new("/etc/localtime"), None)
            .or_else(|| local_from_file(&zone_directory().join("localtime"), None))
            .unwrap_or_else(TimeZoneInfo::utc),
    }
}

/// The ids listed in `zone.tab`, as .NET's `GetSystemTimeZones` uses.
pub(super) fn system_ids() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(zone_directory().join("zone.tab")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split('\t').nth(2))
        .filter(|id| is_valid_id(id))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_sanitized() {
        assert!(is_valid_id("America/New_York"));
        assert!(is_valid_id("Etc/GMT+5"));
        assert!(!is_valid_id("../etc/passwd"));
        assert!(!is_valid_id("/etc/localtime"));
        assert!(!is_valid_id("America//New_York"));
        assert!(!is_valid_id("America/New York"));
    }
}
