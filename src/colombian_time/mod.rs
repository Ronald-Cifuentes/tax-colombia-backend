use chrono::{Datelike, Days, FixedOffset, Months, NaiveDate, NaiveDateTime, TimeDelta, Utc};

#[cfg(test)]
mod tests;

const BOGOTA_OFFSET_SECONDS: i32 = -5 * 3600;

#[must_use]
pub fn now() -> NaiveDateTime {
    let bogota =
        FixedOffset::east_opt(BOGOTA_OFFSET_SECONDS).expect("Colombia keeps a fixed UTC-5 offset");
    Utc::now().with_timezone(&bogota).naive_local()
}

#[must_use]
pub fn today() -> NaiveDate {
    now().date()
}

#[must_use]
pub fn serialized(local: NaiveDateTime) -> String {
    (local - TimeDelta::seconds(i64::from(BOGOTA_OFFSET_SECONDS)))
        .format("%Y-%m-%dT%H:%M:%S%.6fZ")
        .to_string()
}

#[must_use]
pub fn days_between(from: NaiveDate, to: NaiveDate) -> i64 {
    (to - from).num_days()
}

#[must_use]
pub fn plus_months(local: NaiveDateTime, months: u32) -> NaiveDateTime {
    local
        .with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(months)))
        .and_then(|first| first.checked_add_days(Days::new(u64::from(local.day0()))))
        .unwrap_or(local)
}
