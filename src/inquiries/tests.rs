use dian_signature::Credentials;

use super::inquiry_of;
use crate::companies::CertificateState;

#[test]
fn certificate_states_become_inquiries_or_refusals() {
    let keystore = dian_test_credentials::modern();
    let credentials = Credentials::from_pkcs12(&keystore.pkcs12, &keystore.password)
        .expect("generated certificate");
    let valid = inquiry_of(CertificateState::Valid {
        credentials: Box::new(credentials),
        days_left: 9,
    });
    assert!(valid.is_ok_and(|inquiry| inquiry.days_left == 9));
    for state in [
        CertificateState::Expired,
        CertificateState::Missing,
        CertificateState::Unreadable("x".to_owned()),
    ] {
        assert_eq!(inquiry_of(state).err().expect("refusal").status(), 200);
    }
}
