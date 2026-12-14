use std::io::{Cursor, Write};

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::support::{
    application, attached_document, call, configure, fake_dian, get, post, register, settings,
    xml_by_key,
};

const UUID: &str = "3c1d4d1e7f6a2b9c0d8e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a9b8c7d6e5f4a3b2c1d0e9f8a";

fn report(code: &str, receiver: &str) -> String {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file("xl/worksheets/sheet1.xml", SimpleFileOptions::default())
        .expect("sheet");
    let sheet = format!(
        "<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>CUFE/CUDE</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>NIT Receptor</t></is></c></row>\
         <row r=\"2\"><c r=\"A2\" t=\"inlineStr\"><is><t>{code}</t></is></c><c r=\"B2\"><v>{receiver}</v></c></row></sheetData></worksheet>"
    );
    archive.write_all(sheet.as_bytes()).expect("rows");
    STANDARD.encode(archive.finish().expect("workbook").into_inner())
}

#[tokio::test]
async fn purchases_are_loaded_extracted_received_and_listed() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let attached = attached_document(&company.nit);

    let unnamed = post(&app, "/api/load-document-by-cufe", token, json!({})).await;
    assert_eq!(unnamed["message"], "El campo cufe es requerido.");
    dian.answer(
        "GetXmlByDocumentKey",
        200,
        xml_by_key(&attached_document("800197268")),
    );
    let foreign = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(
        foreign["message"],
        format!(
            "El adquiriente del documento no corresponde a la empresa con nit: {}",
            company.nit
        )
    );
    dian.answer("GetXmlByDocumentKey", 200, xml_by_key("<CreditNote/>"));
    let not_invoice = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(
        not_invoice["message"],
        "El CUFE ingresado no corresponde al XML de un documento Invoice."
    );
    dian.answer(
        "GetXmlByDocumentKey",
        200,
        xml_by_key(&attached).replace("<b:Code>100</b:Code>", "<b:Code>99</b:Code>"),
    );
    let unknown = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(
        unknown["message"],
        "El XML para el trackId: 8bb918b1 fue encontrado"
    );
    dian.answer("GetXmlByDocumentKey", 503, "<html>caido</html>");
    let down = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(down["success"], false);

    dian.answer("GetXmlByDocumentKey", 200, xml_by_key(&attached));
    let loaded = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(loaded["saved"], false, "{loaded}");
    assert_eq!(loaded["data"]["customer"], company.nit);
    let saved = post(
        &app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID, "save": true}),
    )
    .await;
    assert_eq!(saved["saved"], true);
    purchases_are_loaded_extracted_received_and_listed_1(&app, &company, token, &attached).await;
    purchases_are_loaded_extracted_received_and_listed_2(&app, &dian, &company, token, &attached)
        .await;
}

async fn purchases_are_loaded_extracted_received_and_listed_1(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    attached: &str,
) {
    let again = post(
        app,
        "/api/load-document-by-cufe",
        token,
        json!({"cufe": UUID}),
    )
    .await;
    assert_eq!(again["already_exists"], true);

    let reception = |xml: &str, company_nit: &str| json!({"company_idnumber": company_nit, "xml_document": STANDARD.encode(xml)});
    let cases = [
        (
            reception("<roto", &company.nit),
            "El archivo no se pudo cargar, revise los problemas asociados",
        ),
        (
            reception("<Invoice/>", &company.nit),
            "El archivo  no es un AttachedDocument XML",
        ),
        (
            reception("<AttachedDocument/>", &company.nit),
            "El archivo no se encontro el ApplicationResponse dentro del AttachedDocument XML",
        ),
        (
            reception(
                "<AttachedDocument><x><![CDATA[<ApplicationResponse/>]]></x></AttachedDocument>",
                &company.nit,
            ),
            "el archivo no corresponde al AttachedDocument XML de un documento Invoice",
        ),
        (
            reception(attached, "800197268"),
            "El archivo  no corresponde un AttachedDocument XML del adquiriente 800197268",
        ),
        (
            reception(attached, &company.nit),
            "El archivo  ya existe en la base de datos...",
        ),
    ];
    for (body, message) in cases {
        let reply = post(app, "/api/process-seller-document-reception", token, body).await;
        assert_eq!(reply["message"], message);
    }
    let fresh = attached.replace("FEPV1234", "FEPV1235");
    let accepted = post(
        app,
        "/api/process-seller-document-reception",
        token,
        reception(&fresh, &company.nit),
    )
    .await;
    assert_eq!(accepted["success"], true);

    let empty = call(
        app,
        "POST",
        "/api/ubl2.1/purchases/extract",
        token,
        Some(json!({})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    let many: Vec<String> = (0..201).map(|index| format!("code-{index}")).collect();
    let too_many = call(
        app,
        "POST",
        "/api/ubl2.1/purchases/extract",
        token,
        Some(json!({"cufes": many})),
    )
    .await;
    assert_eq!(too_many.status, StatusCode::UNPROCESSABLE_ENTITY);
    let not_base64 = call(
        app,
        "POST",
        "/api/ubl2.1/purchases/extract",
        token,
        Some(json!({"report": "%%%"})),
    )
    .await;
    assert_eq!(not_base64.status, StatusCode::UNPROCESSABLE_ENTITY);
}

async fn purchases_are_loaded_extracted_received_and_listed_2(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
    attached: &str,
) {
    let not_workbook = call(
        app,
        "POST",
        "/api/ubl2.1/purchases/extract",
        token,
        Some(json!({"report": STANDARD.encode("plain")})),
    )
    .await;
    assert_eq!(not_workbook.status, StatusCode::UNPROCESSABLE_ENTITY);
    dian.answer(
        "GetXmlByDocumentKey",
        200,
        xml_by_key(&attached.replace("FEPV1234", "FEPV1236")),
    );
    let extracted = post(
        app,
        "/api/ubl2.1/purchases/extract",
        token,
        json!({"cufes": ["extracted-code"], "report": report("other-code", &company.nit)}),
    )
    .await;
    assert_eq!(
        extracted["message"], "Extracción finalizada: 1 documento(s) nuevo(s).",
        "{extracted}"
    );
    let statuses: Vec<&str> = extracted["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|document| document["status"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(statuses, ["saved", "existing"]);
    dian.answer("GetXmlByDocumentKey", 200, xml_by_key("<CreditNote/>"));
    let failed = post(
        app,
        "/api/ubl2.1/purchases/extract",
        token,
        json!({"cufes": ["x"]}),
    )
    .await;
    assert_eq!(failed["documents"][0]["status"], "failed");
    dian.answer("GetXmlByDocumentKey", 503, "<html>caido</html>");
    let unavailable = post(
        app,
        "/api/ubl2.1/purchases/extract",
        token,
        json!({"cufes": ["x"]}),
    )
    .await;
    assert_eq!(unavailable["success"], false);

    let page = get(app, "/api/ubl2.1/purchases?limit=1", token).await;
    assert_eq!(page["data"].as_array().map(Vec::len), Some(1));
    let next = page["next"].as_u64().expect("cursor");
    let rest = get(
        app,
        &format!("/api/ubl2.1/purchases?after={next}&limit=50"),
        token,
    )
    .await;
    assert_eq!(rest["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(rest["next"], serde_json::Value::Null);
}
