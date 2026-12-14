use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use crate::support::{
    REJECTED, application, call, configure, dian_file_name, fake_dian, get, invoice, post,
    register, settings, status_answer,
};

const STATUS_ZIP: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/get-status-zip.xml"
));
const XML_BY_KEY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/get-xml-by-document-key.xml"
));
const NUMBERING_RANGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/get-numbering-range.xml"
));
const STATUS_EVENT: &str = "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\"><s:Body><GetStatusEventResponse xmlns=\"http://wcf.dian.colombia\"><GetStatusEventResult><IsValid>true</IsValid></GetStatusEventResult></GetStatusEventResponse></s:Body></s:Envelope>";

#[tokio::test]
async fn dian_queries_store_transcripts_and_regenerate_attachments() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    dian.answer("SendBillSync", 200, REJECTED);
    let rejected = post(&app, "/api/ubl2.1/invoice", token, invoice(990_000_040)).await;
    let cufe = rejected["cufe"].as_str().expect("stamped code").to_owned();
    let file_name = dian_file_name("fv", &company.nit, 1);

    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000040, ha sido autorizada.",
            &cufe,
            &file_name,
        ),
    );
    let status = post(
        &app,
        &format!("/api/ubl2.1/status/document/{cufe}"),
        token,
        json!({"atacheddocument_name_prefix": "A-"}),
    )
    .await;
    assert_eq!(status["message"], "Consulta generada con éxito");
    assert_eq!(status["cufecude"], cufe);
    let attached = String::from_utf8(
        STANDARD
            .decode(status["attacheddocument"].as_str().expect("attached"))
            .expect("base64"),
    )
    .expect("utf8");
    assert!(attached.contains("AttachedDocument"));
    assert!(
        status["reqzip"]
            .as_str()
            .is_some_and(|request| !request.is_empty())
    );
    let current = get(&app, "/api/ubl2.1/invoice/current_number/1", token).await;
    assert_eq!(current["number"], 990_000_041);
    let stored = get(
        &app,
        &format!(
            "/api/ubl2.1/download/{}/A-{}.xml/BASE64",
            company.nit,
            file_name.replacen("fv", "ad", 1)
        ),
        token,
    )
    .await;
    assert_eq!(stored["success"], true, "{stored}");

    let foldered = post(
        &app,
        &format!("/api/ubl2.1/status/document/{cufe}/carpeta"),
        token,
        json!({"is_payroll": true}),
    )
    .await;
    assert_eq!(foldered["attacheddocument"], "");
    assert_eq!(foldered["cufecude"], cufe);
    let equivalent = post(
        &app,
        &format!("/api/ubl2.1/status/document/{cufe}"),
        token,
        json!({"is_eqdoc": true}),
    )
    .await;
    assert_eq!(equivalent["cufecude"], cufe);
    dian.answer(
        "GetStatus",
        200,
        status_answer("x", &cufe, &file_name).replace("<b:IsValid>true", "<b:IsValid>false"),
    );
    let invalid = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/status/document/{cufe}"),
        token,
        None,
    )
    .await
    .json();
    dian_queries_store_transcripts_and_regenerate_attachments_1(
        &app, &dian, token, &cufe, &invalid,
    )
    .await;
    dian_queries_store_transcripts_and_regenerate_attachments_2(
        &app, &dian, &company, token, &cufe,
    )
    .await;
}

