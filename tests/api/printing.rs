use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, get, invoice, post, register, settings,
    status, status_answer,
};

fn pdf(reply: &Value, field: &str) -> Vec<u8> {
    STANDARD
        .decode(
            reply[field]
                .as_str()
                .unwrap_or_else(|| panic!("{field} in {reply}")),
        )
        .expect("base64 pdf")
}

fn credit_note(number: u64) -> Value {
    let mut body: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/credit-note.json"
    )))
    .expect("credit note fixture");
    body["number"] = json!(number);
    body
}

#[tokio::test]
async fn pdfs_are_previewed_regenerated_and_reloaded() {
    let (dian_url, dian) = fake_dian::start().await;
    let configured = settings(&dian_url);
    let storage = configured.storage.clone();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());

    let preview = post(
        &app,
        "/api/ubl2.1/invoice/preeliminar-view",
        token,
        invoice(990_000_030),
    )
    .await;
    assert_eq!(
        preview["message"],
        "Vista preeliminar #SETP990000030 generada con éxito"
    );
    assert_eq!(preview["urlinvoicepdf"], "FES-SETP990000030.pdf");
    assert!(pdf(&preview, "base64invoicepdf").starts_with(b"%PDF"));
    let again = post(
        &app,
        "/api/ubl2.1/invoice/preeliminar-view",
        token,
        invoice(990_000_030),
    )
    .await;
    assert!(pdf(&again, "base64invoicepdf").starts_with(b"%PDF"));

    dian.answer("SendBillSync", 200, ACCEPTED);
    let issued = post(&app, "/api/ubl2.1/invoice", token, invoice(990_000_031)).await;
    assert_eq!(issued["success"], true, "{issued}");
    let note = post(&app, "/api/ubl2.1/credit-note", token, credit_note(7)).await;
    assert_eq!(note["urlinvoicepdf"], "NCS-NC7.pdf", "{note}");

    let unknown = call(
        &app,
        "POST",
        "/api/ubl2.1/regeneratepdf/XX/1/unknown",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(unknown["message"], "Documento no encontrado...");
    let mut uncoded = invoice(990_000_031);
    uncoded["prefix"] = json!("SETP");
    let without_code = post(&app, "/api/ubl2.1/regeneratepdf", token, uncoded.clone()).await;
    assert_eq!(
        without_code["message"],
        "Debe enviar la propiedad CUFE en el JSON request..."
    );

    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000031, ha sido autorizada.",
            "NEW-CODE",
            "fv",
        ),
    );
    let recoded = call(
        &app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000031/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        recoded["message"], "Archivo: FES-SETP990000031.pdf se encontro.",
        "{recoded}"
    );
    assert!(pdf(&recoded, "filebase64").starts_with(b"%PDF"));
    let mut requested = uncoded.clone();
    requested["cufe"] = json!("NEW-CODE");
    let by_request = post(&app, "/api/ubl2.1/regeneratepdf", token, requested).await;
    assert_eq!(by_request["success"], true, "{by_request}");

    pdfs_are_previewed_regenerated_and_reloaded_1(&app, &dian, &company, token).await;
    pdfs_are_previewed_regenerated_and_reloaded_2(&app, &dian, &company, token).await;
    pdfs_are_previewed_regenerated_and_reloaded_3(&app, &company, token, &storage).await;
}

async fn pdfs_are_previewed_regenerated_and_reloaded_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
) {
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000099, ha sido autorizada.",
            "NEW-CODE",
            "fv",
        ),
    );
    let other_stored = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000031/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        other_stored["message"],
        "El CUFE en el request esta validado en la DIAN para el documento SETP990000099, pero no corresponde al prefijo SETP y numero 990000031 del documento en la base de datos..."
    );
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000031, ha sido autorizada.",
            "NEW-CODE",
            "fv",
        ),
    );
    let other_requested = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000032/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        other_requested["message"],
        "El CUFE en el request esta validado en la DIAN para el documento SETP990000031, pero no corresponde al prefijo SETP y numero 990000032 enviados en el JSON request..."
    );
    dian.answer(
        "GetStatus",
        200,
        status_answer("x", "NEW-CODE", "fv").replace("<b:IsValid>true", "<b:IsValid>false"),
    );
    let invalid = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000031/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        invalid["message"],
        "El CUFE en el request no esta validado en la DIAN, TrackId no existe en los registros de la DIAN..."
    );
    dian.answer("GetStatus", 503, "<html>caido</html>");
    let down = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000031/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(down["success"], false);

    let initial = json!({"identification_number": company.nit, "type_document_id": 1, "prefix": "SETP", "number": 990_000_500});
    call(
        app,
        "PUT",
        "/api/ubl2.1/config/generateddocuments",
        token,
        Some(initial),
    )
    .await;
}

