use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, REJECTED, application, call, company_body, configure, fake_dian, get, invoice,
    operator_key, post, register, settings, status,
};

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).expect("document fixture")
}

#[tokio::test]
async fn every_document_line_is_issued_with_its_own_software_and_resolution() {
    let (dian_url, dian) = fake_dian::start().await;
    let mut configured = settings(&dian_url);
    configured.documents.validate_before_sending = true;
    configured.documents.save_response = true;
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = 9;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "facturas@empresa.test".to_owned();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let software = json!({"id": "a3b1c2d4-0000-4000-8000-000000000001", "pin": "12345", "idsupportdocument": "d3b1c2d4-0000-4000-8000-000000000004", "pinsupportdocument": "13579"});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/softwaresupportdocument",
        token,
        Some(software),
    )
    .await;
    let resolutions = [
        json!({"type_document_id": 11, "prefix": "SEDS", "resolution": "18760000011", "resolution_date": "2026-01-01", "technical_key": "ds", "from": 984_000_000, "to": 985_000_000, "date_from": "2026-01-01", "date_to": "2030-01-01"}),
        json!({"type_document_id": 13, "prefix": "NAS", "from": 1, "to": 1000}),
        json!({"type_document_id": 5, "prefix": "ND", "from": 1, "to": 1000}),
        json!({"type_document_id": 12, "prefix": "SETF", "resolution": "18760000012", "resolution_date": "2026-01-01", "technical_key": "contingency", "from": 1, "to": 1000, "date_from": "2026-01-01", "date_to": "2030-01-01"}),
        json!({"type_document_id": 1, "prefix": "SETQ", "resolution": "18760000002", "resolution_date": "2026-01-01", "technical_key": "second", "from": 1, "to": 1000, "date_from": "2026-01-01", "date_to": "2030-01-01"}),
        json!({"type_document_id": 1, "prefix": "SETR", "resolution": "18760000002", "resolution_date": "2026-01-01", "technical_key": "third", "from": 1, "to": 1000, "date_from": "2026-01-01", "date_to": "2030-01-01"}),
    ];
    for resolution in resolutions {
        let stored = call(
            &app,
            "PUT",
            "/api/ubl2.1/config/resolution",
            token,
            Some(resolution),
        )
        .await;
        assert_eq!(stored.status, StatusCode::OK, "{}", stored.text());
    }
    let tables = get(
        &app,
        &format!("/api/table/resolutions/{}/11", company.nit),
        token,
    )
    .await;
    assert_eq!(tables["resolutions"].as_array().map(Vec::len), Some(1));
    for kind in ["8", "9"] {
        assert_eq!(
            get(
                &app,
                &format!("/api/table/resolutions/{}/{kind}", company.nit),
                token
            )
            .await["resolutions"],
            json!([])
        );
    }

    dian.answer("SendBillSync", 200, ACCEPTED);
    let mut support_request = fixture(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/support-document.json"
    )));
    support_request["seller"]["country_code"] = json!("CO");
    let support = post(&app, "/api/ubl2.1/support-document", token, support_request).await;
    assert_eq!(
        support["cuds"].as_str().map(str::len),
        Some(96),
        "{support}"
    );
    assert!(support["resolution_days_left"].is_number());
    let adjustment = post(
        &app,
        "/api/ubl2.1/sd-credit-note",
        token,
        fixture(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sd-credit-note.json"
        ))),
    )
    .await;
    assert!(adjustment["cuds"].is_string(), "{adjustment}");
    let debit = post(
        &app,
        "/api/ubl2.1/debit-note",
        token,
        fixture(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/debit-note.json"
        ))),
    )
    .await;
    assert_eq!(debit["urlinvoicepdf"], "NDS-ND1.pdf", "{debit}");
    every_document_line_is_issued_with_its_own_software_and_resolution_1(&app, &dian, token).await;
    every_document_line_is_issued_with_its_own_software_and_resolution_2(&app, token).await;
}

