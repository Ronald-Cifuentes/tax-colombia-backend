use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, REJECTED, TEST_SET, application, call, configure, fake_dian, fake_smtp, get, invoice,
    operator_key, post, register, settings,
};

async fn receiver() -> (String, Arc<Mutex<Vec<(HeaderMap, String)>>>) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let stored = received.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("receiver listener");
    let url = format!(
        "http://{}/hooks",
        listener.local_addr().expect("receiver address")
    );
    let app = Router::new().route(
        "/hooks",
        axum::routing::post(move |headers: HeaderMap, body: String| {
            let stored = stored.clone();
            async move {
                stored.lock().expect("receiver lock").push((headers, body));
                StatusCode::NO_CONTENT
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("receiver serves") });
    (url, received)
}

async fn failing_receiver() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("failing receiver listener");
    let url = format!(
        "http://{}/hooks",
        listener.local_addr().expect("failing receiver address")
    );
    let app = Router::new().route(
        "/hooks",
        axum::routing::post(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("failing receiver serves");
    });
    url
}

#[tokio::test]
async fn accepted_invoices_are_signed_sent_attached_printed_mailed_and_announced() {
    let (dian_url, dian) = fake_dian::start().await;
    let (smtp_port, mailbox) = fake_smtp::start().await;
    let mut configured = settings(&dian_url);
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = smtp_port;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "facturas@empresa.test".to_owned();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let (hook, deliveries) = receiver().await;
    let subscribed = post(
        &app,
        "/api/ubl2.1/webhooks",
        Some(&company.token),
        json!({"url": hook}),
    )
    .await;
    assert_eq!(subscribed["success"], true);
    let failing = failing_receiver().await;
    for url in [failing, "http://127.0.0.1:9/caido".to_owned()] {
        call(
            &app,
            "POST",
            "/api/ubl2.1/webhooks",
            Some(&company.token),
            Some(json!({"url": url})),
        )
        .await;
    }
    dian.answer("SendBillSync", 200, ACCEPTED);
    let mut body = invoice(990_000_001);
    body["sendmail"] = json!(true);
    body["sendmailtome"] = json!(true);
    body["email_cc_list"] = json!([{"email": "contador@empresa.test"}]);
    body["annexes"] = json!([{"document": STANDARD.encode("anexo"), "extension": "txt"}]);
    let reply = call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        Some(&company.token),
        Some(body),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let result = reply.json();
    assert_eq!(result["success"], true, "{result}");
    assert_eq!(
        result["message"],
        "AttachedDocument #SETP990000001 generada con éxito"
    );
    assert_eq!(result["cufe"].as_str().map(str::len), Some(96));
    assert!(
        result["QRStr"]
            .as_str()
            .is_some_and(|qr| qr.contains("catalogo-vpfe-hab.dian.gov.co"))
    );
    assert_eq!(
        result["ResponseDian"]["Envelope"]["Body"]["SendBillSyncResponse"]["SendBillSyncResult"]["IsValid"],
        "true"
    );
    assert_eq!(
        result["ResponseDian"]["Envelope"]["Body"]["SendBillSyncResponse"]["SendBillSyncResult"]["XmlBytes"],
        json!({"_attributes": {"nil": "true"}})
    );
    assert_eq!(result["urlinvoicexml"], "FES-SETP990000001.xml");
    assert_eq!(result["urlinvoicepdf"], "FES-SETP990000001.pdf");
    assert_eq!(
        result["urlinvoiceattached"],
        "ad09001234560002600000001.xml"
    );
    assert!(result["resolution_days_left"].is_number());
    assert_eq!(result["send_email_success"], true);
    let signed = String::from_utf8(
        STANDARD
            .decode(result["invoicexml"].as_str().expect("signed"))
            .expect("base64"),
    )
    .expect("utf8");
    assert!(signed.contains("ds:Signature"));
    accepted_invoices_are_signed_sent_attached_printed_mailed_and_announced_1(
        &app,
        &dian,
        &company,
        &mailbox,
        &deliveries,
        &result,
    )
    .await;
    accepted_invoices_are_signed_sent_attached_printed_mailed_and_announced_2(&app, &company).await;
}

