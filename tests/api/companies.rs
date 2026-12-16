use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::Digest;

use crate::support::{
    application, call, certificate, certificate_password, check_digit, company_body, get, nit,
    operator_key, post, register, settings, status,
};

const NO_DIAN: &str = "http://127.0.0.1:9/WcfDianCustomerServices.svc";

#[tokio::test]
async fn registration_issues_random_credentials_once() {
    let app = application(settings(NO_DIAN)).await;
    let nit = nit();
    let dv = check_digit(&nit);
    let email = format!("{nit}@empresa.test");
    let reply = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        Some(company_body(&email)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["success"], true);
    assert_eq!(body["message"], "Empresa creada/actualizada con éxito");
    let token = body["token"].as_str().expect("token");
    assert!(token.starts_with("dian_"));
    assert_eq!(body["password"].as_str().map(str::len), Some(16));
    assert_eq!(body["company"]["identification_number"], nit.as_str());
    assert_eq!(body["company"]["dv"], dv.to_string());
    assert_eq!(body["company"]["language_id"], 79);
    assert_eq!(body["company"]["type_environment_id"], 2);
    assert_eq!(body["company"]["user"]["email"], email.as_str());
    assert_eq!(body["company"]["password"], Value::Null);
    assert_eq!(body["company"]["send"], json!([]));

    let plan = json!({"id": 1, "name": format!("Plan {nit}"), "qty_docs_invoice": 100, "qty_docs_payroll": 1, "qty_docs_radian": 1, "qty_docs_ds": 1, "period": 1});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/plan",
            Some(operator_key()),
            Some(plan)
        )
        .await,
        StatusCode::OK
    );
    let mut update = company_body(&email);
    update["mail_host"] = json!("smtp.example.com");
    update["mail_port"] = json!("587");
    update["mail_username"] = json!("user");
    update["mail_password"] = json!(dian_test_credentials::random_secret());
    update["mail_encryption"] = json!("tls");
    update["type_plan_id"] = json!(1);
    update["renew_plan"] = json!(true);
    update["start_plan_date2"] = json!("2026-01-01 08:30");
    let updated = post(
        &app,
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        update,
    )
    .await;
    assert_eq!(updated["success"], true);
    assert_eq!(updated["token"], Value::Null);
    assert_eq!(updated["password"], Value::Null);
    assert_eq!(updated["company"]["user"]["mail_password"], "********");
    assert_eq!(updated["company"]["type_plan_id"], 1);
    assert!(
        updated["company"]["start_plan_date"]
            .as_str()
            .is_some_and(|date| date.ends_with(":00"))
    );
    assert_eq!(
        updated["company"]["start_plan_date2"],
        "2026-01-01 08:30:00"
    );

    let config = get(&app, "/api/ubl2.1/emailconfig", Some(token)).await;
    assert_eq!(config["MAIL_HOST"], "smtp.example.com");
    assert_eq!(config["MAIL_PASSWORD"], "********");
    assert_eq!(
        config["message"],
        "Configuración de envíos de e-mail personalizada para la empresa."
    );
}

#[tokio::test]
async fn registration_requires_the_operator_key_and_valid_data() {
    let app = application(settings(NO_DIAN)).await;
    let nit = nit();
    let dv = check_digit(&nit);
    let path = format!("/api/ubl2.1/config/{nit}/{dv}");
    let anonymous = call(&app, "POST", &path, None, Some(company_body("a@b.co"))).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        anonymous.json(),
        json!({"success": false, "message": "Error interno del servidor", "error": "Unauthenticated."})
    );
    let wrong_digit = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{nit}/{}", (dv + 1) % 10),
        Some(operator_key()),
        Some(company_body("a@b.co")),
    )
    .await;
    assert_eq!(wrong_digit.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        wrong_digit.json()["error"],
        "Error, el digito de verificacion no es valido para este NIT."
    );
    let missing = post(&app, &path, Some(operator_key()), json!({})).await;
    assert_eq!(
        missing["error"],
        "El campo type document identification id es obligatorio. (and 9 more errors)"
    );
    assert_eq!(
        missing["errors"]["phone"],
        json!(["El campo teléfono es obligatorio."])
    );
    let without_digit = post(
        &app,
        &format!("/api/ubl2.1/config/{nit}"),
        Some(operator_key()),
        company_body("a@b.co"),
    )
    .await;
    assert_eq!(
        without_digit["errors"]["dv"],
        json!(["El campo dv es obligatorio."])
    );
}

