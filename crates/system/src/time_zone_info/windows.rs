//! Loading zones from the Windows registry, like .NET's
//! `TimeZoneInfo.Windows.cs`: `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones`,
//! with the per-year `Dynamic DST` data.

use super::rules::ZoneRules;
use super::{AdjustmentRule, TimeZoneInfo, TransitionTime, not_found};
use crate::{DateTime, DateTimeKind, DayOfWeek, Exception, Result, TimeSpan};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, SYSTEMTIME};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows_sys::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID,
};

const TIME_ZONES_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// `REG_TZI_FORMAT`
#[derive(Clone, Copy)]
struct RegTzi {
    bias: i32,
    daylight_bias: i32,
    standard_date: SYSTEMTIME,
    daylight_date: SYSTEMTIME,
}

fn system_time(b: &[u8]) -> SYSTEMTIME {
    let w = |i: usize| u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]);
    SYSTEMTIME {
        wYear: w(0),
        wMonth: w(1),
        wDayOfWeek: w(2),
        wDay: w(3),
        wHour: w(4),
        wMinute: w(5),
        wSecond: w(6),
        wMilliseconds: w(7),
    }
}

impl RegTzi {
    fn parse(b: &[u8]) -> Option<RegTzi> {
        if b.len() < 44 {
            return None;
        }
        let i = |o: usize| i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        Some(RegTzi {
            bias: i(0),
            daylight_bias: i(8),
            standard_date: system_time(&b[12..28]),
            daylight_date: system_time(&b[28..44]),
        })
    }
}

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: &str) -> Option<Key> {
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `path` is NUL-terminated and `key` is a valid out pointer.
        let status = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then_some(Key(key))
    }

    fn value(&self, name: &str, flags: u32) -> Option<Vec<u8>> {
        let name = wide(name);
        let mut size: u32 = 0;
        // SAFETY: a null data pointer asks for the size only.
        let status = unsafe {
            RegGetValueW(
                self.0,
                std::ptr::null(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        // SAFETY: `data` holds `size` bytes.
        let status = unsafe {
            RegGetValueW(
                self.0,
                std::ptr::null(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then(|| {
            data.truncate(size as usize);
            data
        })
    }

    fn string(&self, name: &str) -> Option<String> {
        let bytes = self.value(name, RRF_RT_REG_SZ)?;
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Some(from_wide(&units))
    }

    fn dword(&self, name: &str) -> Option<i32> {
        let bytes = self.value(name, RRF_RT_REG_DWORD)?;
        Some(i32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    }

    fn tzi(&self, name: &str) -> Option<RegTzi> {
        RegTzi::parse(&self.value(name, RRF_RT_REG_BINARY)?)
    }

    fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut buffer = [0u16; 256];
        for index in 0.. {
            let mut len = buffer.len() as u32;
            // SAFETY: `buffer` holds `len` UTF-16 units.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buffer.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        names
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by `RegOpenKeyExW`.
        unsafe { RegCloseKey(self.0) };
    }
}

fn transition(date: &SYSTEMTIME) -> Option<TransitionTime> {
    let time = DateTime::new_hms_ms(
        1,
        1,
        1,
        u32::from(date.wHour),
        u32::from(date.wMinute),
        u32::from(date.wSecond),
        u32::from(date.wMilliseconds),
    )
    .ok()?;
    if date.wYear == 0 {
        TransitionTime::create_floating_date_rule(
            time,
            u32::from(date.wMonth),
            u32::from(date.wDay),
            DayOfWeek::from_number(u32::from(date.wDayOfWeek)),
        )
        .ok()
    } else {
        TransitionTime::create_fixed_date_rule(time, u32::from(date.wMonth), u32::from(date.wDay)).ok()
    }
}

/// `CreateAdjustmentRuleFromTimeZoneInformation`
fn adjustment_rule(tzi: &RegTzi, start: DateTime, end: DateTime, default_bias: i32) -> Option<AdjustmentRule> {
    let base_delta = TimeSpan::from_ticks(i64::from(default_bias - tzi.bias) * TimeSpan::TICKS_PER_MINUTE);
    if tzi.standard_date.wMonth == 0 {
        if tzi.bias == default_bias {
            return None;
        }
        let midnight = DateTime::MIN_VALUE;
        let just_after = DateTime::from_raw(TimeSpan::TICKS_PER_MILLISECOND, DateTimeKind::Unspecified);
        return AdjustmentRule::create_adjustment_rule_with_base_utc_offset_delta(
            start,
            end,
            TimeSpan::ZERO,
            TransitionTime::create_fixed_date_rule(midnight, 1, 1).ok()?,
            TransitionTime::create_fixed_date_rule(just_after, 1, 1).ok()?,
            base_delta,
        )
        .ok();
    }
    let daylight_start = transition(&tzi.daylight_date)?;
    let daylight_end = transition(&tzi.standard_date)?;
    if daylight_start == daylight_end {
        return None;
    }
    AdjustmentRule::create_adjustment_rule_with_base_utc_offset_delta(
        start,
        end,
        TimeSpan::from_ticks(-i64::from(tzi.daylight_bias) * TimeSpan::TICKS_PER_MINUTE),
        daylight_start,
        daylight_end,
        base_delta,
    )
    .ok()
}

/// `TryCreateAdjustmentRules`
fn adjustment_rules(zone_key: &Key, default: &RegTzi) -> Option<Vec<AdjustmentRule>> {
    let max = DateTime::MAX_VALUE.date();
    let Some(dynamic) = Key::open(zone_key.0, "Dynamic DST") else {
        return Some(adjustment_rule(default, DateTime::MIN_VALUE, max, default.bias).into_iter().collect());
    };
    let first = dynamic.dword("FirstEntry")?;
    let last = dynamic.dword("LastEntry")?;
    if first > last || first < 1 || last > 9999 {
        return None;
    }
    let first_tzi = dynamic.tzi(&first.to_string())?;
    if first == last {
        return Some(adjustment_rule(&first_tzi, DateTime::MIN_VALUE, max, default.bias).into_iter().collect());
    }
    let mut rules = Vec::new();
    rules.extend(adjustment_rule(&first_tzi, DateTime::MIN_VALUE, DateTime::new(first, 12, 31).ok()?, default.bias));
    for year in first + 1..last {
        let tzi = dynamic.tzi(&year.to_string())?;
        rules.extend(adjustment_rule(
            &tzi,
            DateTime::new(year, 1, 1).ok()?,
            DateTime::new(year, 12, 31).ok()?,
            default.bias,
        ));
    }
    let last_tzi = dynamic.tzi(&last.to_string())?;
    rules.extend(adjustment_rule(&last_tzi, DateTime::new(last, 1, 1).ok()?, max, default.bias));
    Some(rules)
}

fn load(id: &str, dst_disabled: bool) -> Result<TimeZoneInfo> {
    let corrupt = || {
        Exception::invalid_time_zone(format!(
            "The time zone ID '{id}' was found on the local computer, but the registry information was corrupt."
        ))
    };
    if id.len() >= 255 || id.contains('\\') {
        return Err(not_found(id));
    }
    let root = Key::open(HKEY_LOCAL_MACHINE, TIME_ZONES_KEY).ok_or_else(|| not_found(id))?;
    let key = Key::open(root.0, id).ok_or_else(|| not_found(id))?;
    let default = key.tzi("TZI").ok_or_else(corrupt)?;
    let rules = if dst_disabled { Vec::new() } else { adjustment_rules(&key, &default).ok_or_else(corrupt)? };
    let base = -i64::from(default.bias) * TimeSpan::TICKS_PER_MINUTE;
    let recurring = rules.iter().map(|r| r.to_recurring(base)).collect();
    let standard_name = key.string("Std").unwrap_or_default();
    let daylight_name = key.string("Dlt").unwrap_or_else(|| standard_name.clone());
    let display_name = key.string("Display").unwrap_or_else(|| super::display_name_for(base, id));
    // Registry key names are case-insensitive; .NET keeps the caller's spelling.
    Ok(TimeZoneInfo::from_parts(
        id.to_owned(),
        display_name,
        standard_name,
        daylight_name,
        ZoneRules::new(base, Vec::new(), recurring),
        rules,
        false,
    ))
}

pub(super) fn load_system(id: &str) -> Result<TimeZoneInfo> {
    load(id, false)
}

pub(super) fn load_local() -> TimeZoneInfo {
    let mut info: DYNAMIC_TIME_ZONE_INFORMATION = Default::default();
    // SAFETY: `info` is a valid out pointer.
    if unsafe { GetDynamicTimeZoneInformation(&mut info) } == TIME_ZONE_ID_INVALID {
        return TimeZoneInfo::utc();
    }
    let key_name = from_wide(&info.TimeZoneKeyName);
    if !key_name.is_empty() {
        if key_name.eq_ignore_ascii_case("UTC") && !info.DynamicDaylightTimeDisabled {
            return TimeZoneInfo::utc();
        }
        if let Ok(zone) = load(&key_name, info.DynamicDaylightTimeDisabled) {
            return zone;
        }
    }
    // No usable registry entry: build the zone from the API's own data.
    let tzi = RegTzi {
        bias: info.Bias,
        daylight_bias: info.DaylightBias,
        standard_date: info.StandardDate,
        daylight_date: info.DaylightDate,
    };
    let standard_name = from_wide(&info.StandardName);
    let daylight_name = from_wide(&info.DaylightName);
    let base = -i64::from(info.Bias) * TimeSpan::TICKS_PER_MINUTE;
    let rules: Vec<AdjustmentRule> = if info.DynamicDaylightTimeDisabled {
        Vec::new()
    } else {
        adjustment_rule(&tzi, DateTime::MIN_VALUE, DateTime::MAX_VALUE.date(), info.Bias).into_iter().collect()
    };
    let recurring = rules.iter().map(|r| r.to_recurring(base)).collect();
    let id = if standard_name.is_empty() { "Local".to_owned() } else { standard_name.clone() };
    TimeZoneInfo::from_parts(
        id.clone(),
        super::display_name_for(base, &id),
        standard_name,
        daylight_name,
        ZoneRules::new(base, Vec::new(), recurring),
        rules,
        false,
    )
}

pub(super) fn system_ids() -> Vec<String> {
    Key::open(HKEY_LOCAL_MACHINE, TIME_ZONES_KEY).map_or_else(Vec::new, |k| k.subkeys())
}