async fn accepted_invoices_are_signed_sent_attached_printed_mailed_and_announced_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    mailbox: &crate::support::fake_smtp::Mailbox,
    deliveries: &std::sync::Arc<std::sync::Mutex<Vec<(axum::http::HeaderMap, String)>>>,
    result: &serde_json::Value,
) {
    let attached = String::from_utf8(
        STANDARD
            .decode(result["attacheddocument"].as_str().expect("attached"))
            .expect("base64"),
    )
    .expect("utf8");
    assert!(attached.contains("AttachedDocument") && attached.contains("ds:Signature"));
    assert!(dian.requests()[0].contains("SendBillSync"));
    let messages = mailbox.received();
    assert_eq!(messages.len(), 4);
    assert!(messages[0].contains("Credenciales de Ingreso a la plataforma"));
    let unfolded = messages[1].replace("\n ", " ");
    assert!(
        unfolded.contains(&format!(
            "{};EMPRESA DE PRUEBAS SAS;SETP990000001;01;EMPRESA DE PRUEBAS SAS",
            company.nit
        )),
        "{unfolded}"
    );
    assert!(messages[1].contains("ad09001234560002600000001.zip"));
    let pdf = call(
        app,
        "GET",
        &format!("/api/invoice/{}/FES-SETP990000001.pdf", company.nit),
        None,
        None,
    )
    .await;
    assert!(pdf.body.starts_with(b"%PDF"));
    for _ in 0..50 {
        if !deliveries.lock().expect("deliveries").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let delivered = deliveries.lock().expect("deliveries").clone();
    assert_eq!(delivered.len(), 1);
    let mut database =
        <sqlx::MySqlConnection as sqlx::Connection>::connect(&crate::support::database_url())
            .await
            .expect("test database");
    let mut retried = 0;
    for _ in 0..50 {
        retried = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id JOIN companies c ON c.id = w.company_id \
             WHERE c.identification_number = ? AND d.delivered_at IS NULL AND d.attempts > 0",
        )
        .bind(&company.nit)
        .fetch_one(&mut database)
        .await
        .expect("retry count");
        if retried == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(retried, 2);
    let (headers, payload) = &delivered[0];
    assert!(
        headers
            .get("x-dian-signature")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("t="))
    );
    assert_eq!(
        serde_json::from_str::<Value>(payload).expect("payload")["data"]["state_document_id"],
        1
    );

    dian.answer(
        "SendBillSync",
        200,
        ACCEPTED.replace(
            "<b:XmlDocumentKey>DOCUMENT-KEY</b:XmlDocumentKey>",
            "<b:XmlDocumentKey i:nil=\"true\"/>",
        ),
    );
    let unkeyed = post(
        app,
        "/api/ubl2.1/invoice",
        Some(&company.token),
        invoice(990_000_002),
    )
    .await;
    assert_eq!(unkeyed["success"], true, "{unkeyed}");
}

async fn accepted_invoices_are_signed_sent_attached_printed_mailed_and_announced_2(
    app: &axum::Router,
    company: &crate::support::Company,
) {
    let next = get(
        app,
        "/api/ubl2.1/invoice/current_number/1",
        Some(&company.token),
    )
    .await;
    assert_eq!(
        next,
        json!({"number": 990_000_003, "success": true, "prefix": "SETP"})
    );
    let consecutive = post(
        app,
        "/api/ubl2.1/next-consecutive",
        Some(&company.token),
        json!({"type_document_id": 1, "prefix": "SETP"}),
    )
    .await;
    assert_eq!(consecutive["number"], 990_000_003);
}