#[tokio::test]
async fn registration_can_be_disabled() {
    let mut configured = settings(NO_DIAN);
    configured.registration = false;
    let app = application(configured).await;
    let reply = call(
        &app,
        "POST",
        "/api/ubl2.1/config/900123456/8",
        Some(operator_key()),
        Some(company_body("a@b.co")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let deletion = call(
        &app,
        "POST",
        "/api/ubl2.1/config/delete/900123456/a@b.co",
        Some(operator_key()),
        None,
    )
    .await;
    assert_eq!(deletion.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_email_owned_by_another_company_is_rejected_on_update() {
    let app = application(settings(NO_DIAN)).await;
    let first = register(&app).await;
    let second = register(&app).await;
    let reply = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", second.nit, second.dv),
        Some(operator_key()),
        Some(company_body(&first.email)),
    )
    .await;
    assert_eq!(
        reply.json(),
        json!({
            "message": "Error de registro, el correo electronico ya existe o es el mismo que tiene registrado actualmente.",
            "success": false,
        })
    );
}

#[tokio::test]
async fn malformed_and_unknown_tokens_are_rejected() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let forged = format!("dian_{}", "A".repeat(32));
    let legacy_digest = crate::support::hex(&sha2::Sha256::digest(b"900123456"));
    for token in [
        company.nit.as_str(),
        legacy_digest.as_str(),
        "dian_x",
        forged.as_str(),
        "siv1:abc",
    ] {
        let reply = call(&app, "GET", "/api/ubl2.1/emailconfig", Some(token), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{token}");
    }
    let accepted = call(
        &app,
        "GET",
        "/api/ubl2.1/emailconfig",
        Some(&company.token),
        None,
    )
    .await;
    assert_eq!(accepted.status, StatusCode::OK);
}

#[tokio::test]
async fn imported_legacy_tokens_work_once_and_are_rotated() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let legacy = format!("{:0>64}", company.nit);
    let mut database =
        <sqlx::MySqlConnection as sqlx::Connection>::connect(&crate::support::database_url())
            .await
            .expect("test database");
    let email = &company.email;
    sqlx::query("UPDATE users SET api_token = ? WHERE email = ?")
        .bind(&legacy)
        .bind(email)
        .execute(&mut database)
        .await
        .expect("legacy token");
    let first = call(&app, "GET", "/api/ubl2.1/emailconfig", Some(&legacy), None).await;
    assert_eq!(first.status, StatusCode::OK);
    let rotated = first.headers["x-api-token-rotated"]
        .to_str()
        .expect("rotated token")
        .to_owned();
    assert!(rotated.starts_with("dian_"));
    let again = call(&app, "GET", "/api/ubl2.1/emailconfig", Some(&legacy), None).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED);
    let renewed = call(&app, "GET", "/api/ubl2.1/emailconfig", Some(&rotated), None).await;
    assert_eq!(renewed.status, StatusCode::OK);
    let stored: String = sqlx::query_scalar("SELECT api_token FROM users WHERE email = ?")
        .bind(email)
        .fetch_one(&mut database)
        .await
        .expect("stored token");
    assert!(stored.starts_with("siv1:"));
}

#[tokio::test]
async fn software_environments_and_resolutions_are_configured_per_company() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let missing = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/environment",
        token,
        Some(json!({"type_environment_id": 1})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let invalid = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/software",
        token,
        Some(json!({"id": "abc", "pin": "12"})),
    )
    .await;
    assert_eq!(
        invalid.json()["errors"]["pin"],
        json!(["pin debe tener 5 dígitos."])
    );
    let software = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/software",
        token,
        Some(json!({"id": "a3b1c2d4", "pin": 12345})),
    )
    .await
    .json();
    assert_eq!(software["message"], "Software creado/actualizado con éxito");
    assert_eq!(software["software"]["identifier"], "a3b1c2d4");
    assert_eq!(software["software"]["url"], NO_DIAN);
    let updated = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/softwaresupportdocument",
        token,
        Some(json!({"idsupportdocument": "sd-1", "pinsupportdocument": "54321"})),
    )
    .await
    .json();
    assert_eq!(updated["software"]["identifier"], "a3b1c2d4");
    assert_eq!(updated["software"]["identifier_support_document"], "sd-1");

    let bad_environment = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/environment",
        token,
        Some(json!({"nomina": 9})),
    )
    .await
    .json();
    assert_eq!(
        bad_environment["errors"]["nomina"],
        json!(["El ambiente de nómina seleccionado no es válido."])
    );
    let switched = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/environment",
        token,
        Some(json!({"factura_ventas": "1", "eventos_radian": 1})),
    )
    .await
    .json();
    assert_eq!(switched["message"], "Ambiente actualizado con éxito");
    assert_eq!(switched["company"]["type_environment_id"], 1);
    assert_eq!(switched["company"]["event_type_environment_id"], 1);

    let resolution = json!({
        "type_document_id": 1, "prefix": "SETP", "resolution": "18760000001", "resolution_date": "2019-01-19",
        "technical_key": "fc8eac422eba16e22ffd8c6f94b3f40a6e38162c", "from": 990_000_000, "to": 995_000_000,
        "date_from": "2019-01-19", "date_to": "2030-01-19"
    });
    software_environments_and_resolutions_are_configured_per_company_1(
        &app,
        &company,
        token,
        &resolution,
    )
    .await;
    software_environments_and_resolutions_are_configured_per_company_2(&app, token).await;
}

