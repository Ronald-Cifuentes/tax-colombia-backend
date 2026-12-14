use serde_json::json;

use super::{credentials, decoded};

#[test]
fn certificates_must_be_valid_base64_pkcs12() {
    assert!(decoded("").is_none());
    assert!(decoded("not base64!").is_none());
    assert_eq!(decoded("YWJj"), Some(b"abc".to_vec()));
    let invalid = credentials(
        &json!({"certificate": "%%%", "password": dian_test_credentials::random_secret()}),
    )
    .err()
    .expect("invalid base64");
    assert_eq!(invalid.status(), 422);
    let unreadable = credentials(
        &json!({"certificate": "YWJj", "password": dian_test_credentials::random_secret()}),
    )
    .err()
    .expect("not a PKCS#12 file");
    assert_eq!(unreadable.status(), 422);
}
