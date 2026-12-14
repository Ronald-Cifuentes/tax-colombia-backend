use chrono::NaiveDateTime;

use super::{MIXED, MONTHLY, PACKAGE, YEARLY, elapsed_months, exhausted};

fn moment(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("moment")
}

#[test]
fn elapsed_months_match_php_date_intervals() {
    assert_eq!(
        elapsed_months(moment("2026-01-15 10:00"), moment("2026-02-15 10:00")),
        1
    );
    assert_eq!(
        elapsed_months(moment("2026-01-15 10:00"), moment("2026-02-15 09:59")),
        0
    );
    assert_eq!(
        elapsed_months(moment("2026-01-31 10:00"), moment("2026-02-28 10:00")),
        0
    );
    assert_eq!(
        elapsed_months(moment("2025-12-11 10:00"), moment("2026-12-11 10:00")),
        12
    );
}

#[test]
fn exhausted_plans_fall_through_like_the_php_switch() {
    assert_eq!(exhausted(1, 1, 0, 10), Some(MONTHLY));
    assert_eq!(exhausted(1, 0, 10, 10), Some(MONTHLY));
    assert_eq!(exhausted(1, 0, 9, 10), None);
    assert_eq!(exhausted(2, 12, 0, 10), Some(YEARLY));
    assert_eq!(exhausted(2, 11, 10, 10), Some(YEARLY));
    assert_eq!(exhausted(2, 11, 9, 10), None);
    assert_eq!(exhausted(3, 40, 10, 10), Some(PACKAGE));
    assert_eq!(exhausted(3, 40, 9, 10), None);
    assert_eq!(exhausted(7, 40, 99, 10), None);
    assert!(MIXED.contains("plan mixto"));
}
