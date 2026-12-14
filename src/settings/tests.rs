use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{DIAN_HABILITATION, DIAN_PRODUCTION, DianEndpoints, Problem, Settings};
use crate::client_address::TrustedProxies;

static FILES: AtomicU64 = AtomicU64::new(0);

struct SecretFile(PathBuf);

impl SecretFile {
    fn holding(content: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "dian-server-secret-{}-{}",
            std::process::id(),
            FILES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, content).expect("secret file");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("UTF-8 temporary path")
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn settings(pairs: &[(&str, &str)]) -> Result<Settings, super::SettingsError> {
    let mut values: HashMap<String, String> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    let defaults = [
        ("SECRETS_KEY", dian_test_credentials::random_secret()),
        ("DATABASE_URL", "mysql://127.0.0.1:3306/db_api".to_owned()),
    ];
    for (variable, default) in defaults {
        if !values.contains_key(&format!("{variable}_FILE")) {
            values.entry(variable.to_owned()).or_insert(default);
        }
    }
    Settings::from_lookup(|key| values.get(key).cloned())
}

#[test]
fn defaults_follow_apidian_with_secure_overrides() {
    let defaults = settings(&[]).expect("defaults are valid");
    assert_eq!(defaults.address.to_string(), "0.0.0.0:8080");
    assert_eq!(defaults.operator_key, None);
    assert!(defaults.registration);
    assert!(!defaults.public_download);
    assert_eq!(defaults.cors_origins, Vec::<String>::new());
    assert_eq!(defaults.requests_per_minute, 60);
    assert_eq!(defaults.dian.production, DIAN_PRODUCTION);
    assert_eq!(defaults.dian.habilitation, DIAN_HABILITATION);
    assert_eq!(defaults.dian.website, "https://www.dian.gov.co");
    assert!(defaults.documents.send_customer_credentials);
}

#[test]
fn values_are_read_and_normalized() {
    let operator = dian_test_credentials::random_secret();
    let configured = settings(&[
        ("APP_URL", "https://api.example.com/"),
        ("API_KEY", operator.as_str()),
        (
            "CORS_ALLOWED_ORIGINS",
            " https://a.example ,, https://b.example ",
        ),
        ("MAIL_PORT", "2525"),
        ("ALLOW_PUBLIC_DOWNLOAD", "true"),
    ])
    .expect("configuration is valid");
    assert_eq!(configured.public_url, "https://api.example.com");
    assert_eq!(configured.operator_key.as_deref(), Some(operator.as_str()));
    assert_eq!(
        configured.cors_origins,
        ["https://a.example", "https://b.example"]
    );
    assert_eq!(configured.mail.port, 2525);
    assert!(configured.public_download);
}

#[test]
fn empty_operator_key_disables_operator_routes() {
    assert_eq!(
        settings(&[("API_KEY", "")]).expect("valid").operator_key,
        None
    );
}

#[test]
fn invalid_values_name_the_variable() {
    let error = settings(&[("MAIL_PORT", "smtp")]).expect_err("port must be numeric");
    assert_eq!(error.variable, "MAIL_PORT");
    assert_eq!(
        error.to_string(),
        "environment variable MAIL_PORT has an invalid value: \"smtp\""
    );
}

#[test]
fn environment_selects_dian_endpoint() {
    let endpoints = DianEndpoints {
        production: "p".to_owned(),
        habilitation: "h".to_owned(),
        website: "w".to_owned(),
        catalog_production: "cp".to_owned(),
        catalog_habilitation: "ch".to_owned(),
    };
    assert_eq!(endpoints.for_environment(1), "p");
    assert_eq!(endpoints.for_environment(2), "h");
}

#[test]
fn process_environment_is_readable() {
    let required = ["DATABASE_URL", "SECRETS_KEY"];
    assert!(
        Settings::from_environment()
            .err()
            .is_none_or(|error| required.contains(&error.variable))
    );
}

#[test]
fn credential_mailing_switch_must_be_a_boolean() {
    assert_eq!(
        settings(&[("APPLY_SEND_CUSTOMER_CREDENTIALS", "quizas")])
            .expect_err("invalid")
            .variable,
        "APPLY_SEND_CUSTOMER_CREDENTIALS"
    );
    assert!(
        !settings(&[("APPLY_SEND_CUSTOMER_CREDENTIALS", "false")])
            .expect("valid")
            .documents
            .send_customer_credentials
    );
}

#[test]
fn a_secrets_key_is_required() {
    let error = settings(&[("SECRETS_KEY", "")]).expect_err("missing");
    assert_eq!(
        (error.variable, &error.problem),
        ("SECRETS_KEY", &Problem::Missing)
    );
    assert_eq!(
        error.to_string(),
        "environment variable SECRETS_KEY or SECRETS_KEY_FILE is required"
    );
}

#[test]
fn invalid_secrets_are_never_printed() {
    let leaked = "not-a-hexadecimal-secrets-key";
    let error = settings(&[("SECRETS_KEY", leaked)]).expect_err("invalid");
    assert_eq!(error.problem, Problem::Invalid(None));
    assert_eq!(
        error.to_string(),
        "environment variable SECRETS_KEY has an invalid value"
    );
    assert!(!format!("{error:?}").contains(leaked));
}

#[test]
fn secrets_are_read_from_files_without_their_line_ending() {
    let key = dian_test_credentials::random_secret();
    let operator = dian_test_credentials::random_secret();
    let password = dian_test_credentials::random_secret();
    let database = SecretFile::holding("mysql://user_api@127.0.0.1:3306/db_api\n");
    let secrets_key = SecretFile::holding(&format!("{key}\r\n"));
    let api_key = SecretFile::holding(&format!("{operator}\n"));
    let mail_password = SecretFile::holding(&format!("{password}\n\n"));
    let configured = settings(&[
        ("DATABASE_URL_FILE", database.path()),
        ("SECRETS_KEY_FILE", secrets_key.path()),
        ("API_KEY", ""),
        ("API_KEY_FILE", api_key.path()),
        ("MAIL_PASSWORD_FILE", mail_password.path()),
    ])
    .expect("secrets from files");
    assert_eq!(
        configured.database_url,
        "mysql://user_api@127.0.0.1:3306/db_api"
    );
    assert_eq!(configured.secrets_key, key.parse().expect("valid key"));
    assert_eq!(configured.operator_key, Some(operator));
    assert_eq!(configured.mail.password, password);
}

#[test]
fn a_secret_set_both_directly_and_through_a_file_is_rejected() {
    let file = SecretFile::holding("from-file");
    let error =
        settings(&[("API_KEY", "direct"), ("API_KEY_FILE", file.path())]).expect_err("ambiguous");
    assert_eq!(
        (error.variable, &error.problem),
        ("API_KEY", &Problem::Conflicting)
    );
    assert_eq!(
        error.to_string(),
        "environment variables API_KEY and API_KEY_FILE are both set; set only one"
    );
}

#[test]
fn unreadable_or_oversized_secret_files_are_rejected() {
    let missing = std::env::temp_dir().join("dian-server-secret-that-does-not-exist");
    let missing = missing.to_str().expect("UTF-8 temporary path");
    let error = settings(&[("MAIL_PASSWORD_FILE", missing)]).expect_err("unreadable");
    assert_eq!(error.variable, "MAIL_PASSWORD");
    assert!(
        error.to_string().starts_with(&format!(
            "environment variable MAIL_PASSWORD_FILE names an unreadable file: {missing}: "
        )),
        "{error}"
    );
    let oversized = SecretFile::holding(&"x".repeat(super::SECRET_FILE_BYTES + 1));
    let error = settings(&[("DATABASE_URL_FILE", oversized.path())]).expect_err("oversized");
    assert_eq!(
        error.problem,
        Problem::Unreadable(format!(
            "{}: the file is larger than 64 KiB",
            oversized.path()
        ))
    );
}

#[test]
fn pdftotext_is_optional() {
    assert_eq!(
        settings(&[("PDFTOTEXT_PATH", "/usr/bin/pdftotext")])
            .expect("configured")
            .pdftotext,
        Some("/usr/bin/pdftotext".into())
    );
    assert_eq!(
        settings(&[("PDFTOTEXT_PATH", "")])
            .expect("blank")
            .pdftotext,
        None
    );
}

#[test]
fn a_database_url_is_required() {
    assert_eq!(
        settings(&[("DATABASE_URL", "")])
            .expect_err("missing")
            .variable,
        "DATABASE_URL"
    );
}

#[test]
fn trusted_proxies_are_parsed_and_invalid_ranges_are_rejected() {
    assert_eq!(
        settings(&[]).expect("defaults").trusted_proxies,
        TrustedProxies::default()
    );
    assert_eq!(
        settings(&[("TRUSTED_PROXIES", " 172.18.0.0/16, 10.0.0.1 ")])
            .expect("valid")
            .trusted_proxies,
        "172.18.0.0/16,10.0.0.1".parse().expect("same list")
    );
    assert_eq!(
        settings(&[("TRUSTED_PROXIES", "172.18.0.0/40")])
            .expect_err("invalid")
            .to_string(),
        "environment variable TRUSTED_PROXIES has an invalid value: \"172.18.0.0/40\""
    );
}
