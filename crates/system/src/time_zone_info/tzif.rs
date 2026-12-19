//! TZif files (RFC 8536, versions 1–4) and POSIX TZ strings, the time zone
//! format of Linux, macOS and the other Unix systems.

use super::rules::{DateRule, DaylightRule, Period, RecurringRule, RuleTime, ZoneRules};
use crate::TimeSpan;
use crate::date_time::{MAX_TICKS, UNIX_EPOCH_TICKS};

const TPS: i64 = TimeSpan::TICKS_PER_SECOND;
const H: i64 = TimeSpan::TICKS_PER_HOUR;
const MIN_UNIX_SECONDS: i64 = -UNIX_EPOCH_TICKS / TPS;
const MAX_UNIX_SECONDS: i64 = (MAX_TICKS - UNIX_EPOCH_TICKS) / TPS;

/// A zone read from TZif data, with the names .NET derives from it.
pub(crate) struct TzifZone {
    pub rules: ZoneRules,
    pub standard_name: String,
    pub daylight_name: String,
}

struct LocalTimeType {
    utc_offset: i64,
    is_dst: bool,
    abbreviation: String,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

struct Header {
    version: u8,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

fn header(r: &mut Reader<'_>) -> Option<Header> {
    if r.take(4)? != b"TZif" {
        return None;
    }
    let version = r.take(1)?[0];
    r.take(15)?;
    let isutcnt = r.u32()? as usize;
    let isstdcnt = r.u32()? as usize;
    let leapcnt = r.u32()? as usize;
    let timecnt = r.u32()? as usize;
    let typecnt = r.u32()? as usize;
    let charcnt = r.u32()? as usize;
    if typecnt == 0 || (isutcnt != 0 && isutcnt != typecnt) || (isstdcnt != 0 && isstdcnt != typecnt) {
        return None;
    }
    Some(Header { version, isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt })
}

fn block_len(h: &Header, time_size: usize) -> Option<usize> {
    let n = h.timecnt.checked_mul(time_size + 1)?;
    let n = n.checked_add(h.typecnt.checked_mul(6)?)?;
    let n = n.checked_add(h.charcnt)?;
    let n = n.checked_add(h.leapcnt.checked_mul(time_size + 4)?)?;
    n.checked_add(h.isstdcnt)?.checked_add(h.isutcnt)
}

/// Parses TZif bytes. Leap-second records are ignored, as .NET does.
pub(crate) fn parse(data: &[u8]) -> Option<TzifZone> {
    let mut r = Reader { data, pos: 0 };
    let mut h = header(&mut r)?;
    let mut time_size = 4;
    if h.version >= b'2' {
        // Skip the 32-bit block; the 64-bit one follows with its own header.
        r.take(block_len(&h, 4)?)?;
        h = header(&mut r)?;
        time_size = 8;
    }
    // Check the counts against the data before allocating anything.
    if block_len(&h, time_size)? > data.len() - r.pos {
        return None;
    }
    let mut times = Vec::with_capacity(h.timecnt);
    for chunk in r.take(h.timecnt * time_size)?.chunks_exact(time_size) {
        times.push(if time_size == 8 {
            i64::from_be_bytes(chunk.try_into().ok()?)
        } else {
            i64::from(i32::from_be_bytes(chunk.try_into().ok()?))
        });
    }
    let indices = r.take(h.timecnt)?.to_vec();
    let raw_types = r.take(h.typecnt * 6)?.to_vec();
    let chars = r.take(h.charcnt)?;
    r.take(h.leapcnt * (time_size + 4) + h.isstdcnt + h.isutcnt)?;
    let footer = if time_size == 8 {
        let rest = &data[r.pos..];
        let rest = rest.strip_prefix(b"\n")?;
        let end = rest.iter().position(|&b| b == b'\n')?;
        Some(std::str::from_utf8(&rest[..end]).ok()?.to_owned())
    } else {
        None
    };

    let mut types = Vec::with_capacity(h.typecnt);
    for t in raw_types.chunks_exact(6) {
        let utc_offset = i64::from(i32::from_be_bytes(t[..4].try_into().ok()?));
        let index = t[5] as usize;
        let name = chars.get(index..)?;
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        types.push(LocalTimeType {
            utc_offset: normalize_offset(utc_offset * TPS),
            is_dst: t[4] != 0,
            abbreviation: String::from_utf8_lossy(&name[..end]).into_owned(),
        });
    }
    if indices.iter().any(|&i| i as usize >= types.len()) || times.windows(2).any(|w| w[0] >= w[1]) {
        return None;
    }

    // RFC 8536: times before the first transition use type 0.
    let mut history = Vec::with_capacity(times.len() + 1);
    let mut push = |start: i64, t: &LocalTimeType| {
        if let Some(last) = history.last_mut() {
            let last: &mut Period = last;
            if last.offset == t.utc_offset && last.dst == t.is_dst {
                return;
            }
            if start <= last.start {
                // Transitions outside the DateTime range collapse onto its ends.
                last.offset = t.utc_offset;
                last.dst = t.is_dst;
                return;
            }
            last.end = start - 1;
        }
        history.push(Period { start, end: i64::MAX, offset: t.utc_offset, dst: t.is_dst });
    };
    push(i64::MIN, &types[0]);
    for (&time, &index) in times.iter().zip(&indices) {
        let ticks = UNIX_EPOCH_TICKS + time.clamp(MIN_UNIX_SECONDS, MAX_UNIX_SECONDS) * TPS;
        push(ticks, &types[index as usize]);
    }

    let posix = footer.as_deref().filter(|f| !f.is_empty()).and_then(parse_posix).map(|mut p| {
        p.standard_offset = normalize_offset(p.standard_offset);
        if let Some(d) = p.daylight.as_mut() {
            d.1 = normalize_offset(d.1);
        }
        p
    });
    let last_type = indices.last().map_or(&types[0], |&i| &types[i as usize]);

    // Like .NET, the base offset and names come from the types in force up
    // to now, or from all types for a zone without transitions.
    let now = crate::DateTime::utc_now().ticks();
    let mut standard: Option<usize> = None;
    let mut daylight: Option<usize> = None;
    let mut note = |index: usize| {
        if types[index].is_dst {
            daylight = Some(index);
        } else {
            standard = Some(index);
        }
    };
    if times.is_empty() {
        (0..types.len()).for_each(&mut note);
    } else {
        for (&time, &index) in times.iter().zip(&indices) {
            if UNIX_EPOCH_TICKS.saturating_add(time.saturating_mul(TPS)) > now {
                break;
            }
            note(index as usize);
        }
    }
    let standard = standard.map(|i| &types[i]);
    let daylight = daylight.map(|i| &types[i]);
    let standard = standard.unwrap_or(&types[0]);
    let daylight = daylight.unwrap_or(standard);
    let (standard_name, daylight_name, base_offset) =
        (standard.abbreviation.clone(), daylight.abbreviation.clone(), standard.utc_offset);

    let rules = match posix {
        Some(p) if history.len() > 1 || p.daylight.is_some() => vec![p.into_rule()],
        _ => Vec::new(),
    };
    if rules.is_empty() && history.len() == 1 {
        history.clear();
        return Some(TzifZone { rules: ZoneRules::fixed(last_type.utc_offset), standard_name, daylight_name });
    }
    if !rules.is_empty() && history.len() == 1 && times.is_empty() {
        // A zone defined only by its POSIX rule.
        history.clear();
    }
    Some(TzifZone { rules: ZoneRules::new(base_offset, history, rules), standard_name, daylight_name })
}

/// .NET keeps offsets in whole minutes (truncating, as for local mean time
/// offsets like −4:56:02) and within ±14 hours.
fn normalize_offset(ticks: i64) -> i64 {
    let minute = TimeSpan::TICKS_PER_MINUTE;
    (ticks / minute * minute).clamp(-14 * H, 14 * H)
}

/// A parsed POSIX TZ string such as `EST5EDT,M3.2.0,M11.1.0`.
pub(crate) struct PosixTz {
    pub standard_name: String,
    pub standard_offset: i64,
    /// Daylight name, offset, start and end.
    pub daylight: Option<(String, i64, RuleTime, RuleTime)>,
}

impl PosixTz {
    pub fn into_rule(self) -> RecurringRule {
        RecurringRule {
            start_local: 0,
            end_local: MAX_TICKS + 1,
            standard_offset: self.standard_offset,
            daylight: self.daylight.map(|(_, offset, start, end)| DaylightRule {
                delta: offset - self.standard_offset,
                start,
                end,
            }),
        }
    }
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn number(&mut self, max_digits: usize) -> Option<i64> {
        let start = self.i;
        while self.i - start < max_digits && self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }
    fn name(&mut self) -> Option<String> {
        let start = self.i;
        if self.eat(b'<') {
            while self.peek().is_some_and(|c| c != b'>') {
                self.i += 1;
            }
            let name = String::from_utf8(self.s[start + 1..self.i].to_vec()).ok()?;
            self.eat(b'>').then_some(name)
        } else {
            while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                self.i += 1;
            }
            (self.i - start >= 3).then(|| String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
        }
    }
    /// `[+-]hh[:mm[:ss]]` in ticks.
    fn hms(&mut self, max_hours: i64) -> Option<i64> {
        let negative = if self.eat(b'-') {
            true
        } else {
            self.eat(b'+');
            false
        };
        let hours = self.number(3)?;
        if hours > max_hours {
            return None;
        }
        let mut ticks = hours * H;
        if self.eat(b':') {
            let minutes = self.number(2)?;
            ticks += minutes * TimeSpan::TICKS_PER_MINUTE;
            if self.eat(b':') {
                ticks += self.number(2)? * TPS;
            }
        }
        Some(if negative { -ticks } else { ticks })
    }
    fn rule_time(&mut self) -> Option<RuleTime> {
        let date = if self.eat(b'M') {
            let month = self.number(2)? as u32;
            if !self.eat(b'.') {
                return None;
            }
            let week = self.number(1)? as u32;
            if !self.eat(b'.') {
                return None;
            }
            let day_of_week = self.number(1)? as u32;
            if !(1..=12).contains(&month) || !(1..=5).contains(&week) || day_of_week > 6 {
                return None;
            }
            DateRule::Floating { month, week, day_of_week }
        } else if self.eat(b'J') {
            let n = self.number(3)? as u32;
            if !(1..=365).contains(&n) {
                return None;
            }
            DateRule::JulianNoLeap(n)
        } else {
            let n = self.number(3)? as u32;
            if n > 365 {
                return None;
            }
            DateRule::JulianZero(n)
        };
        let time = if self.eat(b'/') { self.hms(167)? } else { 2 * H };
        Some(RuleTime { date, time })
    }
}

/// Parses a POSIX TZ string (with the RFC 8536 extensions for hours up to
/// ±167 in rule times). POSIX offsets are west-positive, so `EST5` is UTC−5.
pub(crate) fn parse_posix(s: &str) -> Option<PosixTz> {
    let mut c = Cursor { s: s.as_bytes(), i: 0 };
    let standard_name = c.name()?;
    let standard_offset = -c.hms(24)?;
    let daylight = if c.peek().is_some() {
        let name = c.name()?;
        let offset =
            if matches!(c.peek(), Some(b'+' | b'-' | b'0'..=b'9')) { -c.hms(24)? } else { standard_offset + H };
        let (start, end) = if c.eat(b',') {
            let start = c.rule_time()?;
            if !c.eat(b',') {
                return None;
            }
            (start, c.rule_time()?)
        } else {
            // POSIX leaves the default rules to the implementation; glibc uses the US rules.
            (
                RuleTime { date: DateRule::Floating { month: 3, week: 2, day_of_week: 0 }, time: 2 * H },
                RuleTime { date: DateRule::Floating { month: 11, week: 1, day_of_week: 0 }, time: 2 * H },
            )
        };
        Some((name, offset, start, end))
    } else {
        None
    };
    if c.peek().is_some() {
        return None;
    }
    Some(PosixTz { standard_name, standard_offset, daylight })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_strings() {
        let p = parse_posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!((p.standard_name.as_str(), p.standard_offset), ("EST", -5 * H));
        let (name, offset, start, end) = p.daylight.unwrap();
        assert_eq!((name.as_str(), offset), ("EDT", -4 * H));
        assert_eq!(start.date, DateRule::Floating { month: 3, week: 2, day_of_week: 0 });
        assert_eq!(end.time, 2 * H);

        let p = parse_posix("<+0530>-5:30").unwrap();
        assert_eq!((p.standard_name.as_str(), p.standard_offset), ("+0530", 5 * H + 30 * TimeSpan::TICKS_PER_MINUTE));
        assert!(p.daylight.is_none());

        let p = parse_posix("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap();
        assert_eq!(p.daylight.as_ref().unwrap().2.time, -H);
        let p = parse_posix("IST-2IDT,M3.4.4/26,M10.5.0").unwrap();
        assert_eq!(p.daylight.as_ref().unwrap().2.time, 26 * H);
        assert!(parse_posix("EST5EDT,M13.1.0,M11.1.0").is_none());
        assert!(parse_posix("E5").is_none());
        assert!(parse_posix("").is_none());
    }

    #[test]
    fn rejects_bad_tzif() {
        assert!(parse(b"").is_none());
        assert!(parse(b"TZif2").is_none());
        let mut v1 = b"TZif\0".to_vec();
        v1.extend([0u8; 15]);
        for n in [0u32, 0, 0, 0, 1, 4] {
            v1.extend(n.to_be_bytes());
        }
        v1.extend([0, 0, 0x0e, 0x10, 0, 0]); // +01:00, not DST, name at 0
        v1.extend(b"ABC\0");
        let zone = parse(&v1).unwrap();
        assert_eq!(zone.rules.base_offset(), H);
        assert_eq!(zone.standard_name, "ABC");
        v1.truncate(v1.len() - 1);
        assert!(parse(&v1).is_none());
    }
}
