//! The time of day on this computer's own clock.
//!
//! One question lives here: what minute of the day is it on the wall clock? The notification rules have quiet hours
//! ("23:00 to 07:00") that mean the person's own time, not UTC.

/// The minute of the day on the local clock, counted from midnight.
///
/// # Returns
/// A number from 0 to 1439. When the system cannot say what the local zone is (a system that is not checked yet) the
/// answer is the minute of the day in UTC, which is wrong by the zone's offset but never out of range.
// TEST:clock::tests[the_minute_of_the_day_is_in_range]
pub fn local_minute_of_day() -> u32 {
    imp::local_minute_of_day()
}

/// macOS and Linux: the C library converts the time to the local zone.
#[cfg(unix)]
mod imp {
    /// See [`super::local_minute_of_day`].
    pub(super) fn local_minute_of_day() -> u32 {
        // SAFETY: `time` with a null pointer only returns the time; `localtime_r` writes into the `tm` we own and reads
        // the `time_t` we own, and keeps no pointer after it returns.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut parts: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut parts).is_null() {
                return super::utc_minute_of_day();
            }
            let minute = parts.tm_hour * 60 + parts.tm_min;
            u32::try_from(minute).map_or(0, |m| m.min(1439))
        }
    }
}

/// Windows: not answered yet (checked on that system when it is built, see AGENTS.md rule 6).
#[cfg(not(unix))]
mod imp {
    /// See [`super::local_minute_of_day`].
    pub(super) fn local_minute_of_day() -> u32 {
        super::utc_minute_of_day()
    }
}

/// The minute of the day in UTC, from the system clock.
fn utc_minute_of_day() -> u32 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ((seconds % 86_400) / 60) as u32
}

#[cfg(test)]
mod tests {
    use super::{local_minute_of_day, utc_minute_of_day};

    #[test]
    fn the_minute_of_the_day_is_in_range() {
        assert!(local_minute_of_day() < 1440);
        assert!(utc_minute_of_day() < 1440);
    }
}