async fn software_environments_and_resolutions_are_configured_per_company_1(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    resolution: &serde_json::Value,
) {
    let stored = call(
        app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(resolution.clone()),
    )
    .await
    .json();
    assert_eq!(stored["message"], "Resolución creada/actualizada con éxito");
    assert_eq!(stored["resolution"]["next_consecutive"], "SETP990000000");
    assert_eq!(stored["resolution"]["type_environment_id"], 1);
    let mut again = resolution.clone();
    again["to"] = json!(995_000_001);
    again["delete_all_type_resolutions"] = json!(false);
    let restored = call(
        app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(again),
    )
    .await
    .json();
    assert_eq!(restored["resolution"]["id"], stored["resolution"]["id"]);
    assert_eq!(restored["resolution"]["to"], 995_000_001);
    let mut replaced = resolution.clone();
    replaced["delete_all_type_resolutions"] = json!(true);
    let fresh = call(
        app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(replaced),
    )
    .await
    .json();
    assert_ne!(fresh["resolution"]["id"], stored["resolution"]["id"]);
    let mut backwards = resolution.clone();
    backwards["to"] = json!(1);
    let rejected = call(
        app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(backwards),
    )
    .await
    .json();
    assert_eq!(
        rejected["errors"]["to"],
        json!(["El tamaño de to debe ser de al menos 990000001."])
    );
    let note = call(
        app,
        "PUT",
        "/api/ubl2.1/config/resolution",
        token,
        Some(json!({"type_document_id": 4, "prefix": "NC", "from": "1", "to": "99"})),
    )
    .await
    .json();
    assert_eq!(note["resolution"]["type_environment_id"], 1);

    let listed = get(app, "/api/table/resolutions", token).await;
    assert_eq!(listed["resolutions"].as_array().map(Vec::len), Some(2));
    let filtered = get(
        app,
        &format!("/api/table/resolutions/{}/1", company.nit),
        token,
    )
    .await;
    assert_eq!(filtered["resolutions"][0]["type_document"]["code"], "01");
    let by_query = get(
        app,
        &format!("/api/table/resolutions/{}?type_document_id=4", company.nit),
        token,
    )
    .await;
    assert_eq!(by_query["resolutions"][0]["prefix"], "NC");
}

async fn software_environments_and_resolutions_are_configured_per_company_2(
    app: &axum::Router,
    token: Option<&str>,
) {
    let foreign = get(
        app,
        "/api/table/resolutions?identification_number=800197268",
        token,
    )
    .await;
    assert_eq!(foreign, json!({"resolutions": []}));
}