async fn every_document_line_is_issued_with_its_own_software_and_resolution_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    token: Option<&str>,
) {
    let mut second_range = invoice(5);
    second_range["prefix"] = json!("SETQ");
    second_range["resolution_number"] = json!("18760000002");
    let mut annexed = second_range.clone();
    annexed["annexes"] = json!([{"document": STANDARD.encode("x"), "extension": "../exe"}]);
    annexed["sendmail"] = json!(true);
    annexed["smtp_parameters"] = json!({"host": "127.0.0.1", "port": "9", "username": "u", "password": dian_test_credentials::random_secret(), "encryption": "none", "from_address": "x@empresa.test", "from_name": "Empresa"});
    let disambiguated = post(app, "/api/ubl2.1/invoice", token, annexed).await;
    assert_eq!(
        disambiguated["urlinvoicexml"], "FES-SETQ5.xml",
        "{disambiguated}"
    );
    assert_eq!(disambiguated["send_email_success"], true);
    let duplicate = post(app, "/api/ubl2.1/invoice", token, second_range).await;
    assert_eq!(
        duplicate["message"],
        "Este documento ya fue enviado anteriormente, se registra en la base de datos."
    );
    assert!(duplicate["cufe"].is_string());

    let contingency = fixture(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/invoice-contingency-4.json"
    )));
    let deferred = post(
        app,
        "/api/ubl2.1/invoice-contingency-4",
        token,
        contingency.clone(),
    )
    .await;
    assert_eq!(
        deferred["message"],
        "Factura de contingencia #SETF4 almacenada, pendiente de envio a la DIAN",
        "{deferred}"
    );
    let mut second = contingency.clone();
    second["number"] = json!(5);
    call(
        app,
        "POST",
        "/api/ubl2.1/invoice-contingency-4",
        token,
        Some(second),
    )
    .await;
    dian.answer("SendBillSync", 200, REJECTED);
    let one = call(
        app,
        "POST",
        "/api/ubl2.1/invoice-contingency-4/send_pendings/SETF/5",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(one["responses"].as_array().map(Vec::len), Some(1), "{one}");
    dian.answer("SendBillSync", 503, "<html>caido</html>");
    let prefixed = call(
        app,
        "POST",
        "/api/ubl2.1/invoice-contingency-4/send_pendings/SETF",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(prefixed["responses"].as_array().map(Vec::len), Some(2));
    dian.answer("SendBillSync", 200, ACCEPTED);
    let all = call(
        app,
        "POST",
        "/api/ubl2.1/invoice-contingency-4/send_pendings",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        all["message"],
        "Envio de facturas de contingencia pendientes realizado"
    );
}

async fn every_document_line_is_issued_with_its_own_software_and_resolution_2(
    app: &axum::Router,
    token: Option<&str>,
) {
    let contingency = fixture(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/invoice-contingency-4.json"
    )));
    let offline = application(settings("http://127.0.0.1:9/WcfDianCustomerServices.svc")).await;
    let offline_company = register(&offline).await;
    configure(&offline, &offline_company).await;
    let offline_token = Some(offline_company.token.as_str());
    let resolution = json!({"type_document_id": 12, "prefix": "SETF", "resolution": "18760000012", "resolution_date": "2026-01-01", "technical_key": "contingency", "from": 1, "to": 1000, "date_from": "2026-01-01", "date_to": "2030-01-01"});
    call(
        &offline,
        "PUT",
        "/api/ubl2.1/config/resolution",
        offline_token,
        Some(resolution),
    )
    .await;
    call(
        &offline,
        "POST",
        "/api/ubl2.1/invoice-contingency-4",
        offline_token,
        Some(contingency),
    )
    .await;
    let unreachable = call(
        &offline,
        "POST",
        "/api/ubl2.1/invoice-contingency-4/send_pendings",
        offline_token,
        None,
    )
    .await
    .json();
    assert_eq!(
        unreachable["message"],
        "El servicio de la DIAN no está disponible en este momento. Por favor, inténtelo más tarde."
    );
    let unsent = post(
        &offline,
        "/api/ubl2.1/invoice",
        offline_token,
        invoice(990_000_001),
    )
    .await;
    assert_eq!(
        unsent["message"],
        "El servicio de la DIAN no está disponible en este momento. Por favor, inténtelo más tarde."
    );

    let unconfigured = post(
        app,
        "/api/ubl2.1/next-consecutive",
        token,
        json!({"type_document_id": 20, "prefix": "X"}),
    )
    .await;
    assert_eq!(
        unconfigured["message"],
        "Attempt to read property \"prefix\" on null"
    );
    let no_range = get(app, "/api/ubl2.1/invoice/current_number/20", token).await;
    assert_eq!(
        no_range["Excepction"],
        "Attempt to read property \"prefix\" on null"
    );
    assert_eq!(
        get(app, "/api/ubl2.1/invoice/state_document/1/42", token).await,
        json!({"success": true})
    );
}

