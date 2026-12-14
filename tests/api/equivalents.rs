use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, post, register, settings, status,
};

fn point_of_sale(number: u64) -> Value {
    json!({
        "number": number, "type_document_id": 15, "date": "2026-12-11", "time": "12:00:00", "due_date": "2026-12-11", "postal_zone_code": "630001",
        "software_manufacturer": {"name": "Ana Gómez", "business_name": "SOFTWARE SAS", "software_name": "Caja Fácil"},
        "buyer_benefits": {"code": "222222222222", "name": "Consumidor Final", "points": "0"},
        "cash_information": {"plate_number": "CAJA-01", "location": "Piso 1", "cashier": "Luis", "cash_type": "Mostrador", "sales_code": "V-9", "subtotal": "10000.00"},
        "customer": {"identification_number": "222222222222", "name": "Consumidor Final", "email": "cliente@example.com"},
        "payment_form": {"payment_form_id": 1, "payment_method_id": 10},
        "tax_totals": [{"tax_id": 1, "tax_amount": "1900.00", "percent": "19.00", "taxable_amount": "10000.00"}],
        "legal_monetary_totals": {"line_extension_amount": "10000.00", "tax_exclusive_amount": "10000.00", "tax_inclusive_amount": "11900.00", "payable_amount": "11900.00"},
        "invoice_lines": [{"unit_measure_id": 70, "invoiced_quantity": "1", "line_extension_amount": "10000.00", "free_of_charge_indicator": false, "description": "Café", "code": "CAFE",
            "type_item_identification_id": 4, "price_amount": "10000.00", "base_quantity": "1",
            "tax_totals": [{"tax_id": 1, "tax_amount": "1900.00", "taxable_amount": "10000.00", "percent": "19.00"}]}]
    })
}

#[tokio::test]
async fn equivalent_documents_use_their_own_software_and_environment() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let software = json!({"id": "a3b1c2d4-0000-4000-8000-000000000001", "pin": "12345", "ideqdocs": "c3b1c2d4-0000-4000-8000-000000000003", "pineqdocs": "67890"});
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
    let resolution = json!({"type_document_id": 15, "prefix": "POS", "resolution": "18760000015", "resolution_date": "2026-01-01", "technical_key": "pos-key", "from": 1, "to": 5000, "date_from": "2026-01-01", "date_to": "2030-01-01"});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/config/resolution",
            token,
            Some(resolution)
        )
        .await,
        StatusCode::OK
    );

    dian.answer("SendBillSync", 200, ACCEPTED);
    let ticket = post(&app, "/api/ubl2.1/eqdoc", token, point_of_sale(1001)).await;
    assert_eq!(ticket["urlinvoicexml"], "POSS-POS1001.xml", "{ticket}");
    assert_eq!(ticket["cude"].as_str().map(str::len), Some(96));
    let adjustment = json!({"type_document_id": 26, "prefix": "NCQ", "from": 1, "to": 100});
    let configured = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(adjustment),
    )
    .await;
    assert_eq!(configured.status, StatusCode::OK);
    let mut note: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/credit-note.json"
    )))
    .expect("credit note fixture");
    note["type_document_id"] = json!(26);
    note["prefix"] = json!("NCQ");
    note["is_eqdoc"] = json!(true);
    note["billing_reference"]["type_document_id"] = json!(15);
    let equivalent_note = post(&app, "/api/ubl2.1/credit-note", token, note).await;
    assert_eq!(
        equivalent_note["urlinvoicexml"], "NCQS-NCQ1.xml",
        "{equivalent_note}"
    );
    let wrong_type = call(
        &app,
        "POST",
        "/api/ubl2.1/eqdoc",
        token,
        Some(json!({"type_document_id": 1})),
    )
    .await;
    assert_eq!(wrong_type.status, StatusCode::UNPROCESSABLE_ENTITY);
}
