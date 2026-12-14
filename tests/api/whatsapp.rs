use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, get, invoice, post, register, settings,
    status,
};

async fn provider(status: StatusCode) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let stored = received.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("provider listener");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("provider address")
    );
    let app = Router::new().fallback(axum::routing::post(
        move |headers: HeaderMap, uri: axum::http::Uri, body: String| {
            let stored = stored.clone();
            async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                stored.lock().expect("provider lock").push((
                    format!("{} {authorization}", uri.path()),
                    serde_json::from_str(&body).unwrap_or(Value::Null),
                ));
                (status, "{\"sent\": true}")
            }
        },
    ));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("provider serves") });
    (url, received)
}

#[tokio::test]
async fn whatsapp_messages_are_relayed_to_the_configured_provider() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let unconfigured = call(
        &app,
        "POST",
        "/api/whatsapp-config/send-message",
        token,
        Some(json!({"number": "300", "message": "hola"})),
    )
    .await;
    assert_eq!(unconfigured.status, StatusCode::INTERNAL_SERVER_ERROR);
    let unconfigured_pdf = call(&app, "POST", "/api/whatsapp-config/send-message-pdf", token, Some(json!({"number": "300", "message": "m", "file": "x", "filename": "f.pdf", "send_whatsapp": true}))).await;
    assert_eq!(unconfigured_pdf.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        get(&app, "/api/whatsapp-config", token).await["data"],
        Value::Null
    );

    let provider_token = dian_test_credentials::random_secret();
    let (url, received) = provider(StatusCode::OK).await;
    let stored = call(
        &app,
        "PUT",
        "/api/whatsapp-config",
        token,
        Some(json!({"url_whatsapp": url, "token_whatsapp": provider_token})),
    )
    .await
    .json();
    assert_eq!(stored["data"]["token_whatsapp"], "********");
    call(
        &app,
        "PUT",
        "/api/whatsapp-config",
        token,
        Some(json!({"url_whatsapp": url, "token_whatsapp": provider_token})),
    )
    .await;
    assert_eq!(
        get(&app, "/api/whatsapp-config", token).await["data"]["url_whatsapp"],
        url
    );
    let text = post(
        &app,
        "/api/whatsapp-config/send-message",
        token,
        json!({"number": "300 123 4567", "message": "hola"}),
    )
    .await;
    assert_eq!(text["data"]["sent"], true);
    let skipped = post(&app, "/api/whatsapp-config/send-message-pdf", token, json!({"number": "300", "message": "m", "file": "x", "filename": "f.pdf", "send_whatsapp": false})).await;
    assert_eq!(skipped["message"], "No se requirió envío por WhatsApp");
    let pdf = post(&app, "/api/whatsapp-config/send-message-pdf", token, json!({"number": "573001234567", "message": "m", "file": "x", "filename": "f.pdf", "send_whatsapp": true})).await;
    assert_eq!(pdf["success"], true);
    let calls = received.lock().expect("provider lock").clone();
    assert_eq!(
        calls[0].0,
        format!("/api/message/send-text Bearer {provider_token}")
    );
    assert_eq!(calls[0].1["number"], "573001234567");
    assert_eq!(
        calls[1].0,
        format!("/api/message/send/pdf Bearer {provider_token}")
    );

    configure(&app, &company).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    let mut shared = invoice(990_000_100);
    shared["send_whatsapp"] = json!(true);
    shared["customer"]
        .as_object_mut()
        .expect("customer")
        .remove("phone");
    let issued = post(&app, "/api/ubl2.1/invoice", token, shared).await;
    assert_eq!(issued["whatsapp_response"]["success"], true, "{issued}");

    call(
        &app,
        "PUT",
        "/api/whatsapp-config",
        token,
        Some(json!({"url_whatsapp": "http://127.0.0.1:9", "token_whatsapp": provider_token})),
    )
    .await;
    whatsapp_messages_are_relayed_to_the_configured_provider_1(&app, token, &provider_token).await;
}

async fn whatsapp_messages_are_relayed_to_the_configured_provider_1(
    app: &axum::Router,
    token: Option<&str>,
    provider_token: &str,
) {
    assert_eq!(
        status(
            app,
            "POST",
            "/api/whatsapp-config/send-message",
            token,
            Some(json!({"number": "300", "message": "hola"}))
        )
        .await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let (failing, _) = provider(StatusCode::BAD_GATEWAY).await;
    call(
        app,
        "PUT",
        "/api/whatsapp-config",
        token,
        Some(json!({"url_whatsapp": failing, "token_whatsapp": provider_token})),
    )
    .await;
    assert_eq!(
        status(
            app,
            "POST",
            "/api/whatsapp-config/send-message",
            token,
            Some(json!({"number": "300", "message": "hola"}))
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(
            app,
            "PUT",
            "/api/whatsapp-config",
            token,
            Some(json!({"url_whatsapp": "no-url"}))
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
