use super::{
    digest, hash_password, issue_token, random_password, random_secret, same_secret,
    verify_password, well_formed,
};

#[test]
fn issued_tokens_are_random_and_prefixed() {
    let first = issue_token();
    assert_ne!(first, issue_token());
    assert!(well_formed(&first));
    assert_eq!(first.len(), 37);
    assert_eq!(digest("a").len(), 64);
}

#[test]
fn only_prefixed_base64_tokens_are_well_formed() {
    assert!(!well_formed(&digest("900123456")));
    assert!(!well_formed("dian_short"));
    assert!(!well_formed(&format!("dian_{}", "%".repeat(32))));
}

#[test]
fn argon2_and_laravel_bcrypt_passwords_are_verified() {
    let password = dian_test_credentials::random_secret();
    let other = dian_test_credentials::random_secret();
    let argon = hash_password(&password);
    assert_eq!(verify_password(&argon, &password), Some(false));
    assert_eq!(verify_password(&argon, &other), None);
    let laravel = bcrypt::hash_with_result(&password, 4)
        .expect("bcrypt hash")
        .format_for_version(bcrypt::Version::TwoY);
    assert!(laravel.starts_with("$2y$04$"));
    assert_eq!(verify_password(&laravel, &password), Some(true));
    assert_eq!(verify_password(&laravel, &other), None);
    assert_eq!(verify_password("no es un hash", &password), None);
}

#[test]
fn secrets_compare_in_constant_time_by_value() {
    let secret = dian_test_credentials::random_secret();
    assert!(same_secret(&secret, &secret.clone()));
    assert!(!same_secret(&secret, &format!("{secret} ")));
    assert_eq!(random_secret().len(), 64);
}

#[test]
fn passwords_are_random_and_hashed_with_argon2() {
    let password = random_password(16);
    assert_eq!(password.chars().count(), 16);
    assert_ne!(password, random_password(16));
    let hashed = hash_password(&password);
    assert!(hashed.starts_with("$argon2id$"));
    assert!(!hashed.contains(&password));
}