async fn dian_queries_store_transcripts_and_regenerate_attachments_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    token: Option<&str>,
    cufe: &str,
    invalid: &serde_json::Value,
) {
    assert_eq!(invalid["cufecude"], "");
    let unsafe_track = call(
        app,
        "POST",
        "/api/ubl2.1/status/document/a%5Cb",
        token,
        None,
    )
    .await;
    assert_eq!(unsafe_track.status, StatusCode::UNPROCESSABLE_ENTITY);

    dian.answer("GetStatusZip", 200, STATUS_ZIP);
    let zip = call(app, "POST", "/api/ubl2.1/status/zip/zip-key", token, None)
        .await
        .json();
    assert_eq!(zip["cufecude"], "8bb918b1");
    assert_eq!(zip["attacheddocument"], "");
    let zip_folder = call(
        app,
        "POST",
        "/api/ubl2.1/status/zip/zip-key/carpeta",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(zip_folder["message"], "Consulta generada con éxito");

    dian.answer("GetStatusEvent", 200, STATUS_EVENT);
    let events = call(
        app,
        "POST",
        &format!("/api/ubl2.1/status/events-document/{cufe}"),
        token,
        None,
    )
    .await
    .json();
    assert_eq!(events["success"], true);
    assert_eq!(
        events["ResponseDian"]["Envelope"]["Body"]["GetStatusEventResponse"]["GetStatusEventResult"]
            ["IsValid"],
        "true"
    );

    dian.answer("GetXmlByDocumentKey", 200, XML_BY_KEY);
    let xml = post(
        app,
        "/api/ubl2.1/xml/document/8bb918b1",
        token,
        json!({"is_event": true}),
    )
    .await;
    assert_eq!(xml["success"], true);
    let xml_folder = post(
        app,
        "/api/ubl2.1/xml/document/8bb918b1/carpeta",
        token,
        json!({"is_payroll": true}),
    )
    .await;
    assert_eq!(xml_folder["success"], true);
    dian.answer(
        "GetXmlByDocumentKey",
        200,
        XML_BY_KEY.replace("<b:Code>100</b:Code>", "<b:Code>99</b:Code>"),
    );
    let missing = call(
        app,
        "POST",
        "/api/ubl2.1/xml/document/8bb918b1",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(missing["success"], false);
}

async fn dian_queries_store_transcripts_and_regenerate_attachments_2(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
    cufe: &str,
) {
    let wrong_flag = call(
        app,
        "POST",
        "/api/ubl2.1/xml/document/8bb918b1",
        token,
        Some(json!({"is_event": "quizas"})),
    )
    .await;
    assert_eq!(wrong_flag.status, StatusCode::UNPROCESSABLE_ENTITY);

    let unnamed = call(
        app,
        "POST",
        "/api/ubl2.1/numbering-range",
        token,
        Some(json!({})),
    )
    .await;
    assert_eq!(unnamed.status, StatusCode::UNPROCESSABLE_ENTITY);
    dian.answer("GetNumberingRange", 200, NUMBERING_RANGE);
    let ranges = post(
        app,
        "/api/ubl2.1/numbering-range",
        token,
        json!({"IDSoftware": "a3b1c2d4"}),
    )
    .await;
    assert_eq!(ranges["message"], "Consulta generada con éxito");
    assert!(
        dian.requests()
            .iter()
            .any(|request| request.contains("GetNumberingRange") && request.contains(&company.nit))
    );

    dian.answer("GetStatusEvent", 503, "<html>caido</html>");
    let down = call(
        app,
        "POST",
        &format!("/api/ubl2.1/status/events-document/{cufe}"),
        token,
        None,
    )
    .await
    .json();
    assert_eq!(down["success"], false);
    dian.answer("GetNumberingRange", 503, "<html>caido</html>");
    let down = post(
        app,
        "/api/ubl2.1/numbering-range",
        token,
        json!({"IDSoftware": "a3b1c2d4"}),
    )
    .await;
    assert_eq!(down["success"], false);
}

#[tokio::test]
async fn queries_require_a_usable_certificate() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    for path in [
        "/api/ubl2.1/status/document/x",
        "/api/ubl2.1/status/zip/x",
        "/api/ubl2.1/status/events-document/x",
        "/api/ubl2.1/xml/document/x",
    ] {
        let reply = call(&app, "POST", path, token, None).await.json();
        assert_eq!(
            reply["message"], "No se pudo obtener la fecha de expiración del certificado",
            "{path}"
        );
    }
    let ranges = post(
        &app,
        "/api/ubl2.1/numbering-range",
        token,
        json!({"IDSoftware": "x"}),
    )
    .await;
    assert_eq!(ranges["certificate_days_left"], 0);
}

#[tokio::test]
async fn unreachable_dian_answers_with_the_unavailable_message() {
    let app = application(settings("http://127.0.0.1:9/WcfDianCustomerServices.svc")).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    for path in ["/api/ubl2.1/status/document/x", "/api/ubl2.1/status/zip/x"] {
        let reply = call(&app, "POST", path, token, None).await.json();
        assert_eq!(
            reply["message"],
            "El servicio de la DIAN no está disponible en este momento. Por favor, inténtelo más tarde.",
            "{path}"
        );
    }
}
