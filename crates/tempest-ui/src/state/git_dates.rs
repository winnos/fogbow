//! Gregorian dates in the author's recorded offset, independent of the system zone.

pub fn parse_tz(tz: &str) -> Option<i32> {
    let [
        sign @ (b'+' | b'-'),
        h1 @ b'0'..=b'9',
        h2 @ b'0'..=b'9',
        m1 @ b'0'..=b'9',
        m2 @ b'0'..=b'9',
    ] = *tz.as_bytes()
    else {
        return None;
    };
    let pair = |a, b| i32::from(a - b'0') * 10 + i32::from(b - b'0');
    let (hours, minutes) = (pair(h1, h2), pair(m1, m2));
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    Some((hours * 60 + minutes) * if sign == b'-' { -1 } else { 1 })
}

pub fn ymd(unix: i64, offset_minutes: i32) -> String {
    let days = unix
        .saturating_add(i64::from(offset_minutes) * 60)
        .div_euclid(86_400);
    // March-based Gregorian calendar, in 400-year cycles from 0000-03-01.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year_in_era = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let year = year_in_era + era * 400;
    let day_in_year = day - (365 * year_in_era + year_in_era / 4 - year_in_era / 100);
    let month_from_march = (5 * day_in_year + 2) / 153;
    let day = day_in_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = year + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ymd_uses_the_given_offset() {
        assert_eq!(parse_tz("+0700"), Some(420));
        assert_eq!(parse_tz("-0330"), Some(-210));
        assert_eq!(parse_tz("+0760"), None);
        assert_eq!(parse_tz("+0é0"), None);
        assert_eq!(ymd(0, -210), "1969-12-31");
        assert_eq!(ymd(-1, 420), "1970-01-01");
        assert_eq!(ymd(951_804_000, 0), "2000-02-29");
        assert_eq!(ymd(1_741_046_400, 0), "2025-03-04");
    }
}
