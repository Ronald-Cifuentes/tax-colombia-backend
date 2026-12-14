use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::support::{
    TEST_SET, answer_as, application, call, configure, fake_dian, post, register, settings, status,
};

fn fixture(text: &str, accrued: &str, deductions: &str) -> Value {
    let mut request: Value = serde_json::from_str(text).expect("payroll fixture");
    request["accrued"]["accrued_total"] = json!(accrued);
    request["deductions"]["deductions_total"] = json!(deductions);
    request
}

#[tokio::test]
async fn payroll_documents_are_signed_sent_and_recorded() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let payroll = fixture(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/payroll.json"
        )),
        "865000.00",
        "120000.00",
    );
    let without_certificate = post(&app, "/api/ubl2.1/payroll", token, payroll.clone()).await;
    assert_eq!(
        without_certificate["message"],
        "No se pudo obtener la fecha de expiración del certificado"
    );
    configure(&app, &company).await;
    let software = json!({"id": "a3b1c2d4-0000-4000-8000-000000000001", "pin": "12345", "idpayroll": "b3b1c2d4-0000-4000-8000-000000000002", "pinpayroll": "54321"});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/config/software",
            token,
            Some(software)
        )
        .await,
        StatusCode::OK
    );

    dian.answer("SendNominaSync", 200, answer_as("SendNominaSync", true));
    let sent = post(&app, "/api/ubl2.1/payroll", token, payroll.clone()).await;
    assert_eq!(
        sent["message"], "Nomina Individual #NI100051 generada con éxito",
        "{sent}"
    );
    assert_eq!(sent["cune"].as_str().map(str::len), Some(96));
    assert_eq!(sent["urlpayrollxml"], "NIS-NI100051.xml");
    assert!(
        dian.requests()
            .iter()
            .any(|request| request.contains("SendNominaSync"))
    );

    dian.answer("SendTestSetAsync", 200, TEST_SET);
    let tested = post(
        &app,
        "/api/ubl2.1/payroll/set-de-pruebas",
        token,
        payroll.clone(),
    )
    .await;
    assert_eq!(tested["success"], true);

    dian.answer("SendNominaSync", 200, answer_as("SendNominaSync", false));
    let adjustment = fixture(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/payroll-adjust-note-replace.json"
        )),
        "10640562.50",
        "1894000.00",
    );
    let adjusted = post(&app, "/api/ubl2.1/payroll-adjust-note", token, adjustment).await;
    assert_eq!(adjusted["success"], true, "{adjusted}");
    let deletion: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/payroll-adjust-note-delete.json"
    )))
    .expect("deletion fixture");
    let deleted = post(
        &app,
        "/api/ubl2.1/payroll-adjust-note/set-de-pruebas",
        token,
        deletion,
    )
    .await;
    assert_eq!(
        deleted["message"], "Nomina Individual de Ajuste #NA100003 generada con éxito",
        "{deleted}"
    );

    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/payroll",
        token,
        Some(json!({"consecutive": 1})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/payroll-adjust-note",
        token,
        Some(json!({"consecutive": 1})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    dian.answer("SendNominaSync", 503, "<html>caido</html>");
    let down = post(&app, "/api/ubl2.1/payroll", token, payroll).await;
    assert_eq!(down["success"], false);
}
