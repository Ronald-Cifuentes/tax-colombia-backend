use axum::http::StatusCode;
use serde_json::json;

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, fake_smtp, get, invoice, post, register,
    settings, status,
};

const ACQUIRER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/get-acquirer.xml"
));

#[tokio::test]
async fn customers_are_registered_consulted_and_mailed() {
    let (dian_url, dian) = fake_dian::start().await;
    let (smtp_port, mailbox) = fake_smtp::start().await;
    let mut configured = settings(&dian_url);
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = smtp_port;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "facturas@empresa.test".to_owned();
    let app = application(configured).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());

    let customer = json!({"identification_number": format!("C{}", company.nit), "dv": "1", "name": "CLIENTE <B>", "phone": "3001234567", "address": "CALLE 1", "email": "nuevo@cliente.test", "sendnotification": true});
    let registered = call(
        &app,
        "PUT",
        "/api/ubl2.1/register-update-customer",
        token,
        Some(customer.clone()),
    )
    .await
    .json();
    assert_eq!(
        registered["message"],
        "Cliente creado/actualizado con exito."
    );
    assert!(
        mailbox
            .received()
            .iter()
            .any(|message| message.contains("To: nuevo@cliente.test")
                && message.contains("Credenciales de Ingreso"))
    );
    let mut updated = customer.clone();
    updated["name"] = json!("CLIENTE ACTUALIZADO");
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/register-update-customer",
            token,
            Some(updated)
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/register-update-customer",
            token,
            Some(json!({}))
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let without_certificate = call(&app, "GET", "/api/customer/31/900765432", token, None).await;
    assert_eq!(
        without_certificate.status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    configure(&app, &company).await;
    dian.answer("GetAcquirer", 200, ACQUIRER);
    let acquirer = get(&app, "/api/customer/31/900765432", token).await;
    assert_eq!(acquirer["message"], "Consulta exitosa");
    dian.answer(
        "GetAcquirer",
        200,
        ACQUIRER.replace("<b:StatusCode>200", "<b:StatusCode>404"),
    );
    assert_eq!(
        get(&app, "/api/customer/31/900765432", token).await["success"],
        false
    );
    dian.answer(
        "GetAcquirer",
        500,
        fake_dian::FAULT.replace(" xml:lang=\"en-US\"", ""),
    );
    assert_eq!(
        get(&app, "/api/customer/31/900765432", token).await["message"],
        "Dian Error: The creator of this fault did not specify a Reason."
    );
    dian.answer("GetAcquirer", 500, fake_dian::FAULT);
    customers_are_registered_consulted_and_mailed_1(&app, &dian, &company, token, &mailbox).await;
    customers_are_registered_consulted_and_mailed_2(&app, &dian, &company, token).await;
}

async fn customers_are_registered_consulted_and_mailed_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
    mailbox: &crate::support::fake_smtp::Mailbox,
) {
    let fault = call(app, "GET", "/api/customer/31/900765432", token, None).await;
    assert_eq!(fault.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fault.json()["code"], "s:Client");
    let unreachable_settings = settings("http://127.0.0.1:9/WcfDianCustomerServices.svc");
    let offline = application(unreachable_settings).await;
    let offline_company = register(&offline).await;
    configure(&offline, &offline_company).await;
    let unreachable = get(
        &offline,
        "/api/customer/31/900765432",
        Some(&offline_company.token),
    )
    .await;
    assert_eq!(unreachable["success"], false);

    let changed = call(
        app,
        "POST",
        &format!("/api/change-customer-password/C{}/1", company.nit),
        None,
        None,
    )
    .await
    .json();
    assert_eq!(changed["success"], true, "{changed}");
    assert!(
        mailbox
            .received()
            .iter()
            .any(|message| message.contains("/accept-retrieve-password/"))
    );
    assert_eq!(
        call(
            app,
            "POST",
            "/api/change-customer-password/NOEXISTE/1",
            None,
            None
        )
        .await
        .json()["success"],
        false
    );
    let silent = json!({"identification_number": format!("S{}", company.nit), "name": "SIN CORREO", "phone": "3001234567", "address": "CALLE 2", "email": "sin@correo.test"});
    call(
        app,
        "PUT",
        "/api/ubl2.1/register-update-customer",
        token,
        Some(silent),
    )
    .await;

    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_080)),
    )
    .await;
    let before = mailbox.received().len();
    let sent = post(app, "/api/ubl2.1/send-email", token, json!({"prefix": "SETP", "number": "990000080", "alternate_email": "otro@cliente.test", "email_cc_list": [{"email": "cc@cliente.test"}]})).await;
    assert_eq!(sent["message"], "Envio realizado con éxito", "{sent}");
    assert_eq!(mailbox.received().len(), before + 2);
    let mailed = call(
        app,
        "POST",
        "/api/ubl2.1/query-events-prefix-number/SETP/990000080",
        token,
        None,
    )
    .await
    .json();
    assert!(mailed["send_email_date_time"].is_string(), "{mailed}");
    let only_copies = post(app, "/api/ubl2.1/send-email", token, json!({"prefix": "SETP", "number": "990000080", "only_send_to_cc_list": true, "email_cc_list": ["cc2@cliente.test"]})).await;
    assert_eq!(only_copies["success"], true);
}

