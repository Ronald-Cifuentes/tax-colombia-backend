use std::sync::LazyLock;

use serde_json::json;

use super::{Letter, Mailer, Smtp, content_type};
use crate::companies::User;
use crate::settings::MailDefaults;

static COMPANY_PASSWORD: LazyLock<String> = LazyLock::new(dian_test_credentials::random_secret);
static DEFAULT_PASSWORD: LazyLock<String> = LazyLock::new(dian_test_credentials::random_secret);

fn user(host: Option<&str>) -> User {
    User {
        id: 1,
        name: "EMPRESA".to_owned(),
        email: "empresa@example.com".to_owned(),
        api_token: None,
        id_administrator: None,
        mail_host: host.map(str::to_owned),
        mail_port: Some("2525".to_owned()),
        mail_username: Some("user".to_owned()),
        mail_password: Some(COMPANY_PASSWORD.clone()),
        mail_encryption: Some("tls".to_owned()),
        mail_from_address: None,
        mail_from_name: Some("Empresa".to_owned()),
        email_verified_at: None,
        status: false,
        can_rips: false,
        can_health: false,
        code_service_provider: None,
        document_number: None,
        document_type_id: None,
        url_fevrips: None,
        created_at: None,
        updated_at: None,
    }
}

fn defaults() -> MailDefaults {
    MailDefaults {
        host: "smtp.default".to_owned(),
        port: 587,
        username: "default-user".to_owned(),
        password: DEFAULT_PASSWORD.clone(),
        encryption: "tls".to_owned(),
        from_address: String::new(),
        from_name: "Default".to_owned(),
    }
}

#[test]
fn request_parameters_win_over_company_and_defaults() {
    let request = json!({"host": "smtp.request", "port": 465, "username": "r", "password": dian_test_credentials::random_secret(), "encryption": "ssl", "from_address": "r@x.co", "from_name": "R"});
    let chosen = Smtp::resolve(Some(&request), &user(Some("smtp.company")), &defaults());
    assert_eq!(chosen.host, "smtp.request");
    assert_eq!(chosen.port, "465");
    assert_eq!(chosen.from_address, "r@x.co");
}

#[test]
fn company_settings_win_over_defaults_and_fill_the_sender() {
    let chosen = Smtp::resolve(None, &user(Some("smtp.company")), &defaults());
    assert_eq!(chosen.host, "smtp.company");
    assert_eq!(chosen.from_address, "user");
    assert_eq!(chosen.from_name, "Empresa");
}

#[test]
fn incomplete_company_settings_fall_back_to_defaults() {
    let chosen = Smtp::resolve(Some(&json!("not an object")), &user(None), &defaults());
    assert_eq!(
        chosen,
        Smtp {
            from_address: "default-user".to_owned(),
            ..Smtp::defaults(&defaults())
        }
    );
    assert!(Smtp::from_request(Some(&json!({"port": "25"}))).is_none());
    let mut named = defaults();
    named.from_address = "noreply@x.co".to_owned();
    let mut anonymous = Smtp::defaults(&named);
    anonymous.from_name = String::new();
    assert_eq!(
        Smtp::resolve(None, &user(None), &named).from_address,
        "noreply@x.co"
    );
}

#[test]
fn attachments_get_their_media_type() {
    assert_eq!(content_type("ad0900.zip"), "application/zip");
    assert_eq!(content_type("FES-1.PDF"), "application/pdf");
    assert_eq!(content_type("ad.xml"), "application/xml");
    assert_eq!(content_type("anx-1-x.docx"), "application/octet-stream");
    assert_eq!(content_type("noextension"), "application/octet-stream");
}

#[tokio::test]
async fn invalid_addresses_and_unreachable_servers_fail_without_panicking() {
    let mailer = Mailer::new(defaults(), true);
    assert_eq!(mailer.defaults().host, "smtp.default");
    let letter = || Letter {
        to: "cliente@example.com".to_owned(),
        subject: "s".to_owned(),
        html: "<p>x</p>".to_owned(),
        attachments: vec![],
    };
    let mut smtp = Smtp::defaults(&defaults());
    smtp.from_address = "not an address".to_owned();
    assert!(mailer.send(&smtp, letter()).await.is_err());
    smtp.from_address = "empresa@example.com".to_owned();
    smtp.host = "127.0.0.1".to_owned();
    smtp.port = "1".to_owned();
    smtp.encryption = "none".to_owned();
    assert!(mailer.send(&smtp, letter()).await.is_err());
    smtp.encryption = "ssl".to_owned();
    smtp.port = "invalid".to_owned();
    smtp.username = String::new();
    smtp.host = "bad host name".to_owned();
    assert!(mailer.send(&smtp, letter()).await.is_err());
    smtp.encryption = "starttls".to_owned();
    assert!(
        mailer
            .send(
                &smtp,
                Letter {
                    to: "nobody".to_owned(),
                    ..letter()
                }
            )
            .await
            .is_err()
    );
}

#[test]
fn senders_are_completed_from_the_defaults() {
    let request = json!({"host": "smtp.request", "username": "r"});
    let chosen = Smtp::resolve(Some(&request), &user(None), &defaults());
    assert_eq!(chosen.from_address, "r");
    assert_eq!(chosen.from_name, "Default");
}

#[tokio::test]
async fn every_transport_security_is_attempted() {
    let mailer = Mailer::new(defaults(), false);
    let letter = || Letter {
        to: "cliente@example.com".to_owned(),
        subject: "s".to_owned(),
        html: "<p>x</p>".to_owned(),
        attachments: vec![],
    };
    for (host, encryption, port) in [
        ("smtp.default", "ssl", "1"),
        ("smtp.default", "tls", ""),
        ("smtp.default", "none", "x"),
        ("127.0.0.1", "none", "25"),
    ] {
        let smtp = Smtp {
            host: host.to_owned(),
            port: port.to_owned(),
            username: String::new(),
            password: String::new(),
            encryption: encryption.to_owned(),
            from_address: "empresa@example.com".to_owned(),
            from_name: String::new(),
        };
        assert!(
            mailer.send(&smtp, letter()).await.is_err(),
            "{host} {encryption}"
        );
    }
}

#[test]
fn request_senders_fall_back_to_the_default_address() {
    let mut named = defaults();
    named.from_address = "noreply@x.co".to_owned();
    let chosen = Smtp::resolve(Some(&json!({"host": "smtp.request"})), &user(None), &named);
    assert_eq!(chosen.from_address, "noreply@x.co");
}
