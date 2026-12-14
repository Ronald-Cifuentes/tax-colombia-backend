use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use dian_server::Settings;

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, fake_smtp, invoice, post, register,
    settings, status,
};

fn mailing(dian_url: &str, smtp_port: u16) -> Settings {
    let mut configured = settings(dian_url);
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = smtp_port;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "facturas@empresa.test".to_owned();
    configured
}

#[tokio::test]
async fn documents_and_external_files_are_mailed() {
    let (dian_url, dian) = fake_dian::start().await;
    let (smtp_port, mailbox) = fake_smtp::start().await;
    let app = application(mailing(&dian_url, smtp_port)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());

    let external = json!({"email": "destino@cliente.test", "subject": "Soporte", "document_base64": STANDARD.encode("%PDF-1.4"), "filename": "soporte.pdf", "document_type": "pdf"});
    let sent = post(
        &app,
        "/api/ubl2.1/send-email/external",
        token,
        external.clone(),
    )
    .await;
    assert_eq!(
        sent,
        json!({"success": true, "message": "Correo enviado exitosamente"})
    );
    assert!(
        mailbox
            .received()
            .iter()
            .any(|message| message.contains("Subject: Soporte") && message.contains("soporte.pdf"))
    );
    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/send-email/external",
        token,
        Some(json!({"email": "x"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(invalid.json()["message"], "Error de validación");
    let mut corrupt = external.clone();
    corrupt["document_base64"] = json!("%%%");
    assert_eq!(
        status(
            &app,
            "POST",
            "/api/ubl2.1/send-email/external",
            token,
            Some(corrupt)
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let mut unreachable = external;
    unreachable["smtp_parameters"] = json!({"host": "127.0.0.1", "port": 9, "encryption": "none", "from_address": "x@empresa.test"});
    assert_eq!(
        status(
            &app,
            "POST",
            "/api/ubl2.1/send-email/external",
            token,
            Some(unreachable)
        )
        .await,
        StatusCode::INTERNAL_SERVER_ERROR
    );

    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_090)),
    )
    .await;
    let represented = post(&app, "/api/ubl2.1/send_mail", token, json!({"email": "grafica@cliente.test", "number": "990000090", "number_full": "SETP-990000090"})).await;
    assert_eq!(
        represented,
        json!({"success": true, "message": "Email enviado con éxito."})
    );
    assert!(mailbox.received().iter().any(
        |message| message.contains("grafica@cliente.test") && message.contains("990000090.pdf")
    ));
    let missing = post(
        &app,
        "/api/ubl2.1/send_mail",
        token,
        json!({"email": "grafica@cliente.test", "number": "1"}),
    )
    .await;
    assert_eq!(missing["success"], false);
    let invalid_recipient = post(
        &app,
        "/api/ubl2.1/send_mail",
        token,
        json!({"email": "no-es-correo", "number": "990000090"}),
    )
    .await;
    assert_eq!(invalid_recipient["success"], false);
}

#[tokio::test]
async fn missing_document_files_are_left_out_of_the_mail() {
    let (dian_url, dian) = fake_dian::start().await;
    let (smtp_port, mailbox) = fake_smtp::start().await;
    let configured = mailing(&dian_url, smtp_port);
    let storage = configured.storage.clone();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_091)),
    )
    .await;
    let public = storage.join("public").join(&company.nit);
    for entry in std::fs::read_dir(&public).expect("public folder") {
        let path = entry.expect("public file").path();
        if path.extension().is_some_and(|extension| extension == "pdf") {
            std::fs::remove_file(path).expect("pdf removed");
        }
    }
    let sent = post(&app, "/api/ubl2.1/send_mail", token, json!({"email": "sinpdf@cliente.test", "number": "990000091", "number_full": "SETP-990000091"})).await;
    assert_eq!(
        sent,
        json!({"success": true, "message": "Email enviado con éxito."})
    );
    assert!(
        mailbox
            .received()
            .iter()
            .any(|message| message.contains("sinpdf@cliente.test")
                && message.contains("990000091.xml")
                && !message.contains("990000091.pdf"))
    );
}
