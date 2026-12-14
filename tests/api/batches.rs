use std::io::Cursor;

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::support::{
    TEST_SET, application, call, configure, fake_dian, invoice, post, register, settings, status,
};

fn archive_entries(reply: &Value) -> usize {
    let bytes = STANDARD
        .decode(reply["zipinvoicexml"].as_str().expect("zip"))
        .expect("base64 zip");
    zip::ZipArchive::new(Cursor::new(bytes))
        .expect("zip archive")
        .len()
}

#[tokio::test]
async fn batches_collect_signed_documents_and_are_sent_together() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/add-to-batch/invoice/.hidden",
        token,
        Some(invoice(990_000_020)),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    let first = post(
        &app,
        "/api/ubl2.1/add-to-batch/invoice/lote-1",
        token,
        invoice(990_000_021),
    )
    .await;
    assert_eq!(
        first["message"],
        "Factura de Venta Nacional #SETP990000021 generada y agregada con éxito al batch lote-1.zip"
    );
    assert_eq!(first["urlinvoicexml"], "FES-SETP990000021.xml");
    assert_eq!(first["urlinvoicepdf"], "FES-SETP990000021.pdf");
    assert_eq!(first["cufe"].as_str().map(str::len), Some(96));
    assert!(first["QRStr"].is_string());
    assert_eq!(archive_entries(&first), 1);
    let second = post(
        &app,
        "/api/ubl2.1/add-to-batch/invoice/lote-1",
        token,
        invoice(990_000_022),
    )
    .await;
    assert_eq!(archive_entries(&second), 2);
    let mut note: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/credit-note.json"
    )))
    .expect("credit note fixture");
    note["number"] = serde_json::json!(8);
    let noted = post(
        &app,
        "/api/ubl2.1/add-to-batch/credit-note/lote-2",
        token,
        note,
    )
    .await;
    assert_eq!(noted["cude"].as_str().map(str::len), Some(96), "{noted}");
    assert!(noted.get("QRStr").is_none());
    let missing = call(
        &app,
        "POST",
        "/api/ubl2.1/send-batch/inexistente",
        token,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(
        status(&app, "POST", "/api/ubl2.1/send-batch/..", token, None).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    dian.answer(
        "SendBillAsync",
        200,
        TEST_SET.replace("SendTestSetAsync", "SendBillAsync"),
    );
    let sent = call(&app, "POST", "/api/ubl2.1/send-batch/lote-1", token, None)
        .await
        .json();
    assert_eq!(sent["message"], "Batch lote-1.zip enviado con éxito");
    assert!(sent["ResponseDian"]["Envelope"]["Body"]["SendBillAsyncResponse"].is_object());
    assert!(
        sent["reqfe"]
            .as_str()
            .is_some_and(|request| !request.is_empty())
    );
    assert!(
        sent["rptafe"]
            .as_str()
            .is_some_and(|answer| !answer.is_empty())
    );
    assert!(
        dian.requests()
            .iter()
            .any(|request| request.contains("SendBillAsync") && request.contains("lote-1.zip"))
    );
    dian.answer("SendBillAsync", 503, "<html>caido</html>");
    let down = call(&app, "POST", "/api/ubl2.1/send-batch/lote-1", token, None)
        .await
        .json();
    assert_eq!(
        down["message"],
        "El servicio DIAN no se encuentra disponible en el momento, reintente mas tarde..."
    );
}
