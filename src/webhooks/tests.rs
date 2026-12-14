use std::fmt::Write;

use chrono::NaiveDateTime;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use super::{reported, retry_at, signature};

#[test]
fn signatures_are_hmac_sha256_over_timestamp_and_body() {
    let secret = dian_test_credentials::random_secret();
    let mut expected = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).expect("key");
    expected.update(b"1700000000.{\"event\":\"x\"}");
    let digest: String =
        expected
            .finalize()
            .into_bytes()
            .iter()
            .fold(String::new(), |mut text, byte| {
                write!(text, "{byte:02x}").expect("hexadecimal digest");
                text
            });
    assert_eq!(
        signature(&secret, 1_700_000_000, "{\"event\":\"x\"}"),
        digest
    );
    let other = dian_test_credentials::random_secret();
    assert_ne!(signature(&secret, 1, "body"), signature(&other, 1, "body"));
    assert_ne!(signature(&secret, 1, "body"), signature(&secret, 2, "body"));
    assert_eq!(signature(&secret, 1, "body").len(), 64);
}

#[test]
fn retries_back_off_exponentially_with_a_ceiling() {
    let now =
        NaiveDateTime::parse_from_str("2026-12-11 10:00:00", "%Y-%m-%d %H:%M:%S").expect("moment");
    assert_eq!((retry_at(now, 1) - now).num_seconds(), 60);
    assert_eq!((retry_at(now, 3) - now).num_seconds(), 240);
    assert_eq!((retry_at(now, 25) - now).num_seconds(), 30 * 1024);
}

#[test]
fn failed_delivery_rounds_are_reported_without_stopping_the_worker() {
    reported(Ok(()));
    reported(Err(sqlx::Error::PoolClosed));
}
