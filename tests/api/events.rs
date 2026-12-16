use std::io::{Cursor, Read};

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use zip::ZipArchive;

use crate::support::{
    ACCEPTED, answer_as, application, attached_document, call, configure, fake_dian, fake_smtp,
    get, invoice, post, register, settings, status, status_answer, xml_by_key,
};

const SUPPLIER: &str = "900765432";

fn event_answer(valid: bool) -> String {
    answer_as("SendEventUpdateStatus", valid)
}

#[tokio::test]
async fn radian_events_are_signed_sent_and_recorded() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    let attached = attached_document(&company.nit);

    let invalid = call(
        &app,
        "POST",
        "/api/ubl2.1/send-event",
        token,
        Some(json!({"event_id": 1})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    let garbage = json!({"event_id": 1, "base64_attacheddocument_name": "x.xml", "base64_attacheddocument": STANDARD.encode("<no")});
    let unreadable = post(&app, "/api/ubl2.1/send-event", token, garbage).await;
    assert_eq!(
        unreadable["message"],
        "El archivo no se pudo cargar, revise los problemas asociados"
    );
    let other = json!({"event_id": 1, "base64_attacheddocument_name": "x.xml", "base64_attacheddocument": STANDARD.encode("<Invoice/>")});
    let not_attached = post(&app, "/api/ubl2.1/send-event", token, other).await;
    assert_eq!(
        not_attached["message"],
        "El archivo no es un AttachedDocument XML"
    );

    dian.answer("SendEventUpdateStatus", 200, event_answer(true));
    let request = json!({"event_id": 1, "base64_attacheddocument_name": "ad0900765432.xml", "base64_attacheddocument": STANDARD.encode(&attached), "sendmail": true});
    let sent = post(&app, "/api/ubl2.1/send-event", token, request).await;
    assert_eq!(sent["success"], true, "{sent}");
    assert_eq!(
        sent["message"],
        "ApplicationResponse #FEPV1234 generada con éxito"
    );
    assert_eq!(sent["cude"].as_str().map(str::len), Some(96));
    let purchases = get(&app, "/api/ubl2.1/purchases", token).await;
    let received = &purchases["data"][0];
    assert_eq!(received["acu_recibo"], 1, "{purchases}");
    assert_eq!(received["xml"], "ad0900765432.xml");
    let file = call(
        &app,
        "GET",
        &format!("/api/receivedfile/{}/ad0900765432.xml", company.nit),
        None,
        None,
    )
    .await;
    assert_eq!(file.status, StatusCode::OK);

    dian.answer("GetXmlByDocumentKey", 200, xml_by_key(&attached));
    let data_event = json!({"event_id": 3, "document_reference": {"cufe": received["cufe"]}, "issuer_party": {"identification_number": "1020304050", "first_name": "Ana", "last_name": "Rojas", "organization_department": "Compras", "job_title": "Jefe"}});
    let by_data = post(&app, "/api/ubl2.1/send-event-data", token, data_event).await;
    assert_eq!(by_data["success"], true, "{by_data}");
    dian.answer("GetXmlByDocumentKey", 200, xml_by_key("<CreditNote/>"));
    let not_invoice = post(
        &app,
        "/api/ubl2.1/send-event-data",
        token,
        json!({"event_id": 1, "document_reference": {"cufe": "x"}}),
    )
    .await;
    assert_eq!(
        not_invoice["message"],
        "El CUFE ingresado no corresponde al XML de un documento Invoice."
    );

    let accept = |event: &str| json!({"company_idnumber": SUPPLIER, "customer_idnumber": company.nit, "prefix": "FEPV", "docnumber": "FEPV1234", "eventcode": event, "rejection_id": "1"});
    let acknowledged = post(&app, "/api/accept-reject-document", token, accept("4")).await;
    assert_eq!(
        acknowledged,
        json!({"success": true, "message": "La Factura electrónica SETP990000001, ha sido autorizada."})
    );
    dian.answer("SendEventUpdateStatus", 200, event_answer(false));
    let refused = post(&app, "/api/accept-reject-document", token, accept("2")).await;
    assert_eq!(refused["success"], false);
    assert_eq!(
        refused["detail"],
        "La Factura electrónica SETP990000001, ha sido autorizada. | Regla: FAK55, Notificación: Correo electrónico no informado"
    );
    dian.answer("SendEventUpdateStatus", 200, event_answer(true));
    let rejection = post(&app, "/api/accept-reject-document", token, accept("2")).await;
    assert_eq!(rejection["success"], true);
    radian_events_are_signed_sent_and_recorded_1(&app, &dian, &company, token, &attached).await;
    radian_events_are_signed_sent_and_recorded_2(&app, &dian, &company, token).await;
    radian_events_are_signed_sent_and_recorded_3(&app, &dian, token).await;
}

async fn radian_events_are_signed_sent_and_recorded_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
    attached: &str,
) {
    let accept = |event: &str| json!({"company_idnumber": SUPPLIER, "customer_idnumber": company.nit, "prefix": "FEPV", "docnumber": "FEPV1234", "eventcode": event, "rejection_id": "1"});
    dian.answer("SendEventUpdateStatus", 503, "<html>caido</html>");
    let down = post(app, "/api/accept-reject-document", token, accept("1")).await;
    assert_eq!(down["success"], false);
    assert!(down.get("detail").is_none());
    dian.answer(
        "GetXmlByDocumentKey",
        200,
        xml_by_key(&attached.replace("FEPV1234", "FEPV1240")),
    );
    let unfiled = json!({"event_id": 1, "document_reference": {"cufe": "otro"}});
    dian.answer("SendEventUpdateStatus", 200, event_answer(true));
    assert_eq!(
        post(app, "/api/ubl2.1/send-event-data", token, unfiled).await["success"],
        true
    );
    let mut by_code = accept("1");
    by_code["docnumber"] = json!("FEPV1240");
    by_code["prefix"] = json!("");
    let coded = post(app, "/api/accept-reject-document", token, by_code).await;
    assert_eq!(coded["success"], true, "{coded}");
    dian.answer("GetXmlByDocumentKey", 503, "<html>caido</html>");
    assert_eq!(
        post(
            app,
            "/api/ubl2.1/send-event-data",
            token,
            json!({"event_id": 1, "document_reference": {"cufe": "x"}})
        )
        .await["success"],
        false
    );
    dian.answer("GetXmlByDocumentKey", 200, xml_by_key("<Invoice/>"));
    let unparsable = post(
        app,
        "/api/ubl2.1/send-event-data",
        token,
        json!({"event_id": 1, "document_reference": {"cufe": "x"}}),
    )
    .await;
    assert_eq!(
        unparsable["message"],
        "El CUFE ingresado no corresponde al XML de un documento Invoice."
    );
    let foreign = call(
        app,
        "POST",
        "/api/accept-reject-document",
        token,
        Some(json!({"customer_idnumber": "1", "eventcode": "1"})),
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    let unknown = call(
        app,
        "POST",
        "/api/accept-reject-document",
        token,
        Some(json!({"customer_idnumber": company.nit, "eventcode": "1", "docnumber": "0"})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    dian.answer("SendBillSync", 200, "<html>caido</html>");
    call(
        app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_050)),
    )
    .await;
    call(
        app,
        "GET",
        "/api/ubl2.1/invoice/state_document/1/990000050",
        token,
        None,
    )
    .await;
    let tacit = json!({"company_idnumber": company.nit, "customer_idnumber": SUPPLIER, "docnumber": "990000050", "eventcode": "5"});
    let without_code = post(app, "/api/accept-reject-document", token, tacit).await;
    assert_eq!(
        without_code["message"],
        "No se encontró el archivo XML adjunto ni el CUFE del documento para enviar el evento."
    );
}

async fn radian_events_are_signed_sent_and_recorded_2(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
) {
    let unknown_tacit = json!({"company_idnumber": company.nit, "customer_idnumber": SUPPLIER, "docnumber": "1", "eventcode": "5"});
    assert_eq!(
        status(
            app,
            "POST",
            "/api/accept-reject-document",
            token,
            Some(unknown_tacit)
        )
        .await,
        StatusCode::NOT_FOUND
    );

    dian.answer("SendBillSync", 200, ACCEPTED);
    let issued = post(app, "/api/ubl2.1/invoice", token, invoice(990_000_051)).await;
    let cufe = issued["cufe"].as_str().expect("issued code").to_owned();
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000051, ha sido autorizada.",
            &cufe,
            "fv",
        ),
    );
    call(
        app,
        "POST",
        &format!("/api/ubl2.1/regeneratepdf/SETP/990000051/{cufe}"),
        token,
        None,
    )
    .await;
    dian.answer("SendEventUpdateStatus", 200, event_answer(true));
    let tacit = json!({"company_idnumber": company.nit, "customer_idnumber": SUPPLIER, "prefix": "SETP", "docnumber": "990000051", "eventcode": "5"});
    let accepted = post(app, "/api/accept-reject-document", token, tacit).await;
    assert_eq!(accepted["success"], true, "{accepted}");
    let by_number = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-prefix-number/SETP/990000051",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(by_number["Aceptación expresa"], true, "{by_number}");
    let by_uuid = call(
        app,
        "POST",
        &format!("/api/ubl2.1/query-events-uuid/{cufe}"),
        token,
        None,
    )
    .await
    .json();
    assert_eq!(by_uuid["success"], true);
    let pending = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-prefix-number/SETP/990000050",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(pending["Aceptación Tácita"], true, "{pending}");
    let missing = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-uuid/nada",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(
        missing["message"],
        "El documento no fue encontrado en la base de datos..."
    );
}

