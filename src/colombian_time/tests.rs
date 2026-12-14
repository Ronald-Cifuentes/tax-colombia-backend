use chrono::{NaiveDate, NaiveDateTime};

use super::{days_between, now, plus_months, serialized, today};

fn moment(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").expect("valid moment")
}

fn day(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("valid day")
}

#[test]
fn local_moments_serialize_like_laravel_in_utc() {
    assert_eq!(
        serialized(moment("2026-12-11 11:35:43")),
        "2026-12-11T16:35:43.000000Z"
    );
    assert_eq!(
        serialized(moment("2026-12-31 22:00:00")),
        "2027-01-01T03:00:00.000000Z"
    );
}

#[test]
fn today_is_the_local_date_of_now() {
    assert!(today() <= now().date());
}

#[test]
fn days_between_is_signed() {
    assert_eq!(days_between(day("2026-12-11"), day("2030-01-19")), 1135);
    assert_eq!(days_between(day("2026-12-11"), day("2026-12-01")), -10);
}

#[test]
fn months_overflow_like_php_strtotime() {
    assert_eq!(
        plus_months(moment("2026-01-31 10:00:00"), 1),
        moment("2026-03-03 10:00:00")
    );
    assert_eq!(
        plus_months(moment("2028-02-29 08:30:00"), 12),
        moment("2029-03-01 08:30:00")
    );
    assert_eq!(
        plus_months(moment("2026-01-15 10:00:00"), 12),
        moment("2027-01-15 10:00:00")
    );
    assert_eq!(plus_months(NaiveDateTime::MAX, 1), NaiveDateTime::MAX);
}
