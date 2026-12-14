use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, answer_as, application, attached_document, call, configure, fake_dian, get, invoice,
    post, register, scratch_directory, settings, xml_by_key,
};

const TODAY_RESOLUTION: &str = "2026-01-01";

fn equivalent(type_document_id: u64, number: u64) -> Value {
    let today = (chrono::Utc::now() - chrono::TimeDelta::hours(5))
        .format("%Y-%m-%d")
        .to_string();
    json!({
        "number": number, "type_document_id": type_document_id, "date": today, "time": "12:00:00",
        "software_manufacturer": {"name": "Ana Gómez", "business_name": "SOFTWARE SAS", "software_name": "Taquilla Fácil"},
        "customer": {"identification_number": "222222222222", "name": "Consumidor Final", "email": "cliente@example.com"},
        "payment_form": {"payment_form_id": 1, "payment_method_id": 10},
        "tax_totals": [{"tax_id": 1, "tax_amount": "3800.00", "percent": "19.00", "taxable_amount": "20000.00"}],
        "legal_monetary_totals": {"line_extension_amount": "20000.00", "tax_exclusive_amount": "20000.00", "tax_inclusive_amount": "23800.00", "payable_amount": "23800.00"},
        "invoice_lines": [{"unit_measure_id": 70, "invoiced_quantity": "2", "line_extension_amount": "20000.00", "free_of_charge_indicator": false, "description": "Boleta",
            "code": "BOL", "type_item_identification_id": 4, "price_amount": "10000.00", "base_quantity": "1",
            "tax_totals": [{"tax_id": 1, "tax_amount": "3800.00", "taxable_amount": "20000.00", "percent": "19.00"}]}]
    })
}

#[tokio::test]
async fn every_equivalent_document_type_is_issued_on_eqdoc() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let software = json!({"id": "a3b1c2d4-0000-4000-8000-000000000001", "pin": "12345", "ideqdocs": "c3b1c2d4-0000-4000-8000-000000000003", "pineqdocs": "67890"});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/software",
        token,
        Some(software),
    )
    .await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    for (type_document_id, prefix) in [
        (16, "SPC"),
        (17, "ESP"),
        (18, "JDA"),
        (19, "TTR"),
        (20, "PJS"),
        (21, "EXT"),
        (22, "TAE"),
        (23, "BVL"),
        (24, "SPD"),
    ] {
        let resolution = json!({"type_document_id": type_document_id, "prefix": prefix, "resolution": format!("187600000{type_document_id}"), "resolution_date": TODAY_RESOLUTION,
            "technical_key": "eq-key", "from": 1, "to": 5000, "date_from": TODAY_RESOLUTION, "date_to": "2030-01-01"});
        let configured = call(
            &app,
            "PUT",
            "/api/ubl2.1/config/resolution",
            token,
            Some(resolution),
        )
        .await;
        assert_eq!(
            configured.status,
            StatusCode::OK,
            "{type_document_id}: {}",
            configured.text()
        );
        let issued = post(
            &app,
            "/api/ubl2.1/eqdoc",
            token,
            equivalent(type_document_id, 7),
        )
        .await;
        assert_eq!(
            issued["cude"].as_str().map(str::len),
            Some(96),
            "{type_document_id}: {issued}"
        );
        assert!(
            issued["urlinvoicexml"]
                .as_str()
                .is_some_and(|file| file.ends_with(&format!("-{prefix}7.xml"))),
            "{issued}"
        );
    }
}

fn title_value_event(event_id: u64, operation: u64, extra: &Value) -> Value {
    let mut event = json!({
        "event_id": event_id, "event_operation_id": operation, "number": format!("TV-{event_id}"),
        "document_reference": {"cufe": "cufe-de-la-factura"},
        "sender_legal_entities": [{"name": "ORACLE TEST SAS", "identification_number": "900123456", "dv": "8", "type_document_identification_id": 6, "type_organization_id": 1, "amount": "0.00"}],
    });
    for (key, value) in extra.as_object().into_iter().flatten() {
        event[key] = value.clone();
    }
    event
}

#[tokio::test]
async fn title_value_events_are_sent_to_the_dian() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let attached = attached_document(&company.nit);
    dian.answer("GetXmlByDocumentKey", 200, xml_by_key(&attached));
    dian.answer(
        "SendEventUpdateStatus",
        200,
        answer_as("SendEventUpdateStatus", true),
    );
    let debtor = json!([{"name": "CLIENTE DEMO S.A.S.", "identification_number": "900765432", "dv": "1", "type_document_identification_id": 6, "type_organization_id": 1, "amount": "1190000.00"}]);
    let aval = title_value_event(
        8,
        1,
        &json!({"notes": ["Aval total"], "issuer_legal_entities": debtor, "extension_values": {"ValorFEVavala": "1190000.00", "ValorPagado": "1.00"}}),
    );
    let payment = title_value_event(
        18,
        24,
        &json!({"response_list_id": "1", "effective_date": "2027-01-05", "due_date": "2027-01-10",
        "extension_values": {"ValorActualTituloValor": "1190000.00", "ValorPendienteTituloValor": "1000000.00"}}),
    );
    for event in [aval, payment] {
        let sent = post(&app, "/api/ubl2.1/send-event-data", token, event).await;
        assert_eq!(sent["success"], true, "{sent}");
        assert_eq!(sent["cude"].as_str().map(str::len), Some(96));
    }
    let mut registration = title_value_event(
        9,
        3,
        &json!({"due_date": "2027-01-10", "extension_values": {"NuevoValorTV": "1190000.00", "ValorFEV-TV": "1190000.00", "ValorPagado": "0.00"}}),
    );
    registration["base64_attacheddocument_name"] = json!("ad0900765432.xml");
    registration["base64_attacheddocument"] = json!(STANDARD.encode(&attached));
    let sent = post(&app, "/api/ubl2.1/send-event", token, registration).await;
    assert_eq!(sent["success"], true, "{sent}");
    let purchases = get(&app, "/api/ubl2.1/purchases", token).await;
    assert_eq!(
        (
            purchases["data"][0]["acu_recibo"].clone(),
            purchases["data"][0]["aceptacion"].clone()
        ),
        (json!(0), json!(0))
    );
}