async fn pdfs_are_previewed_regenerated_and_reloaded_2(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
) {
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000500, ha sido autorizada.",
            "cufe-initial-number",
            "fv",
        ),
    );
    let unprintable = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000500/cufe-initial-number",
        token,
        None,
    )
    .await;
    assert_eq!(
        unprintable.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        unprintable.text()
    );
    let nit = &company.nit;
    let wrong_extension = get(
        app,
        &format!("/api/reload-pdf/{nit}/FES-SETP990000031.txt/x"),
        token,
    )
    .await;
    assert_eq!(wrong_extension["message"], "Tipo de archivo no válido");
    let foreign = call(
        app,
        "GET",
        "/api/reload-pdf/800197268/FES-SETP990000031.pdf/x",
        token,
        None,
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    let absent = get(app, &format!("/api/reload-pdf/{nit}/FES-NADA.pdf/x"), token).await;
    assert_eq!(absent["message"], "Documento no encontrado...");
    let reloaded = get(
        app,
        &format!("/api/reload-pdf/{nit}/FES-SETP990000031.pdf/NEW-CODE"),
        token,
    )
    .await;
    assert_eq!(
        reloaded,
        json!({"success": true, "message": "PDF regenerado correctamente"})
    );
    let note_reload = get(app, &format!("/api/reload-pdf/{nit}/NCS-NC7.pdf/x"), token).await;
    assert_eq!(note_reload["message"], "Tipo de documento no válido");
}

async fn pdfs_are_previewed_regenerated_and_reloaded_3(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    storage: &std::path::Path,
) {
    let both = json!({"pdfs": [{"type_document_id": 1, "prefix": "SETP", "number": 990_000_031}, {"type_document_id": 4, "prefix": "NC", "number": 7}], "name_joined_pdfs": "unidos.pdf"});
    let joined = post(app, "/api/ubl2.1/join-pdfs", token, both.clone()).await;
    assert_eq!(
        joined["message"], "Operacion realizada con exito.",
        "{joined}"
    );
    assert!(pdf(&joined, "pdfbase64").starts_with(b"%PDF"));
    let mut missing = both.clone();
    missing["pdfs"][0]["number"] = json!(1);
    assert_eq!(
        post(app, "/api/ubl2.1/join-pdfs", token, missing).await["message"],
        "No se encontro el archivo: FES-SETP1.pdf"
    );
    let mut unsafe_name = both.clone();
    unsafe_name["name_joined_pdfs"] = json!(".oculto.pdf");
    assert_eq!(
        status(
            app,
            "POST",
            "/api/ubl2.1/join-pdfs",
            token,
            Some(unsafe_name)
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let many: Vec<Value> = (0..101)
        .map(|_| json!({"type_document_id": 1, "prefix": "SETP", "number": 1}))
        .collect();
    let too_many = call(
        app,
        "POST",
        "/api/ubl2.1/join-pdfs",
        token,
        Some(json!({"pdfs": many, "name_joined_pdfs": "x.pdf"})),
    )
    .await;
    assert_eq!(too_many.status, StatusCode::UNPROCESSABLE_ENTITY);
    let nit_storage = storage.join("public").join(&company.nit);
    std::fs::write(nit_storage.join("FES-ROTO1.pdf"), b"no es pdf").expect("corrupt pdf");
    let corrupt = post(app, "/api/ubl2.1/join-pdfs", token, json!({"pdfs": [{"type_document_id": 1, "prefix": "ROTO", "number": 1}], "name_joined_pdfs": "x.pdf"})).await;
    assert_eq!(corrupt["success"], false);
    let preview_copy = json!({"pdfs": [{"type_document_id": 1, "prefix": "SETP", "number": 990_000_030}], "name_joined_pdfs": "FES-SETP990000031.xml"});
    let not_pdf = post(app, "/api/ubl2.1/join-pdfs", token, json!({"pdfs": [{"type_document_id": 5, "prefix": "SETP", "number": 990_000_031}], "name_joined_pdfs": "x.pdf"})).await;
    assert_eq!(
        not_pdf["message"],
        "No se encontro el archivo: NDS-SETP990000031.pdf"
    );
    assert_eq!(
        post(app, "/api/ubl2.1/join-pdfs", token, preview_copy).await["success"],
        true
    );
    std::fs::write(
        storage
            .join("certificates")
            .join(format!("{}{}.p12", company.nit, company.dv)),
        b"corrupto",
    )
    .expect("corrupt certificate");
    let refused = call(
        app,
        "POST",
        "/api/ubl2.1/regeneratepdf/SETP/990000031/NEW-CODE",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(refused["certificate_days_left"], 0);
}