#[tokio::test]
async fn rejected_and_unreachable_submissions_keep_the_document_pending() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    dian.answer("SendBillSync", 200, REJECTED);
    let rejected = post(
        &app,
        "/api/ubl2.1/invoice",
        Some(&company.token),
        invoice(990_000_002),
    )
    .await;
    assert_eq!(rejected["success"], true);
    assert_eq!(
        rejected["ResponseDian"]["Envelope"]["Body"]["SendBillSyncResponse"]["SendBillSyncResult"]
            ["IsValid"],
        "false"
    );
    assert_eq!(rejected["attacheddocument"], "");
    dian.answer("SendBillSync", 500, fake_dian::FAULT);
    let fault = post(
        &app,
        "/api/ubl2.1/invoice",
        Some(&company.token),
        invoice(990_000_003),
    )
    .await;
    assert_eq!(fault["success"], false);
    assert_eq!(
        fault["message"],
        "Problema con el documento : AttachedDocument #SETP990000003"
    );
    dian.answer(
        "SendBillSync",
        503,
        "<html><body>Mantenimiento</body></html>",
    );
    let down = post(
        &app,
        "/api/ubl2.1/invoice",
        Some(&company.token),
        invoice(990_000_004),
    )
    .await;
    assert_eq!(
        down["message"],
        "El servicio DIAN no se encuentra disponible en el momento, reintente mas tarde..."
    );
    let pending = get(
        &app,
        "/api/ubl2.1/invoice/current_number/1/SETP/true",
        Some(&company.token),
    )
    .await;
    assert_eq!(pending["number"], 990_000_005);
    let accepted = get(
        &app,
        "/api/ubl2.1/invoice/state_document/1/990000004",
        Some(&company.token),
    )
    .await;
    assert_eq!(accepted, json!({"success": true}));
    let after = get(
        &app,
        "/api/ubl2.1/invoice/current_number/1/null",
        Some(&company.token),
    )
    .await;
    assert_eq!(after["number"], 990_000_005);
}

#[tokio::test]
async fn test_sets_validation_and_plan_rules_are_enforced() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let missing = post(&app, "/api/ubl2.1/invoice", token, invoice(990_000_001)).await;
    assert_eq!(
        missing["message"],
        "No se pudo obtener la fecha de expiración del certificado"
    );
    configure(&app, &company).await;
    let mut out_of_range = invoice(5);
    out_of_range["establishment_phone"] = json!("12");
    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(out_of_range),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        invalid.json()["error"],
        "establishment phone debe tener entre 7 y 10 dígitos. (and 1 more error)"
    );
    dian.answer("SendTestSetAsync", 200, TEST_SET);
    let test_set = post(
        &app,
        "/api/ubl2.1/invoice/1b2c3d4e-test-set",
        token,
        invoice(990_000_010),
    )
    .await;
    assert_eq!(
        test_set["urlinvoiceattached"],
        "Attachment-SETP990000010.xml"
    );
    assert_eq!(
        test_set["ResponseDian"]["Envelope"]["Body"]["SendTestSetAsyncResponse"]["SendTestSetAsyncResult"]
            ["ZipKey"],
        "358f9538-1f80-4ed5-a3f6-aaa1ef36bebd"
    );
    let plan = json!({"id": 7, "name": format!("Inactivo {}", company.nit), "qty_docs_invoice": 1, "qty_docs_payroll": 1, "qty_docs_radian": 1, "qty_docs_ds": 1, "period": 3, "state": false});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/plan",
        Some(operator_key()),
        Some(plan),
    )
    .await;
    let mut assign = crate::support::company_body(&company.email);
    assign["type_plan_id"] = json!(7);
    call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv),
        Some(operator_key()),
        Some(assign),
    )
    .await;
    let inactive = post(&app, "/api/ubl2.1/invoice", token, invoice(990_000_011)).await;
    assert_eq!(
        inactive["message"],
        "El plan en el que esta registrado la empresa se encuentra en el momento INACTIVO para enviar documentos electronicos..."
    );
}
