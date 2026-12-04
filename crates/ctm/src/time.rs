//! Time as ctm reads it: Unix seconds, no time crate. Civil dates from a
//! day's number (Howard Hinnant's algorithm), a date and a time of day
//! as text, and the [`Step`]s time is bucketed by (an hour, a day, a
//! week from Monday, a calendar month): what the timeline widget, the
//! date picker and the charts share.

/// Seconds in a minute.
pub const MINUTE: i64 = 60;
/// Seconds in an hour.
pub const HOUR: i64 = 60 * MINUTE;
/// Seconds in a day.
pub const DAY: i64 = 24 * HOUR;

/// How much time one bucket of the axis is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    /// An hour.
    Hour,
    /// A day.
    #[default]
    Day,
    /// A week, from Monday.
    Week,
    /// A calendar month.
    Month,
}

impl Step {
    /// Every step, the finest first.
    pub const ALL: [Self; 4] = [Self::Hour, Self::Day, Self::Week, Self::Month];

    /// Its name: `hour`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    /// The step one finer (`in`) or coarser, if there is one.
    #[must_use]
    pub fn zoomed(self, finer: bool) -> Option<Self> {
        let at = Self::ALL.iter().position(|step| *step == self)?;
        if finer {
            at.checked_sub(1).map(|at| Self::ALL[at])
        } else {
            Self::ALL.get(at + 1).copied()
        }
    }

    /// The start of the bucket `time` (local seconds) is in.
    #[must_use]
    pub fn floor(self, time: i64) -> i64 {
        match self {
            Self::Hour => time.div_euclid(HOUR) * HOUR,
            Self::Day => time.div_euclid(DAY) * DAY,
            Self::Week => {
                // 1970-01-01 was a Thursday: Monday is three days before.
                let days = time.div_euclid(DAY) + 3;
                (days - days.rem_euclid(7) - 3) * DAY
            }
            Self::Month => {
                let (year, month, _) = civil(time.div_euclid(DAY));
                days_from_civil(year, month, 1) * DAY
            }
        }
    }

    /// The start of the bucket after the one starting at `start`.
    #[must_use]
    pub fn next(self, start: i64) -> i64 {
        match self {
            Self::Hour => start + HOUR,
            Self::Day => start + DAY,
            Self::Week => start + 7 * DAY,
            Self::Month => {
                let (year, month, _) = civil(start.div_euclid(DAY));
                let (year, month) = if month == 12 {
                    (year + 1, 1)
                } else {
                    (year, month + 1)
                };
                days_from_civil(year, month, 1) * DAY
            }
        }
    }

    /// The start of the bucket before the one starting at `start`.
    #[must_use]
    pub fn previous(self, start: i64) -> i64 {
        self.floor(start - 1)
    }
}

/// The civil date (year, month 1–12, day 1–31) of day `days` since
/// 1970-01-01 (Howard Hinnant's algorithm).
#[must_use]
pub const fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (year, month as u32, day as u32)
}

/// The day since 1970-01-01 of a civil date.
#[must_use]
pub const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let month = month as i64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `time` (local seconds) as a date: `2026-11-28`.
#[must_use]
pub fn date_text(time: i64) -> String {
    let (year, month, day) = civil(time.div_euclid(DAY));
    format!("{year:04}-{month:02}-{day:02}")
}

/// `time` (local seconds) as a time of day: `05:05`.
#[must_use]
pub fn clock_text(time: i64) -> String {
    let of_day = time.rem_euclid(DAY);
    format!("{:02}:{:02}", of_day / HOUR, (of_day % HOUR) / MINUTE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip() {
        for (year, month, day) in [(1970, 1, 1), (2000, 2, 29), (2026, 11, 28), (1969, 12, 31)] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil(days), (year, month, day));
        }
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(clock_text(5 * HOUR + 5 * MINUTE), "05:05");
    }

    #[test]
    fn steps_floor_to_their_bucket() {
        let time = days_from_civil(2026, 11, 28) * DAY + 14 * HOUR + 30 * MINUTE;
        assert_eq!(date_text(Step::Day.floor(time)), "2026-11-28");
        assert_eq!(clock_text(Step::Hour.floor(time)), "14:00");
        // 2026-11-28 is a Saturday: its week starts Monday the 23rd.
        assert_eq!(date_text(Step::Week.floor(time)), "2026-11-23");
        assert_eq!(date_text(Step::Month.floor(time)), "2026-11-01");
        assert_eq!(
            date_text(Step::Month.next(Step::Month.floor(time))),
            "2026-12-01"
        );
    }
}
