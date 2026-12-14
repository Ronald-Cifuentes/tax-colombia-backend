use std::time::{Duration, Instant};

use super::{Throttle, Verdict};

#[test]
fn clients_get_a_fixed_window_quota() {
    let throttle = Throttle::new(2);
    let start = Instant::now();
    assert!(matches!(
        throttle.admit("a", start),
        Verdict::Allowed { remaining: 1 }
    ));
    assert!(matches!(
        throttle.admit("a", start),
        Verdict::Allowed { remaining: 0 }
    ));
    assert!(matches!(
        throttle.admit("a", start + Duration::from_secs(20)),
        Verdict::Limited { retry_after: 40 }
    ));
    assert!(matches!(
        throttle.admit("b", start),
        Verdict::Allowed { remaining: 1 }
    ));
    assert!(matches!(
        throttle.admit("a", start + Duration::from_secs(61)),
        Verdict::Allowed { remaining: 1 }
    ));
    assert!(matches!(
        throttle.admit("a", start + Duration::from_secs(62)),
        Verdict::Allowed { remaining: 0 }
    ));
    assert!(matches!(
        throttle.admit(
            "a",
            start + Duration::from_secs(61) + Duration::from_millis(59_999)
        ),
        Verdict::Limited { retry_after: 1 }
    ));
    assert_eq!(throttle.limit(), 2);
}

#[test]
fn expired_windows_are_evicted_when_the_table_is_full() {
    let throttle = Throttle::new(1);
    let start = Instant::now();
    for client in 0..super::TRACKED_CLIENTS {
        throttle.admit(&client.to_string(), start);
    }
    assert!(matches!(
        throttle.admit("fresh", start + Duration::from_secs(120)),
        Verdict::Allowed { remaining: 0 }
    ));
    assert_eq!(throttle.windows.lock().expect("lock").len(), 1);
}
