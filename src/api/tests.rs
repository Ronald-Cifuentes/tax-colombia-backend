use axum::response::IntoResponse;

use super::Failure;
use crate::validation::Errors;

#[test]
fn every_failure_has_its_status() {
    let failures = [
        (Failure::Unauthenticated, 401),
        (Failure::Disabled, 403),
        (Failure::Forbidden("prohibido".to_owned()), 403),
        (Failure::NotFound("ausente".to_owned()), 404),
        (Failure::Invalid(Errors::single("campo", "inválido")), 422),
        (Failure::TooManyRequests(3), 429),
        (Failure::Contention("deadlock".to_owned()), 503),
        (Failure::from(sqlx::Error::RowNotFound), 500),
        (Failure::from(std::io::Error::other("disco lleno")), 500),
    ];
    for (failure, status) in failures {
        assert_eq!(failure.into_response().status(), status);
    }
}

#[test]
fn broken_invariants_and_rejected_requests_have_their_own_failures() {
    assert_eq!(Failure::invariant(Some(7), "a value").expect("present"), 7);
    assert_eq!(
        Failure::invariant::<u8>(None, "a value")
            .expect_err("absent")
            .into_response()
            .status(),
        500
    );
    assert_eq!(
        Failure::rejected("bad request").into_response().status(),
        422
    );
}

#[test]
fn deadlocks_and_lock_timeouts_are_contention() {
    assert!(super::failure::contended(Some(1213)));
    assert!(super::failure::contended(Some(1205)));
    assert!(!super::failure::contended(Some(1062)));
    assert!(!super::failure::contended(None));
    assert!(matches!(
        Failure::classified(true, "x".to_owned()),
        Failure::Contention(_)
    ));
    assert!(matches!(
        Failure::classified(false, "x".to_owned()),
        Failure::Internal(_)
    ));
}

fn attempts(
    outcomes: Vec<Result<u32, Failure>>,
) -> impl FnMut() -> std::future::Ready<Result<u32, Failure>> {
    let mut outcomes = outcomes.into_iter();
    move || std::future::ready(outcomes.next().unwrap_or(Ok(0)))
}

fn contention() -> Result<u32, Failure> {
    Err(Failure::Contention("deadlock".to_owned()))
}

#[tokio::test(start_paused = true)]
async fn contended_transactions_are_retried_a_bounded_number_of_times() {
    let recovered = super::retried(attempts(vec![contention(), contention(), Ok(3)])).await;
    assert!(matches!(recovered, Ok(3)));
    let exhausted = super::retried(attempts(vec![
        contention(),
        contention(),
        contention(),
        contention(),
        Ok(5),
    ]))
    .await;
    assert!(matches!(exhausted, Err(Failure::Contention(_))));
    let failed = super::retried(attempts(vec![
        Err(Failure::Internal("broken".to_owned())),
        Ok(1),
    ]))
    .await;
    assert!(matches!(failed, Err(Failure::Internal(_))));
}
