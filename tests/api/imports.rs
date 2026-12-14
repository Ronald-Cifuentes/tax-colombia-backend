use axum::http::StatusCode;
use serde_json::json;

use crate::support::{
    ACCEPTED, application, call, configure, execute, fake_dian, invoice, register,
    scratch_directory, settings, status_answer,
};

#[tokio::test]
async fn stored_xml_documents_rebuild_customers_documents_and_attachments() {
    let (dian_url, dian) = fake_dian::start().await;
    let storage = scratch_directory("imports");
    let mut configured = settings(&dian_url);
    configured.storage.clone_from(&storage);
    let app = application(configured).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let path = format!("/api/add-customers-documentos-xml/{}", company.nit);
    let unconfigured = call(&app, "POST", &path, token, None).await;
    assert_eq!(unconfigured.json()["success"], false);
    configure(&app, &company).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_601)),
    )
    .await;
    let mut note: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/credit-note.json"
    )))
    .expect("credit note fixture");
    note["billing_reference"]["number"] = json!("SETP990000601");
    call(&app, "POST", "/api/ubl2.1/credit-note", token, Some(note)).await;
    let folder = storage.join("public").join(&company.nit);
    std::fs::write(folder.join("FES-roto.xml"), "<").expect("broken xml");
    std::fs::write(folder.join("notas.txt"), "x").expect("other file");
    execute(
        "DELETE FROM documents WHERE identification_number = ?",
        &[&company.nit],
    )
    .await;
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP990000601, ha sido autorizada.",
            "x",
            "fv",
        ),
    );
    let imported = call(&app, "POST", &path, token, None).await.json();
    assert_eq!(
        imported,
        json!({"success": true, "message": "Importación de clientes y documentos finalizada.", "customers": 2, "documents": 2, "attachments": 2})
    );
    assert!(folder.join("Attachment-SETP990000601.xml").exists());
    let repeated = call(&app, "POST", &path, token, None).await.json();
    assert_eq!(
        (
            repeated["documents"].clone(),
            repeated["attachments"].clone()
        ),
        (json!(0), json!(0))
    );
    std::fs::remove_file(folder.join("Attachment-SETP990000601.xml")).expect("attachment removed");
    dian.answer(
        "GetStatus",
        200,
        status_answer("Documento no encontrado", "x", "fv")
            .replace("<b:IsValid>true", "<b:IsValid>false"),
    );
    assert_eq!(
        call(&app, "POST", &path, token, None).await.json()["attachments"],
        0
    );
    dian.answer("GetStatus", 503, "<html>caido</html>");
    assert_eq!(
        call(&app, "POST", &path, token, None).await.json()["attachments"],
        0
    );
    let other = call(
        &app,
        "POST",
        "/api/add-customers-documentos-xml/1",
        token,
        None,
    )
    .await;
    assert_eq!(other.status, StatusCode::FORBIDDEN);
}