#[tokio::test]
async fn quotas_inactive_companies_and_unusable_certificates_stop_issuance() {
    let (dian_url, dian) = fake_dian::start().await;
    let configured = settings(&dian_url);
    let storage = configured.storage.clone();
    let app = application(configured).await;
    let operator = Some(operator_key());
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let reconfigure = |extra: Value| {
        let mut body = company_body(&company.email);
        for (key, value) in extra.as_object().expect("fields") {
            body[key] = value.clone();
        }
        body
    };

    let expired = dian_test_credentials::expired();
    let certificate =
        json!({"certificate": STANDARD.encode(&expired.pkcs12), "password": expired.password});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/config/certificate",
            token,
            Some(certificate)
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "PUT", "/api/ubl2.1/certificate-end-date", token, None)
            .await
            .text(),
        "El certificado digital ya se encuentra vencido..."
    );
    configure(&app, &company).await;
    let plan = json!({"id": 41, "name": format!("Uno {}", company.nit), "qty_docs_invoice": 1, "qty_docs_payroll": 0, "qty_docs_radian": 0, "qty_docs_ds": 0, "period": 1, "state": true});
    call(&app, "PUT", "/api/ubl2.1/plan", operator, Some(plan)).await;
    call(&app, "POST", &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv), operator, Some(reconfigure(json!({"type_plan_id": 41, "type_plan2_id": 41, "type_plan3_id": 41, "type_plan4_id": 41})))).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_001)),
    )
    .await;
    let exhausted = post(&app, "/api/ubl2.1/invoice", token, invoice(990_000_002)).await;
    assert!(
        exhausted["message"]
            .as_str()
            .is_some_and(|message| message.contains("por mensualidad")),
        "{exhausted}"
    );
    let payroll = post(&app, "/api/ubl2.1/payroll", token, json!({})).await;
    assert_eq!(payroll["success"], false);
    let support = post(
        &app,
        "/api/ubl2.1/support-document",
        token,
        fixture(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/support-document.json"
        ))),
    )
    .await;
    assert!(
        support["message"]
            .as_str()
            .is_some_and(|message| message.contains("por mensualidad")),
        "{support}"
    );
    let event = post(
        &app,
        "/api/ubl2.1/send-event",
        token,
        json!({"event_id": 1, "base64_attacheddocument": "x", "base64_attacheddocument_name": "x"}),
    )
    .await;
    assert_eq!(event["success"], false);

    quotas_inactive_companies_and_unusable_certificates_stop_issuance_1(
        &app, &company, token, operator,
    )
    .await;
    quotas_inactive_companies_and_unusable_certificates_stop_issuance_2(&app, &storage).await;
}

async fn quotas_inactive_companies_and_unusable_certificates_stop_issuance_1(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    operator: Option<&str>,
) {
    let reconfigure = |extra: Value| {
        let mut body = company_body(&company.email);
        for (key, value) in extra.as_object().expect("fields") {
            body[key] = value.clone();
        }
        body
    };
    call(
        app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv),
        operator,
        Some(reconfigure(
            json!({"type_plan_id": 41, "absolut_plan_documents": 1}),
        )),
    )
    .await;
    let mixed = post(app, "/api/ubl2.1/invoice", token, invoice(990_000_003)).await;
    assert_eq!(mixed["success"], false, "{mixed}");
    call(
        app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv),
        operator,
        Some(reconfigure(json!({"state": false}))),
    )
    .await;
    let inactive = post(app, "/api/ubl2.1/invoice", token, invoice(990_000_004)).await;
    assert_eq!(
        inactive["message"],
        "La empresa se encuentra en el momento INACTIVA para enviar documentos electronicos..."
    );
    assert_eq!(
        post(
            app,
            "/api/load-document-by-cufe",
            token,
            json!({"cufe": "x"})
        )
        .await["success"],
        false
    );
    assert_eq!(
        call(
            app,
            "POST",
            "/api/ubl2.1/invoice-contingency-4/send_pendings",
            token,
            None
        )
        .await
        .json()["success"],
        false
    );
}

async fn quotas_inactive_companies_and_unusable_certificates_stop_issuance_2(
    app: &axum::Router,
    storage: &std::path::Path,
) {
    let fresh = register(app).await;
    let fresh_token = Some(fresh.token.as_str());
    let only_certificate = json!({"certificate": crate::support::certificate(), "password": crate::support::certificate_password()});
    call(
        app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        fresh_token,
        Some(only_certificate),
    )
    .await;
    assert_eq!(
        post(
            app,
            "/api/ubl2.1/invoice",
            fresh_token,
            invoice(990_000_001)
        )
        .await["message"],
        "La empresa no tiene configurado el software de facturación."
    );
    assert_eq!(
        post(app, "/api/ubl2.1/payroll", fresh_token, json!({})).await["message"],
        "La empresa no tiene configurado el software de nómina."
    );
    let radian =
        json!({"event_id": 1, "base64_attacheddocument": "x", "base64_attacheddocument_name": "x"});
    assert_eq!(
        post(app, "/api/ubl2.1/send-event", fresh_token, radian).await["message"],
        "La empresa no tiene configurado el software de facturación."
    );

    let certificates = storage.join("certificates");
    let stored = certificates.join(format!("{}{}.p12", fresh.nit, fresh.dv));
    std::fs::write(&stored, b"corrupto").expect("corrupt certificate");
    let unreadable = call(
        app,
        "PUT",
        "/api/ubl2.1/certificate-end-date",
        fresh_token,
        None,
    )
    .await;
    assert_eq!(unreadable.status, StatusCode::UNPROCESSABLE_ENTITY);
    std::fs::remove_file(&stored).expect("remove certificate");
    assert_eq!(
        call(
            app,
            "POST",
            "/api/ubl2.1/invoice-contingency-4/send_pendings",
            fresh_token,
            None
        )
        .await
        .json()["certificate_days_left"],
        0
    );
    assert_eq!(
        call(
            app,
            "POST",
            "/api/ubl2.1/send-batch/lote",
            fresh_token,
            None
        )
        .await
        .json()["certificate_days_left"],
        0
    );
    let data_event = json!({"event_id": 1, "document_reference": {"cufe": "x"}});
    assert_eq!(
        post(app, "/api/ubl2.1/send-event-data", fresh_token, data_event).await["certificate_days_left"],
        0
    );
}
