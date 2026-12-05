//! FILETIME to an ISO-8601 UTC string, with the standard library only.
//!
//! [MS-DTYP] 2.3.3 (read with the openspecs tools): a FILETIME is a 64-bit value, the number of
//! 100-nanosecond intervals since January 1, 1601, UTC. The conversion below counts whole days
//! from that epoch and turns the day number into a proleptic Gregorian date (Howard Hinnant's
//! `civil_from_days`). Every step is checked; a value whose year would not fit four digits
//! (past 9999-12-31T23:59:59.9999999Z) has no ISO form here and yields `None`.

/// 100-nanosecond ticks per second.
const TICKS_PER_SECOND: u64 = 10_000_000;
/// Seconds per day.
const SECONDS_PER_DAY: u64 = 86_400;
/// Days from 1601-01-01 to 1970-01-01.
const DAYS_1601_TO_1970: i64 = 134_774;
/// Days from 0000-03-01 to 1970-01-01 (the epoch of `civil_from_days`).
const DAYS_0000_TO_1970: i64 = 719_468;

/// `raw` as `YYYY-MM-DDThh:mm:ss.fffffffZ`, or `None` when the year is beyond 9999.
pub fn to_iso(raw: u64) -> Option<String> {
    let seconds = raw / TICKS_PER_SECOND;
    let ticks = raw % TICKS_PER_SECOND;
    let days = i64::try_from(seconds / SECONDS_PER_DAY).ok()?;
    let of_day = seconds % SECONDS_PER_DAY;
    // Days since 0000-03-01.
    let z = days
        .checked_sub(DAYS_1601_TO_1970)?
        .checked_add(DAYS_0000_TO_1970)?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe
        .checked_add(era.checked_mul(400)?)?
        .checked_add(i64::from(month <= 2))?;
    if !(0..=9999).contains(&year) {
        return None;
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ticks:07}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::to_iso;

    #[test]
    fn the_filetime_epoch_and_the_unix_epoch() {
        assert_eq!(to_iso(0).unwrap(), "1601-01-01T00:00:00.0000000Z");
        assert_eq!(
            to_iso(116_444_736_000_000_000).unwrap(),
            "1970-01-01T00:00:00.0000000Z"
        );
    }

    #[test]
    fn a_leap_day_and_fractions() {
        // 2000-02-29T12:34:56.1234567Z = 946_684_800 + 59 * 86_400 + 45_296 Unix seconds.
        let unix = 946_684_800u64 + 59 * 86_400 + 45_296;
        let raw = (unix + 11_644_473_600) * 10_000_000 + 1_234_567;
        assert_eq!(to_iso(raw).unwrap(), "2000-02-29T12:34:56.1234567Z");
    }

    #[test]
    fn the_last_representable_year_and_beyond() {
        assert_eq!(
            to_iso(2_650_467_743_999_999_999).unwrap(),
            "9999-12-31T23:59:59.9999999Z"
        );
        assert_eq!(to_iso(2_650_467_744_000_000_000), None);
        assert_eq!(to_iso(u64::MAX), None);
    }
}