#[tokio::test]
async fn certificates_are_read_locally_and_never_echo_the_password() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let missing = call(&app, "PUT", "/api/ubl2.1/certificate-end-date", token, None).await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    let not_base64 = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        token,
        Some(json!({"certificate": "***", "password": dian_test_credentials::random_secret()})),
    )
    .await;
    assert_eq!(
        not_base64.json(),
        json!({"message": "The given data was invalid.", "errors": {"certificate": "The base64 encoding is not valid."}})
    );
    let wrong_password = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        token,
        Some(json!({"certificate": certificate(), "password": dian_test_credentials::random_secret()})),
    )
    .await;
    assert_eq!(wrong_password.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(wrong_password.json()["errors"]["password"].is_string());
    let stored = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        token,
        Some(json!({"certificate": certificate(), "password": certificate_password()})),
    )
    .await;
    assert_eq!(stored.status, StatusCode::OK, "{}", stored.text());
    let body = stored.json();
    assert_eq!(body["message"], "Certificado creado con éxito");
    assert_eq!(
        body["certificado"]["name"],
        format!("{}{}.p12", company.nit, company.dv)
    );
    assert_eq!(
        body["certificado"]["expiration_date"],
        "2031/12/31 18:59:59"
    );
    assert!(!stored.text().contains(certificate_password()));
    let end = call(&app, "PUT", "/api/ubl2.1/certificate-end-date", token, None).await;
    assert_eq!(end.text(), "31/12/2031");
    let listing = get(&app, "/api/ubl2.1/certificates-listing", token).await;
    assert_eq!(listing["success"], false);
    let openssl = get(&app, "/api/ubl2.1/check-openssl-config", token).await;
    assert_eq!(openssl["success"], true);
}

#[tokio::test]
async fn administrators_can_list_certificates_without_passwords() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let administrator = json!({"identification_number": company.nit, "dv": company.dv, "name": "ADMIN", "plan": "x", "email": format!("admin{}@x.co", company.nit)});
    assert_eq!(
        status(
            &app,
            "PUT",
            "/api/ubl2.1/administrator",
            Some(operator_key()),
            Some(administrator)
        )
        .await,
        StatusCode::OK
    );
    call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        token,
        Some(json!({"certificate": certificate(), "password": certificate_password()})),
    )
    .await;
    let all = call(&app, "GET", "/api/ubl2.1/certificates-listing", token, None).await;
    assert_eq!(all.json()["success"], true);
    assert!(!all.text().contains("\"password\""));
    let one = get(
        &app,
        &format!("/api/ubl2.1/certificates-listing/{}", company.nit),
        token,
    )
    .await;
    assert_eq!(one["certificates"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn logos_must_be_images_and_templates_must_exist() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let png = STANDARD.encode(b"\x89PNG\r\n\x1a\nrest-of-image");
    let stored = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/logo",
        token,
        Some(json!({"logo": png})),
    )
    .await
    .json();
    assert_eq!(
        stored,
        json!({"success": true, "message": "Logo almacenado con éxito"})
    );
    let html = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/logo",
        token,
        Some(json!({"logo": STANDARD.encode(b"<html>")})),
    )
    .await;
    assert_eq!(html.status, StatusCode::UNPROCESSABLE_ENTITY);
    let templates = get(&app, "/api/templates", token).await;
    assert_eq!(
        templates["templates"][0],
        json!({"id": "1", "name": "template1.blade.php", "image_url": "http://api.test/pdf/template1.png"})
    );
    let chosen = call(
        &app,
        "PUT",
        "/api/templates",
        token,
        Some(json!({"id": "3"})),
    )
    .await
    .json();
    assert_eq!(
        chosen,
        json!({"success": true, "message": "Plantilla actualizada correctamente."})
    );
    let unknown = call(
        &app,
        "PUT",
        "/api/templates",
        token,
        Some(json!({"id": "99"})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.json(), json!({"error": "La plantilla no existe."}));
}

