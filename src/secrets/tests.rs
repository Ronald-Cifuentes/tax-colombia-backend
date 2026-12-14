use super::{SecretKey, Vault};

fn vault() -> Vault {
    Vault::new(
        dian_test_credentials::random_secret()
            .parse()
            .expect("valid key"),
    )
}

#[test]
fn keys_are_sixty_four_hexadecimal_digits_and_never_printed() {
    assert!("0011".parse::<SecretKey>().is_err());
    assert!("zz".repeat(32).parse::<SecretKey>().is_err());
    assert!("abc".parse::<SecretKey>().is_err());
    assert_eq!(
        format!(
            "{:?}",
            dian_test_credentials::random_secret()
                .parse::<SecretKey>()
                .expect("valid")
        ),
        "SecretKey(..)"
    );
}

#[test]
fn sealed_secrets_round_trip_and_plaintext_from_apidian_still_opens() {
    let vault = vault();
    let plaintext = dian_test_credentials::random_secret();
    let imported = dian_test_credentials::random_secret();
    let sealed = vault.seal(&plaintext);
    assert!(sealed.starts_with("enc1:"));
    assert_ne!(sealed, vault.seal(&plaintext));
    assert_eq!(vault.open(&sealed).as_deref(), Some(plaintext.as_str()));
    assert_eq!(vault.open(&imported).as_deref(), Some(imported.as_str()));
    assert_eq!(vault.open("enc1:%%%"), None);
    assert_eq!(vault.open("enc1:AAAA"), None);
    assert_eq!(vault.open(&format!("enc1:{}", "A".repeat(60))), None);
}

#[test]
fn token_keys_are_deterministic_fit_the_column_and_reveal_the_token() {
    let vault = vault();
    let token = crate::access::issue_token();
    let key = vault.token_key(&token);
    assert_eq!(key, vault.token_key(&token));
    assert!(key.len() <= 80 && Vault::is_token_key(&key));
    assert_eq!(vault.reveal_token(&key), Some(token));
    assert_eq!(vault.reveal_token("plaintext"), None);
    assert_eq!(vault.reveal_token("siv1:%%%"), None);
    assert_eq!(
        vault.reveal_token(&format!("siv1:{}", "A".repeat(40))),
        None
    );
}

#[test]
fn signatures_verify_only_their_message() {
    let vault = vault();
    let signature = vault.sign("7.1800000000");
    assert_eq!(signature.len(), 64);
    assert!(vault.verify("7.1800000000", &signature));
    assert!(!vault.verify("8.1800000000", &signature));
}