async fn customers_are_registered_consulted_and_mailed_2(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    company: &crate::support::Company,
    token: Option<&str>,
) {
    let absent = post(
        app,
        "/api/ubl2.1/send-email",
        token,
        json!({"prefix": "SETP", "number": "1"}),
    )
    .await;
    assert_eq!(
        absent["message"],
        "Documento SETP-1 no existe en la base de datos."
    );
    let public = post(
        app,
        "/api/send-email-customer",
        None,
        json!({"company_idnumber": company.nit, "prefix": "SETP", "number": "990000080"}),
    )
    .await;
    assert_eq!(public["success"], true);
    let viewed = post(
        app,
        "/api/send-email-customer/1",
        None,
        json!({"company_idnumber": "1", "prefix": "SETP", "number": "990000080"}),
    )
    .await;
    assert_eq!(
        viewed["message"],
        "Esta compañia no existe en la base de datos."
    );

    let mut anonymous = invoice(990_000_081);
    anonymous["customer"] = json!({"identification_number": format!("N{}", company.nit), "name": "SIN CORREO", "type_document_identification_id": 3});
    call(app, "POST", "/api/ubl2.1/invoice", token, Some(anonymous)).await;
    let without_email = call(
        app,
        "POST",
        &format!("/api/change-customer-password/N{}/1", company.nit),
        None,
        None,
    )
    .await
    .json();
    assert_eq!(
        without_email["message"],
        "El adquiriente no tiene email registrado."
    );
    dian.answer("SendBillSync", 503, "<html>caido</html>");
    call(
        app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_082)),
    )
    .await;
    call(
        app,
        "GET",
        "/api/ubl2.1/invoice/state_document/1/990000082",
        token,
        None,
    )
    .await;
    let unattached = post(
        app,
        "/api/ubl2.1/send-email",
        token,
        json!({"prefix": "SETP", "number": "990000082"}),
    )
    .await;
    assert_eq!(unattached["success"], true, "{unattached}");
}

#[tokio::test]
async fn customer_emails_survive_smtp_failures() {
    let (dian_url, _dian) = fake_dian::start().await;
    let mut configured = settings(&dian_url);
    configured.mail.host = "127.0.0.1".to_owned();
    configured.mail.port = 9;
    configured.mail.encryption = "none".to_owned();
    configured.mail.from_address = "facturas@empresa.test".to_owned();
    let app = application(configured).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let customer = json!({"identification_number": format!("F{}", company.nit), "name": "CLIENTE", "phone": "3001234567", "address": "CALLE 1", "email": "falla@cliente.test", "sendnotification": true});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/register-update-customer",
            token,
            Some(customer)
        )
        .await,
        StatusCode::OK
    );
    let failed = call(
        &app,
        "POST",
        &format!("/api/change-customer-password/F{}/1", company.nit),
        None,
        None,
    )
    .await
    .json();
    assert_eq!(
        failed["message"],
        "No fue posible enviar el correo. Revise configuración SMTP y conectividad."
    );
}

#[tokio::test]
async fn credential_mails_can_depend_on_an_explicit_flag() {
    let (dian_url, dian) = fake_dian::start().await;
    let mut configured = settings(&dian_url);
    configured.documents.send_customer_credentials = false;
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    let mut body = invoice(990_000_001);
    body["send_customer_credentials"] = json!(true);
    let issued = post(&app, "/api/ubl2.1/invoice", Some(&company.token), body).await;
    assert_eq!(issued["success"], true, "{issued}");
}
