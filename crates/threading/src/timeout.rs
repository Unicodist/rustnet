//! `System.Threading.Timeout` and timeout validation shared by the async APIs.

use rustnet_system::{Exception, Result, TimeSpan};
use std::time::Duration;

/// `System.Threading.Timeout`: the "wait forever" sentinels.
#[derive(Debug, Clone, Copy)]
pub struct Timeout;

impl Timeout {
    /// `Timeout.Infinite`: `-1` milliseconds.
    pub const INFINITE: i32 = -1;
    /// `Timeout.InfiniteTimeSpan`: a `TimeSpan` of `-1` milliseconds.
    pub const INFINITE_TIME_SPAN: TimeSpan = TimeSpan::from_ticks(-TimeSpan::TICKS_PER_MILLISECOND);
}

/// The largest timeout .NET timers accept: `uint.MaxValue - 1` milliseconds (about 49.7 days).
const MAX_TIMEOUT_MS: i64 = u32::MAX as i64 - 1;

/// Converts a .NET timeout to a `Duration`, `None` meaning infinite.
///
/// Accepts [`Timeout::INFINITE_TIME_SPAN`], zero, and positive spans up to
/// `uint.MaxValue - 1` milliseconds; anything else is an
/// `ArgumentOutOfRangeException` for `param_name`, as in .NET.
pub(crate) fn to_timeout(value: TimeSpan, param_name: &str) -> Result<Option<Duration>> {
    if value == Timeout::INFINITE_TIME_SPAN {
        return Ok(None);
    }
    let ticks = value.ticks();
    if ticks < 0 || ticks / TimeSpan::TICKS_PER_MILLISECOND > MAX_TIMEOUT_MS {
        return Err(Exception::argument_out_of_range(
            param_name,
            "The value needs to translate in milliseconds to -1 (signifying an infinite timeout), 0, or a positive \
             integer less than or equal to the maximum allowed timer duration.",
        ));
    }
    // 1 tick = 100 ns; non-negative and bounded above, so the cast and multiply are exact.
    Ok(Some(Duration::from_nanos(ticks as u64 * 100)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn validates_like_dotnet() {
        assert_eq!(to_timeout(Timeout::INFINITE_TIME_SPAN, "t").unwrap(), None);
        assert_eq!(to_timeout(TimeSpan::ZERO, "t").unwrap(), Some(Duration::ZERO));
        assert_eq!(to_timeout(TimeSpan::from_ticks(15), "t").unwrap(), Some(Duration::from_nanos(1500)));
        let max = TimeSpan::from_ticks(MAX_TIMEOUT_MS * TimeSpan::TICKS_PER_MILLISECOND);
        assert!(to_timeout(max, "t").is_ok());
        for bad in [TimeSpan::from_ticks(-1), TimeSpan::from_ticks(-20_000), max + TimeSpan::from_hms(0, 0, 1)] {
            let e = to_timeout(bad, "delay").unwrap_err();
            assert_eq!(e.kind(), &ExceptionKind::ArgumentOutOfRangeException);
            assert_eq!(e.param_name(), Some("delay"));
        }
    }
}
