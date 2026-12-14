use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use hmac::{KeyInit, Mac};
use serde_json::json;

use crate::support::{
    ACCEPTED, application, call, certificate, certificate_password, configure, database_url,
    execute, fake_dian, invoice, post, register, settings,
};

type Received = Arc<Mutex<Vec<(String, String)>>>;

async fn stored(statement: &'static str, nit: &str) -> String {
    let mut database = <sqlx::MySqlConnection as sqlx::Connection>::connect(&database_url())
        .await
        .expect("test database");
    sqlx::query_scalar(statement)
        .bind(nit)
        .fetch_one(&mut database)
        .await
        .expect("stored secret")
}

async fn hook() -> (String, Received) {
    let received: Received = Arc::default();
    let sink = received.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("hook listener");
    let url = format!(
        "http://{}/hook",
        listener.local_addr().expect("hook address")
    );
    let app = Router::new().route(
        "/hook",
        axum::routing::post(move |headers: HeaderMap, body: String| {
            let sink = sink.clone();
            async move {
                let signature = headers["x-dian-signature"]
                    .to_str()
                    .unwrap_or_default()
                    .to_owned();
                sink.lock().expect("hook lock").push((signature, body));
                StatusCode::NO_CONTENT
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("hook serves") });
    (url, received)
}

fn signed_with(secret: &str, signature: &str, body: &str) -> bool {
    let Some((timestamp, digest)) = signature
        .strip_prefix("t=")
        .and_then(|rest| rest.split_once(",v1="))
    else {
        return false;
    };
    let mut mac =
        <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    crate::support::hex(&mac.finalize().into_bytes()) == digest
}

async fn deliveries(received: &Received, count: usize) -> Vec<(String, String)> {
    for _ in 0..100 {
        let delivered = received.lock().expect("hook lock").clone();
        if delivered.len() >= count {
            return delivered;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    received.lock().expect("hook lock").clone()
}

#[tokio::test]
async fn certificate_passwords_are_sealed_and_imported_plaintext_still_signs() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let query = "SELECT c.password FROM certificates c JOIN companies co ON co.id = c.company_id WHERE co.identification_number = ?";
    assert!(stored(query, &company.nit).await.starts_with("enc1:"));
    execute("UPDATE certificates c JOIN companies co ON co.id = c.company_id SET c.password = ? WHERE co.identification_number = ?", &[certificate_password(), &company.nit]).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    let issued = post(
        &app,
        "/api/ubl2.1/invoice",
        Some(&company.token),
        invoice(990_000_501),
    )
    .await;
    assert_eq!(
        issued["ResponseDian"]["Envelope"]["Body"]["SendBillSyncResponse"]["SendBillSyncResult"]["IsValid"],
        "true",
        "{issued}"
    );
    let body = json!({"certificate": certificate(), "password": certificate_password()});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        Some(&company.token),
        Some(body),
    )
    .await;
    assert!(stored(query, &company.nit).await.starts_with("enc1:"));
}

#[tokio::test]
async fn webhook_secrets_are_sealed_and_imported_plaintext_still_signs() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let (url, received) = hook().await;
    let subscribed = post(
        &app,
        "/api/ubl2.1/webhooks",
        Some(&company.token),
        json!({"url": url}),
    )
    .await;
    let secret = subscribed["secret"]
        .as_str()
        .expect("issued secret")
        .to_owned();
    let query = "SELECT w.secret FROM webhooks w JOIN companies c ON c.id = w.company_id WHERE c.identification_number = ?";
    assert!(stored(query, &company.nit).await.starts_with("enc1:"));
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        Some(&company.token),
        Some(invoice(990_000_502)),
    )
    .await;
    let first = deliveries(&received, 1).await;
    assert!(signed_with(&secret, &first[0].0, &first[0].1));
    let imported = dian_test_credentials::random_secret();
    execute("UPDATE webhooks w JOIN companies c ON c.id = w.company_id SET w.secret = ? WHERE c.identification_number = ?", &[&imported, &company.nit]).await;
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        Some(&company.token),
        Some(invoice(990_000_503)),
    )
    .await;
    let second = deliveries(&received, 2).await;
    assert!(signed_with(&imported, &second[1].0, &second[1].1));
}