async fn radian_events_are_signed_sent_and_recorded_3(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    token: Option<&str>,
) {
    let missing = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-prefix-number/X/1",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(missing["success"], false);

    dian.page("/document/ShowDocumentToPublic/abc123", "<table><tr><td>030</td><td>Acuse</td><td>2026-12-11</td><td>1</td><td>A</td><td>2</td><td>B</td></tr></table>");
    let catalog = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-cufe-dian/abc-123/2",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(catalog["Evento_030"][0]["Descripción"], "Acuse");
    let production = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-cufe-dian/abc123/1",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(production["Evento_030"][0]["Emisor"], "A");
    let empty: Value = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-cufe-dian/none/2",
        token,
        None,
    )
    .await
    .json();
    assert_eq!(empty["message"], "Sin eventos!");
}

fn attachment(message: &str) -> Vec<u8> {
    let part = &message[message
        .find("Content-Disposition: attachment")
        .expect("attachment")..];
    let start = part.find("\n\n").expect("attachment body") + 2;
    let end = part[start..]
        .find("\n--")
        .map_or(part.len(), |end| start + end);
    STANDARD
        .decode(part[start..end].replace('\n', ""))
        .expect("base64 attachment")
}

#[tokio::test]
async fn accepted_events_are_printed_and_mailed_with_their_attached_document() {
    let (dian_url, dian) = fake_dian::start().await;
    let (smtp_port, mailbox) = fake_smtp::start().await;
    let mut configured = settings(&dian_url);
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = smtp_port;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "eventos@empresa.test".to_owned();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    dian.answer("SendEventUpdateStatus", 200, event_answer(true));
    let request = json!({"event_id": 1, "base64_attacheddocument_name": "ad0900765432.xml", "base64_attacheddocument": STANDARD.encode(attached_document(&company.nit)),
        "sendmail": true, "sendmailtome": "1", "email_cc_list": [{"email": "contabilidad@empresa.test"}]});
    let sent = post(
        &app,
        "/api/ubl2.1/send-event",
        Some(&company.token),
        request,
    )
    .await;
    assert_eq!(sent["success"], true, "{sent}");

    let messages = mailbox.received();
    assert_eq!(messages.len(), 3);
    let recipients = [
        "cliente@example.com",
        company.email.as_str(),
        "contabilidad@empresa.test",
    ];
    for (message, recipient) in messages.iter().zip(recipients) {
        assert!(message.contains(&format!("To: {recipient}")), "{message}");
    }
    let unfolded = messages[0].replace("\n ", " ");
    assert!(
        unfolded.contains(&format!(
            "Evento;FEPV1234;{};EMPRESA DE PRUEBAS SAS;{SUPPLIER}FEPV1234030;030",
            company.nit
        )),
        "{unfolded}"
    );
    let mut archive = ZipArchive::new(Cursor::new(attachment(&messages[0]))).expect("zip");
    let names: Vec<String> = archive
        .file_names()
        .map(|name| name.expect("zip entry name").into_owned())
        .collect();
    let container = names
        .iter()
        .filter_map(|name| name.strip_suffix(".xml"))
        .find(|name| name.starts_with(&format!("ad030{:0>10}000", company.nit)))
        .expect("attached document")
        .to_owned();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&format!("{container}.pdf")), "{names:?}");
    let mut attached = String::new();
    archive
        .by_name(&format!("{container}.xml"))
        .expect("attached document")
        .read_to_string(&mut attached)
        .expect("utf8");
    assert!(attached.contains("<AttachedDocument") && attached.contains("ApplicationResponse"));
    let key = format!("030-{}-FEPV-FEPV1234", company.nit);
    for (file, start) in [
        (format!("EVS-{}FEPV1234030.pdf", company.nit), "%PDF"),
        (format!("EVS-{key}.zip"), "PK"),
        (format!("EV-{key}.xml"), "<?xml"),
        (format!("ReqEV-{key}.xml"), "<"),
        (format!("RptaEV-{key}.xml"), "<"),
    ] {
        let stored = call(
            &app,
            "GET",
            &format!("/api/invoice/{}/{file}", company.nit),
            None,
            None,
        )
        .await;
        assert!(stored.body.starts_with(start.as_bytes()), "{file}");
    }
    let tacit = json!({"event_id": 5, "base64_attacheddocument_name": "ad0900765432.xml", "base64_attacheddocument": STANDARD.encode(attached_document(&company.nit)), "sendmail": true});
    let accepted = post(&app, "/api/ubl2.1/send-event", Some(&company.token), tacit).await;
    assert_eq!(accepted["success"], true, "{accepted}");
    let messages = mailbox.received();
    assert_eq!(messages.len(), 4);
    assert!(
        messages[3].contains(&format!("To: {}", company.email)),
        "{}",
        messages[3]
    );
}
