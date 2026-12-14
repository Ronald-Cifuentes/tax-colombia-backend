use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, TEST_SET, application, call, certificate, certificate_password, fake_dian, post,
    settings,
};

fn unsigned(kind: &str) -> &'static str {
    match kind {
        "NC" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/unsigned-credit-note.xml"
        )),
        "ND" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/unsigned-debit-note.xml"
        )),
        _ => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/unsigned-invoice.xml"
        )),
    }
}

fn request(kind: &str) -> Value {
    json!({
        "documentbase64": STANDARD.encode(unsigned(kind)), "certificate": certificate(), "password": certificate_password(), "softwareid": "a3b1c2d4",
        "technicalKey": "fc8eac422eba16e22ffd8c6f94b3f40a6e38162c", "pin": 12345, "documentnumber": 990_000_001, "tipodoc": kind,
        "identificationnumber": "900123456", "ambiente": "PRODUCCION", "testSetID": "set"
    })
}

#[tokio::test]
async fn documents_are_signed_and_sent_with_a_provided_certificate() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;

    let signed = post(&app, "/api/ubl2.1/signdocument", None, request("INVOICE")).await;
    assert_eq!(
        signed["message"], "El documento Nro 990000001 firmado con éxito",
        "{signed}"
    );
    assert_eq!(signed["cufe"].as_str().map(str::len), Some(96));
    let note = post(&app, "/api/ubl2.1/signdocument", None, request("NC")).await;
    assert!(note["cude"].is_string(), "{note}");
    let unsupported = post(&app, "/api/ubl2.1/signdocument", None, request("NOMINA")).await;
    assert_eq!(
        unsupported,
        json!({"message": "El tipo de documento NOMINA no es soportado por esta peticion", "success": "false"})
    );
    let mut wrong_password = request("INVOICE");
    wrong_password["password"] = json!(dian_test_credentials::random_secret());
    let unreadable = call(
        &app,
        "POST",
        "/api/ubl2.1/signdocument",
        None,
        Some(wrong_password),
    )
    .await;
    assert_eq!(unreadable.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        unreadable.json()["message"],
        "The certificate could not be read."
    );
    let mut broken = request("INVOICE");
    broken["documentbase64"] = json!("%%%");
    assert_eq!(
        post(&app, "/api/ubl2.1/signdocument", None, broken).await["message"],
        "The given data of the document was invalid."
    );
    let mut not_xml = request("INVOICE");
    not_xml["documentbase64"] = json!(STANDARD.encode("plain"));
    assert_eq!(
        crate::support::status(
            &app,
            "POST",
            "/api/ubl2.1/signdocument",
            None,
            Some(not_xml)
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        crate::support::status(
            &app,
            "POST",
            "/api/ubl2.1/signdocument",
            None,
            Some(json!({}))
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let mut bad_certificate = request("INVOICE");
    bad_certificate["certificate"] = json!("%%%");
    assert_eq!(
        crate::support::status(
            &app,
            "POST",
            "/api/ubl2.1/senddocument",
            None,
            Some(bad_certificate)
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    dian.answer("SendBillSync", 200, ACCEPTED);
    let sent = post(&app, "/api/ubl2.1/senddocument", None, request("INVOICE")).await;
    assert_eq!(
        sent["message"], "El documento Nro 990000001 firmado y enviado con éxito",
        "{sent}"
    );
    assert_eq!(
        sent["ResponseDian"]["Envelope"]["Body"]["SendBillSyncResponse"]["SendBillSyncResult"]["IsValid"],
        "true"
    );
    documents_are_signed_and_sent_with_a_provided_certificate_1(&app, &dian).await;
    documents_are_signed_and_sent_with_a_provided_certificate_2(&app).await;
}

async fn documents_are_signed_and_sent_with_a_provided_certificate_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
) {
    dian.answer("SendTestSetAsync", 200, TEST_SET);
    let mut habilitation = request("ND");
    habilitation["ambiente"] = json!("HABILITACION");
    let tested = post(app, "/api/ubl2.1/senddocument", None, habilitation).await;
    assert_eq!(
        tested["message"], "El documento Nro 990000001 firmado con éxito",
        "{tested}"
    );
    let mut credit = request("NC");
    credit["ambiente"] = json!("HABILITACION");
    assert!(post(app, "/api/ubl2.1/senddocument", None, credit).await["cude"].is_string());
    let mut unknown = request("INVOICE");
    unknown["ambiente"] = json!("PRUEBAS");
    assert_eq!(
        post(app, "/api/ubl2.1/senddocument", None, unknown).await["message"],
        "El ambiente de trabajo PRUEBAS no es valido para esta peticion"
    );
    let unsupported = post(app, "/api/ubl2.1/senddocument", None, request("NOMINA")).await;
    assert_eq!(unsupported["success"], "false");
    let mut garbage = request("INVOICE");
    garbage["documentbase64"] = json!("%%%");
    assert_eq!(
        crate::support::status(app, "POST", "/api/ubl2.1/senddocument", None, Some(garbage)).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let status = json!({"certificate": certificate(), "password": certificate_password(), "cufe": "abc", "zipkey": "def", "ambiente": "HABILITACION"});
    dian.answer(
        "GetStatus",
        200,
        ACCEPTED.replace("SendBillSync", "GetStatus"),
    );
    assert_eq!(
        post(app, "/api/ubl2.1/statusdocument", None, status.clone()).await["message"],
        "Consulta generada con éxito"
    );
    dian.answer(
        "GetStatusZip",
        200,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/get-status-zip.xml"
        )),
    );
    let mut production = status.clone();
    production["ambiente"] = json!("PRODUCCION");
    assert_eq!(
        post(app, "/api/ubl2.1/statuszip", None, production).await["message"],
        "Consulta generada con éxito"
    );
    let mut unreadable = status.clone();
    unreadable["password"] = json!(dian_test_credentials::random_secret());
    assert_eq!(
        crate::support::status(
            app,
            "POST",
            "/api/ubl2.1/statuszip",
            None,
            Some(unreadable.clone())
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        crate::support::status(
            app,
            "POST",
            "/api/ubl2.1/statusdocument",
            None,
            Some(unreadable)
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

async fn documents_are_signed_and_sent_with_a_provided_certificate_2(app: &axum::Router) {
    let status = json!({"certificate": certificate(), "password": certificate_password(), "cufe": "abc", "zipkey": "def", "ambiente": "HABILITACION"});
    assert_eq!(
        crate::support::status(
            app,
            "POST",
            "/api/ubl2.1/statusdocument",
            None,
            Some(json!({}))
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let offline = application(settings("http://127.0.0.1:9/WcfDianCustomerServices.svc")).await;
    assert_eq!(
        post(&offline, "/api/ubl2.1/statusdocument", None, status.clone()).await["success"],
        false
    );
    assert_eq!(
        post(&offline, "/api/ubl2.1/statuszip", None, status).await["success"],
        false
    );
    assert_eq!(
        post(
            &offline,
            "/api/ubl2.1/senddocument",
            None,
            request("INVOICE")
        )
        .await["success"],
        false
    );
}
