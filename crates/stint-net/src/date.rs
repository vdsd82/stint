//! HTTP dates, as HTTP has them (RFC 9110, §5.6.7): one format to write, and
//! two older ones a recipient must also read.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// When `text` says, in any of HTTP's three formats: `Sun, 06 Nov 1994
/// 08:49:37 GMT`, `Sunday, 06-Nov-94 08:49:37 GMT` or `Sun Nov  6
/// 08:49:37 1994`. `None` when it says no such thing.
pub(crate) fn parse(text: &str) -> Option<SystemTime> {
    let parts: Vec<&str> = text
        .split([' ', '\t'])
        .filter(|part| !part.is_empty())
        .collect();
    // The first three are where the day, month and year stand; the fourth
    // is the clock. What names the weekday is only checked for its comma,
    // which says the format.
    let (day, month, year, clock) = match parts.as_slice() {
        [weekday, day, month, year, clock, ..] if weekday.ends_with(',') => {
            (*day, *month, *year, *clock)
        }
        [weekday, date, clock, ..] if weekday.ends_with(',') => {
            let mut date = date.split('-');
            let (day, month, year) = (date.next()?, date.next()?, date.next()?);
            (day, month, year, *clock)
        }
        [_, month, day, clock, year, ..] => (*day, *month, *year, *clock),
        _ => return None,
    };
    let day: u32 = day.parse().ok()?;
    let month = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))? as u32
        + 1;
    let mut year: i64 = year.parse().ok()?;
    // A year in two digits is this century's or the last one's.
    if (0..100).contains(&year) {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let (hour, rest) = clock.split_once(':')?;
    let (minute, second) = rest.split_once(':')?;
    let (hour, minute, second): (u32, u32, u32) = (
        hour.parse().ok()?,
        minute.parse().ok()?,
        second.parse().ok()?,
    );
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400
        + i64::from(hour) * 3_600
        + i64::from(minute) * 60
        + i64::from(second.min(59));
    // A leap second is not a second anyone keeps.
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds.try_into().ok()?))
}

/// Days since the Unix epoch on the date `year`-`month`-`day` of the
/// proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    // March on is this year's; January and February are the last of the one
    // before, so that the leap day ends a year rather than splitting one.
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let march_on = (month + 9) % 12;
    let day_of_year = (153 * i64::from(march_on) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds since the epoch, for comparing.
    fn seconds(text: &str) -> Option<u64> {
        parse(text)?
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|since| since.as_secs())
    }

    #[test]
    fn the_three_formats_say_the_same_moment() {
        // The examples of RFC 9110, §5.6.7.
        let same = Some(784_111_777);
        assert_eq!(seconds("Sun, 06 Nov 1994 08:49:37 GMT"), same);
        assert_eq!(seconds("Sunday, 06-Nov-94 08:49:37 GMT"), same);
        assert_eq!(seconds("Sun Nov  6 08:49:37 1994"), same);
    }

    #[test]
    fn case_and_surrounding_space_do_not_matter() {
        assert_eq!(
            seconds("  sun, 6 nov 1994 08:49:37 gmt "),
            Some(784_111_777)
        );
        assert_eq!(seconds("TUE, 29 FEB 2000 12:00:00 GMT"), Some(951_825_600));
    }

    #[test]
    fn what_is_not_a_date_is_none() {
        for text in [
            "",
            "06 Nov 1994",
            "Sun, 06 Nov 1994",
            "Sun, 32 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 25:49:37 GMT",
            "Sun, 06 XYZ 1994 08:49:37 GMT",
            "0",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
