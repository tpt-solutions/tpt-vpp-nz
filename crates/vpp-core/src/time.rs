// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trading-period time handling for the NZ electricity market.
//!
//! Trading periods are 30 minutes (wholesale settlement) or 5 minutes
//! (dispatch). They are aligned to UTC boundaries, which is correct for every
//! NZ offset that is a whole multiple of 30 minutes. Chatham Islands
//! (+12:45) is not handled here.
//!
//! Local trading-period numbers follow the NZ day, which is 46, 48 or 50
//! periods long across DST changes. The number is counted from local
//! midnight in elapsed real time, so the 2 am repeat and skipped hour are
//! handled without special cases.

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

/// The New Zealand market time zone.
pub const NZ_TZ: Tz = chrono_tz::Pacific::Auckland;

/// Length of one interval in the market.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    HalfHour,
    FiveMinute,
}

impl Interval {
    pub fn duration(self) -> Duration {
        match self {
            Self::HalfHour => Duration::minutes(30),
            Self::FiveMinute => Duration::minutes(5),
        }
    }
}

/// Start of the interval containing `ts`, aligned to UTC.
pub fn interval_start(ts: DateTime<Utc>, interval: Interval) -> DateTime<Utc> {
    let secs = interval.duration().num_seconds();
    let floored = ts.timestamp().div_euclid(secs) * secs;
    DateTime::from_timestamp(floored, 0).unwrap_or(ts)
}

/// A half-hour trading period on a New Zealand local date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NzTradingPeriod {
    pub date: NaiveDate,
    /// 1-based. Usually 1..=48, and 1..=46 or 1..=50 on DST-change days.
    pub number: u8,
}

/// The NZ trading period containing `ts`.
pub fn nz_trading_period(ts: DateTime<Utc>) -> NzTradingPeriod {
    let local = ts.with_timezone(&NZ_TZ);
    let date = local.date_naive();
    let midnight = date
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| NZ_TZ.from_local_datetime(&naive).earliest())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or(ts);
    let elapsed_minutes = (ts - midnight).num_minutes();
    let number = u8::try_from(elapsed_minutes / 30 + 1).unwrap_or(u8::MAX);
    NzTradingPeriod { date, number }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .expect("valid test time")
    }

    #[test]
    fn interval_start_aligns_to_boundaries() {
        let ts = utc(2026, 12, 17, 3, 17);
        assert_eq!(
            interval_start(ts, Interval::HalfHour),
            utc(2026, 12, 17, 3, 0)
        );
        assert_eq!(
            interval_start(utc(2026, 12, 17, 3, 32), Interval::HalfHour),
            utc(2026, 12, 17, 3, 30)
        );
        assert_eq!(
            interval_start(utc(2026, 12, 17, 3, 7), Interval::FiveMinute),
            utc(2026, 12, 17, 3, 5)
        );
    }

    #[test]
    fn ordinary_day_has_48_periods() {
        // 2026-06-01 is NZST (+12). Local midnight is 12:00 UTC on 31 May.
        let first = nz_trading_period(utc(2026, 5, 31, 12, 0));
        let last = nz_trading_period(utc(2026, 6, 1, 11, 59));
        assert_eq!(first.number, 1);
        assert_eq!(last.number, 48);
        assert_eq!(
            first.date,
            NaiveDate::from_ymd_opt(2026, 6, 1).expect("date")
        );
    }

    #[test]
    fn spring_forward_day_has_46_periods() {
        // NZ DST starts on the last Sunday of September (2026-09-27): 2 am -> 3 am.
        // Local midnight is 12:00 UTC on 26 Sep. The day is 23 h long, so the
        // last (46th) half-hour starts 22.5 h after midnight: 10:30 UTC on 27 Sep.
        let last = nz_trading_period(utc(2026, 9, 27, 10, 30));
        assert_eq!(last.number, 46);
        let first = nz_trading_period(utc(2026, 9, 26, 12, 0));
        assert_eq!(first.number, 1);
    }

    #[test]
    fn fall_back_day_has_50_periods() {
        // NZ DST ends on the first Sunday of April (2026-04-05): 3 am -> 2 am.
        // Local midnight is 11:00 UTC on 4 Apr (+13). The day is 25 h long, so the
        // last (50th) half-hour starts 24.5 h after midnight: 11:30 UTC on 5 Apr.
        let last = nz_trading_period(utc(2026, 4, 5, 11, 30));
        assert_eq!(last.number, 50);
    }
}
