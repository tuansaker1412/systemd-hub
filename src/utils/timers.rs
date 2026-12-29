//! Time helpers for systemd timers. All values are in microseconds.

use super::format_duration;

/// systemd uses 0 for "never" and `u64::MAX` for "no such time".
pub fn timestamp(usec: u64) -> Option<u64> {
    (usec != 0 && usec != u64::MAX).then_some(usec)
}

/// Next elapse of a timer as wall-clock time.
///
/// Calendar timers report `realtime`; `OnBootSec=`-style timers report a
/// `CLOCK_MONOTONIC` value that is shifted using both clocks' current readings.
/// When a timer has both, the earlier one wins.
pub fn next_elapse(
    realtime: u64,
    monotonic: u64,
    now_realtime: u64,
    now_monotonic: u64,
) -> Option<u64> {
    let shifted = timestamp(monotonic).map(|m| {
        if m >= now_monotonic {
            now_realtime.saturating_add(m - now_monotonic)
        } else {
            now_realtime.saturating_sub(now_monotonic - m)
        }
    });
    match (timestamp(realtime), shifted) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Local date and time, or a dash when there is none.
pub fn format_timestamp(usec: Option<u64>) -> String {
    usec.and_then(|t| glib::DateTime::from_unix_local((t / 1_000_000) as i64).ok())
        .and_then(|t| t.format("%Y-%m-%d %H:%M:%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".into())
}

/// Distance from `now`: "in 5m 0s" or "5m 0s ago".
pub fn relative_time(usec: u64, now: u64) -> String {
    if usec >= now {
        format!("in {}", format_duration((usec - now) / 1_000_000))
    } else {
        format!("{} ago", format_duration((now - usec) / 1_000_000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000_000;
    const UP: u64 = 5_000_000;

    #[test]
    fn unset_times_are_none() {
        assert_eq!(timestamp(0), None);
        assert_eq!(timestamp(u64::MAX), None);
        assert_eq!(next_elapse(0, 0, NOW, UP), None);
        assert_eq!(next_elapse(u64::MAX, u64::MAX, NOW, UP), None);
        assert_eq!(format_timestamp(None), "—");
    }

    #[test]
    fn monotonic_elapse_is_shifted_to_wall_clock() {
        assert_eq!(
            next_elapse(0, UP + 60_000_000, NOW, UP),
            Some(NOW + 60_000_000)
        );
        assert_eq!(
            next_elapse(0, UP - 1_000_000, NOW, UP),
            Some(NOW - 1_000_000)
        );
    }

    #[test]
    fn earliest_elapse_wins() {
        assert_eq!(next_elapse(NOW + 5, UP + 9, NOW, UP), Some(NOW + 5));
        assert_eq!(next_elapse(NOW + 9, UP + 5, NOW, UP), Some(NOW + 5));
    }

    #[test]
    fn relative_time_handles_past_and_future() {
        assert_eq!(relative_time(NOW + 65_000_000, NOW), "in 1m 5s");
        assert_eq!(relative_time(NOW - 5_000_000, NOW), "5s ago");
    }
}