#[tokio::test]
async fn companies_are_deleted_only_by_their_owner_or_the_operator() {
    let app = application(settings(NO_DIAN)).await;
    let owner = register(&app).await;
    let other = register(&app).await;
    let foreign = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/delete/company/{}/{}", other.nit, other.dv),
        Some(&owner.token),
        None,
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    let own = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/delete/company/{}/{}", owner.nit, owner.dv),
        Some(&owner.token),
        None,
    )
    .await
    .json();
    assert_eq!(
        own,
        json!({"message": "Empresa eliminada con exito.", "success": true})
    );
    assert_eq!(
        status(
            &app,
            "GET",
            "/api/ubl2.1/emailconfig",
            Some(&owner.token),
            None
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    let wrong_email = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/delete/{}/nobody@x.co", other.nit),
        Some(operator_key()),
        None,
    )
    .await;
    assert_eq!(wrong_email.status, StatusCode::OK);
    assert_eq!(
        status(
            &app,
            "GET",
            "/api/ubl2.1/emailconfig",
            Some(&other.token),
            None
        )
        .await,
        StatusCode::OK
    );
    let destroyed = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/delete/{}/{}", other.nit, other.email),
        Some(operator_key()),
        None,
    )
    .await;
    assert_eq!(destroyed.status, StatusCode::OK);
    assert_eq!(
        status(
            &app,
            "GET",
            "/api/ubl2.1/emailconfig",
            Some(&other.token),
            None
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn registrations_store_liabilities_plans_and_reissue_missing_tokens() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let nit = crate::support::nit();
    let dv = crate::support::check_digit(&nit);
    let email = format!("{nit}@liabilities.test");
    let mut body = company_body(&email);
    body["state"] = json!(true);
    body["type_liability_ids"] = json!([14, 7]);
    body["type_plan_id"] = json!(0);
    let created = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        created.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        created.text()
    );
    body["type_plan_id"] = json!(51);
    call(&app, "PUT", "/api/ubl2.1/plan", Some(operator_key()), Some(json!({"id": 51, "name": "Plan liabilities", "qty_docs_invoice": 1, "qty_docs_payroll": 1, "qty_docs_radian": 1, "qty_docs_ds": 1, "period": 1}))).await;
    let created = post(
        &app,
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        body.clone(),
    )
    .await;
    assert_eq!(
        created["company"]["type_liability_ids"],
        json!([14, 7]),
        "{created}"
    );
    let mut database =
        <sqlx::MySqlConnection as sqlx::Connection>::connect(&crate::support::database_url())
            .await
            .expect("test database");
    sqlx::query("UPDATE users SET api_token = NULL WHERE email = ?")
        .bind(&email)
        .execute(&mut database)
        .await
        .expect("token removed");
    let reissued = post(
        &app,
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        body,
    )
    .await;
    assert!(
        reissued["token"]
            .as_str()
            .is_some_and(|token| token.starts_with("dian_")),
        "{reissued}"
    );
}

#[tokio::test]
async fn simplified_regime_companies_default_to_their_tax() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let nit = nit();
    let dv = check_digit(&nit);
    let mut body = company_body(&format!("{nit}@regimen.test"));
    body["type_regime_id"] = json!(2);
    let path = format!("/api/ubl2.1/config/{nit}/{dv}");
    let created = post(&app, &path, Some(operator_key()), body.clone()).await;
    assert_eq!(created["company"]["tax_id"], 15, "{created}");
    let updated = post(&app, &path, Some(operator_key()), body).await;
    assert_eq!(updated["company"]["tax_id"], 15, "{updated}");
}

#[tokio::test]
async fn identifiers_sent_as_true_are_stored_as_one() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let nit = nit();
    let dv = check_digit(&nit);
    let mut body = company_body(&format!("{nit}@verdadero.test"));
    body["language_id"] = json!(true);
    let path = format!("/api/ubl2.1/config/{nit}/{dv}");
    let created = post(&app, &path, Some(operator_key()), body).await;
    assert_eq!(created["company"]["language_id"], 1, "{created}");
}

#[tokio::test]
async fn empty_passwords_are_missing_passwords() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let company = register(&app).await;
    let body = json!({"certificate": crate::support::certificate(), "password": String::new()});
    let reply = call(
        &app,
        "PUT",
        "/api/ubl2.1/config/certificate",
        Some(&company.token),
        Some(body),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
}