fn health_fields() -> Value {
    json!({
        "invoice_period_start_date": "2026-12-01", "invoice_period_end_date": "2026-12-10", "health_type_operation_id": 1,
        "users_info": [{"provider_code": "1920304050", "health_type_document_identification_id": 1, "identification_number": "A89008003",
            "health_contracting_payment_method_id": 4, "health_coverage_id": 16, "health_invoice_without_contract_id": 7}]
    })
}

fn rips() -> Value {
    json!({"usuarios": [{"tipoDocumentoIdentificacion": "CC", "numDocumentoIdentificacion": "123456789", "tipoUsuario": "12", "consecutivo": 1,
        "servicios": {"consultas": [{"codPrestador": "192030405001", "codServicio": 330, "vrServicio": 103_470, "conceptoRecaudo": "05", "consecutivo": 1}]}}]})
}

#[tokio::test]
async fn health_invoices_and_notes_carry_their_rips() {
    let (dian_url, dian) = fake_dian::start().await;
    let storage = scratch_directory("health");
    let mut configured = settings(&dian_url);
    configured.storage.clone_from(&storage);
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    dian.answer("SendBillSync", 200, ACCEPTED);
    let mut health = invoice(990_000_701);
    health["health_fields"] = health_fields();
    health["rips"] = rips();
    let issued = post(&app, "/api/ubl2.1/invoice", token, health).await;
    assert_eq!(issued["rips"]["numFactura"], "SETP990000701", "{issued}");
    assert_eq!(issued["rips"]["usuarios"][0]["consecutivo"], 1);
    let folder = storage.join("public").join(&company.nit);
    assert!(folder.join("RIPS-SETP990000701.json").exists());
    let signed = std::fs::read_to_string(folder.join("FES-SETP990000701.xml"))
        .expect("signed health invoice");
    let before_signature = signed.split("<ds:Signature").next().unwrap_or_default();
    assert_eq!(
        before_signature.matches("<ext:ExtensionContent>").count(),
        3
    );
    let mut note: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/credit-note.json"
    )))
    .expect("credit note fixture");
    note["billing_reference"]["number"] = json!("SETP990000701");
    note["rips"] = rips();
    let credited = post(&app, "/api/ubl2.1/credit-note", token, note).await;
    let debit = json!({"type_document_id": 5, "prefix": "ND", "from": 1, "to": 1000});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(debit),
    )
    .await;
    let mut charge: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/debit-note.json"
    )))
    .expect("debit note fixture");
    charge["billing_reference"]["number"] = json!("SETP990000701");
    charge["rips"] = rips();
    let charged = post(&app, "/api/ubl2.1/debit-note", token, charge).await;
    assert_eq!(charged["rips"]["tipoNota"], "ND", "{charged}");
    assert_eq!(
        (
            credited["rips"]["tipoNota"].clone(),
            credited["rips"]["numFactura"].clone()
        ),
        (json!("NC"), json!("SETP990000701")),
        "{credited}"
    );
}

#[tokio::test]
async fn export_invoices_without_a_declared_rate_print_the_current_dollar_rate() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let resolution = json!({"type_document_id": 2, "prefix": "SETE", "resolution": "18760000002", "resolution_date": TODAY_RESOLUTION, "technical_key": "export-key",
        "from": 1, "to": 5000, "date_from": TODAY_RESOLUTION, "date_to": "2030-01-01"});
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(resolution),
    )
    .await;
    dian.page(
        "/dian/cifras/scripts/HEconomics?type=All",
        "{\"results\": [{\"id\": 4521}]}",
    );
    dian.page("/dian/cifras/Paginas/DetalleTRM.aspx?DianId=4521&IsDlg=1", r#"<tr><td class="col-sm-6">Dólar Americano</td><td><span class="col-sm-12 dollarValue">3517,43</span></td></tr>"#);
    dian.answer("SendBillSync", 200, ACCEPTED);
    let today = (chrono::Utc::now() - chrono::TimeDelta::hours(5))
        .format("%Y-%m-%d")
        .to_string();
    let mut export: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/invoice-export.json"
    )))
    .expect("export fixture");
    export["date"] = json!(today);
    let declared = post(&app, "/api/ubl2.1/invoice-export", token, export.clone()).await;
    assert_eq!(declared["success"], true, "{declared}");
    let fetched = |dian: &fake_dian::Dian| {
        dian.requests()
            .iter()
            .filter(|request| request.contains("DetalleTRM"))
            .count()
    };
    assert_eq!(fetched(&dian), 0);
    export["number"] = json!(3);
    export["k_supplement"]
        .as_object_mut()
        .map(|supplement| supplement.remove("FctConvCop"));
    let current = post(&app, "/api/ubl2.1/invoice-export", token, export).await;
    assert_eq!(current["success"], true, "{current}");
    assert_eq!(fetched(&dian), 1);
}
