use axum::http::StatusCode;
use dian_test_credentials::random_secret;
use serde_json::{Value, json};

use crate::support::{
    ACCEPTED, ADMIN_EMAIL, REJECTED, admin_call, admin_password, application, call, configure,
    database_url, fake_dian, invoice, register, settings, sign_in, status, status_answer,
};

const NO_DIAN: &str = "http://127.0.0.1:9/WcfDianCustomerServices.svc";

async fn stored_password(email: &str) -> String {
    let mut database = <sqlx::MySqlConnection as sqlx::Connection>::connect(&database_url())
        .await
        .expect("test database");
    sqlx::query_scalar("SELECT password FROM users WHERE email = ?")
        .bind(email)
        .fetch_one(&mut database)
        .await
        .expect("password")
}

#[tokio::test]
async fn administrators_sign_in_with_laravel_passwords_and_sessions_are_enforced() {
    let app = application(settings(NO_DIAN)).await;
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/session", "", None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&app, "POST", "/admin-api/session", None, Some(json!({}))).await,
        StatusCode::FORBIDDEN
    );
    let wrong = admin_call(
        &app,
        "POST",
        "/admin-api/session",
        "",
        Some(json!({"email": ADMIN_EMAIL, "password": random_secret()})),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(wrong.json()["errors"]["email"].is_array());
    let unknown = admin_call(
        &app,
        "POST",
        "/admin-api/session",
        "",
        Some(json!({"email": "nadie@dian.test", "password": random_secret()})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    let cookie = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    assert!(stored_password(ADMIN_EMAIL).await.starts_with("$argon2id$"));
    let remembered = admin_call(
        &app,
        "POST",
        "/admin-api/session",
        "",
        Some(json!({"email": ADMIN_EMAIL, "password": admin_password(), "remember": true})),
    )
    .await;
    assert!(
        remembered.headers["set-cookie"]
            .to_str()
            .expect("cookie")
            .contains("Max-Age=")
    );
    let me = admin_call(&app, "GET", "/admin-api/session", &cookie, None)
        .await
        .json();
    assert_eq!(me["user"]["is_platform_admin"], true);
    let forged = admin_call(
        &app,
        "GET",
        "/admin-api/session",
        "dian_admin=1.9999999999.00",
        None,
    )
    .await;
    assert_eq!(forged.status, StatusCode::UNAUTHORIZED);
    let closed = admin_call(&app, "DELETE", "/admin-api/session", &cookie, None).await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT);
    assert!(
        closed.headers["set-cookie"]
            .to_str()
            .expect("cookie")
            .contains("Max-Age=0")
    );
}

#[tokio::test]
async fn companies_are_listed_profiled_and_updated_by_their_administrators() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let admin = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    let listed = admin_call(&app, "GET", "/admin-api/companies", &admin, None)
        .await
        .json();
    assert_eq!(listed["can_create_companies"], true);
    let entry = listed["companies"]
        .as_array()
        .expect("companies")
        .iter()
        .find(|entry| entry["identification_number"] == company.nit)
        .cloned()
        .expect("listed company");
    assert_eq!(entry["user"]["api_token"], company.token);
    assert!(entry["certificate"]["name"].is_string());
    let records = admin_call(&app, "GET", "/admin-api/companies/records", &admin, None)
        .await
        .json();
    assert!(
        records["data"]
            .as_array()
            .expect("records")
            .iter()
            .any(|record| record["token"] == company.token)
    );
    let profile = admin_call(
        &app,
        "GET",
        &format!("/admin-api/companies/{}", company.nit),
        &admin,
        None,
    )
    .await
    .json();
    assert_eq!(
        profile["environments"]["invoice"]["software"]["identifier"],
        "a3b1c2d4-0000-4000-8000-000000000001"
    );
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/companies/1", &admin, None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let owner = sign_in(&app, &company.email, &company.password).await;
    let own = admin_call(&app, "GET", "/admin-api/companies", &owner, None)
        .await
        .json();
    assert_eq!(
        (
            own["can_create_companies"].clone(),
            own["companies"].as_array().map(Vec::len)
        ),
        (json!(false), Some(1))
    );
    let stranger = register(&app).await;
    assert_eq!(
        admin_call(
            &app,
            "GET",
            &format!("/admin-api/companies/{}", stranger.nit),
            &owner,
            None
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    let id = entry["id"].as_u64().expect("company id");
    let changes = json!({"identification_number": company.nit, "dv": company.dv.to_string(), "type_document_identification_id": "6", "type_regime_id": "1",
        "type_liability_id": "14", "municipality_id": "820", "merchant_registration": "0000000-00", "phone": "3001234567", "address": "CALLE 9"});
    let updated = admin_call(
        &app,
        "PUT",
        &format!("/admin-api/companies/{id}"),
        &owner,
        Some(changes),
    )
    .await
    .json();
    assert_eq!(updated["message"], "Empresa actualizada exitosamente");
    companies_are_listed_profiled_and_updated_by_their_administrators_1(&app, &owner, id).await;
}

async fn companies_are_listed_profiled_and_updated_by_their_administrators_1(
    app: &axum::Router,
    owner: &str,
    id: u64,
) {
    let invalid = admin_call(
        app,
        "PUT",
        &format!("/admin-api/companies/{id}"),
        owner,
        Some(json!({})),
    )
    .await;
    assert_eq!(invalid.json()["message"], "The given data was invalid.");
    let catalogs = admin_call(
        app,
        "GET",
        "/admin-api/catalogs?names=type_document_identifications,type_organizations,type_regimes,type_liabilities,type_documents,departments,municipalities,otro",
        owner,
        None,
    )
    .await
    .json();
    assert_eq!(catalogs.as_object().map(serde_json::Map::len), Some(7));
    assert!(
        admin_call(app, "GET", "/admin-api/taxes", owner, None)
            .await
            .json()
            .as_array()
            .is_some_and(|taxes| !taxes.is_empty())
    );
}

#[tokio::test]
async fn mail_settings_keep_the_stored_password_once_configured() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let listed = admin_call(&app, "GET", "/admin-api/companies", &owner, None)
        .await
        .json();
    let path = format!(
        "/admin-api/companies/{}/mail-settings",
        listed["companies"][0]["id"]
    );
    assert_eq!(
        admin_call(&app, "GET", &path, &owner, None).await.json()["settings"]["has_custom_config"],
        false
    );
    let mut settings_body = json!({"mail_host": "smtp.empresa.test", "mail_port": 587, "mail_username": "u", "mail_encryption": "tls",
        "mail_from_address": "facturas@empresa.test", "mail_from_name": "Empresa"});
    assert_eq!(
        admin_call(&app, "PUT", &path, &owner, Some(settings_body.clone()))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    settings_body["mail_password"] = json!(random_secret());
    assert_eq!(
        admin_call(&app, "PUT", &path, &owner, Some(settings_body.clone()))
            .await
            .status,
        StatusCode::OK
    );
    let stored = admin_call(&app, "GET", &path, &owner, None).await.json();
    assert_eq!(
        (
            stored["settings"]["has_custom_config"].clone(),
            stored["settings"]["mail_port"].clone()
        ),
        (json!(true), json!(587))
    );
    settings_body
        .as_object_mut()
        .expect("body")
        .remove("mail_password");
    assert_eq!(
        admin_call(&app, "PUT", &path, &owner, Some(settings_body))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn resolutions_are_managed_from_the_administration() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let base = format!("/admin-api/companies/{}/resolutions", company.nit);
    let invoices = admin_call(
        &app,
        "GET",
        &format!("{base}?type_document_ids=1"),
        &owner,
        None,
    )
    .await
    .json();
    assert_eq!(invoices["total"], 1);
    assert_eq!(invoices["data"][0]["type_document"]["code"], "01");
    let complete = json!({"type_document_id": "1", "prefix": "NEW", "resolution": "187", "resolution_date": "2026-01-01", "technical_key": "k", "from": "1", "to": "9",
        "date_from": "2026-01-01", "date_to": "2027-01-01"});
    assert_eq!(
        admin_call(&app, "POST", &base, &owner, Some(complete.clone()))
            .await
            .status,
        StatusCode::CREATED
    );
    let simplified = json!({"type_document_id": "4", "prefix": "NCX", "from": "1", "to": "9"});
    assert_eq!(
        admin_call(&app, "POST", &base, &owner, Some(simplified))
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(
        admin_call(
            &app,
            "POST",
            &base,
            &owner,
            Some(json!({"type_document_id": "1"}))
        )
        .await
        .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let all = admin_call(&app, "GET", &format!("{base}?page=1"), &owner, None)
        .await
        .json();
    let created = all["data"]
        .as_array()
        .expect("data")
        .iter()
        .find(|row| row["prefix"] == "NEW")
        .and_then(|row| row["id"].as_u64())
        .expect("created resolution");
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            &format!("{base}/{created}"),
            &owner,
            Some(complete.clone())
        )
        .await
        .json()["success"],
        true
    );
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            &format!("{base}/999999"),
            &owner,
            Some(complete)
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    resolutions_are_managed_from_the_administration_1(&app, &base, &owner, created).await;
}

async fn resolutions_are_managed_from_the_administration_1(
    app: &axum::Router,
    base: &str,
    owner: &str,
    created: u64,
) {
    let mut database = <sqlx::MySqlConnection as sqlx::Connection>::connect(&database_url())
        .await
        .expect("test database");
    sqlx::query("UPDATE resolutions SET type_environment_id = NULL WHERE id = ?")
        .bind(created)
        .execute(&mut database)
        .await
        .expect("cleared environment");
    assert_eq!(
        admin_call(
            app,
            "PATCH",
            &format!("{base}/{created}/environment"),
            owner,
            None
        )
        .await
        .json()["success"],
        true
    );
    assert_eq!(
        admin_call(
            app,
            "PATCH",
            &format!("{base}/{created}/environment"),
            owner,
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

async fn issued(app: &axum::Router, owner: &str, nit: &str, query: &str) -> Value {
    admin_call(
        app,
        "GET",
        &format!("/admin-api/companies/{nit}/documents?{query}"),
        owner,
        None,
    )
    .await
    .json()
}

#[tokio::test]
async fn issued_documents_are_searched_checked_and_downloaded() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        Some(&company.token),
        Some(invoice(990_000_201)),
    )
    .await;
    dian.answer("SendBillSync", 200, REJECTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        Some(&company.token),
        Some(invoice(990_000_202)),
    )
    .await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let nit = &company.nit;
    let listed = issued(&app, &owner, nit, "scope=invoice").await;
    assert_eq!(listed["total"], 2);
    assert_eq!(
        listed["data"][0]["type_document"]["name"],
        "Factura de Venta Nacional"
    );
    assert_eq!(listed["data"][0]["client"]["name"], "CLIENTE DEMO S.A.S.");
    let today = (chrono::Utc::now() - chrono::TimeDelta::hours(5)).format("%Y-%m-%d");
    for (query, total) in [
        ("search_field=number&search=990000201", 1),
        ("search_field=prefix&search=SETP", 2),
        ("search_field=client&search=DEMO", 2),
        (&format!("search_field=date&search={today}") as &str, 2),
        ("search_field=type&search=1", 2),
        ("search_field=state&search=si", 1),
        ("search_field=state&search=no", 1),
        ("search_field=ambient&search=hab", 2),
        ("search_field=ambient&search=prod", 0),
        ("scope=support", 0),
    ] {
        assert_eq!(
            issued(&app, &owner, nit, query).await["total"],
            total,
            "{query}"
        );
    }
    assert_eq!(issued(&app, &owner, nit, "page=2").await["data"], json!([]));
    let pending = listed["data"][0]["id"].as_u64().expect("pending document");
    assert_eq!(
        admin_call(
            &app,
            "POST",
            &format!("/admin-api/documents/{pending}/state"),
            &owner,
            None
        )
        .await
        .json(),
        json!({"success": true})
    );
    assert_eq!(
        admin_call(
            &app,
            "POST",
            "/admin-api/documents/999999/state",
            &owner,
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    dian.answer(
        "GetStatus",
        200,
        status_answer(
            "La Factura electrónica SETP-990000201, ha sido autorizada.",
            "x",
            "fv",
        ),
    );
    issued_documents_are_searched_checked_and_downloaded_1(&app, nit, &owner).await;
}

async fn issued_documents_are_searched_checked_and_downloaded_1(
    app: &axum::Router,
    nit: &str,
    owner: &str,
) {
    let status = admin_call(
        app,
        "GET",
        &format!("/admin-api/companies/{nit}/documents/x/xml"),
        owner,
        None,
    )
    .await
    .json();
    assert!(status["Envelope"].is_object());
    let records = admin_call(app, "GET", "/admin-api/documents/records", owner, None)
        .await
        .json();
    assert_eq!(records["data"][0]["currency"], "COP");
    let xml = admin_call(
        app,
        "GET",
        "/admin-api/documents/download/xml/FES-SETP990000201.xml",
        owner,
        None,
    )
    .await;
    assert_eq!(xml.status, StatusCode::OK);
    assert_eq!(
        admin_call(
            app,
            "GET",
            "/admin-api/documents/download/pdf/FES-SETP990000201.xml",
            owner,
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn document_status_queries_relay_dian_refusals() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let path = format!("/admin-api/companies/{}/documents/x/xml", company.nit);
    let unconfigured = admin_call(&app, "GET", &path, &owner, None).await.json();
    assert_eq!(unconfigured["success"], false, "{unconfigured}");
    configure(&app, &company).await;
    dian.answer("GetStatus", 503, "<html>caido</html>");
    let unavailable = admin_call(&app, "GET", &path, &owner, None).await.json();
    assert_eq!(unavailable["success"], false, "{unavailable}");
}

#[tokio::test]
async fn sessions_show_imported_tokens_and_end_with_their_user() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let legacy = random_secret();
    crate::support::execute(
        "UPDATE users SET api_token = ? WHERE email = ?",
        &[&legacy, &company.email],
    )
    .await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let me = admin_call(&app, "GET", "/admin-api/session", &owner, None)
        .await
        .json();
    assert_eq!(me["user"]["api_token"], legacy);
    let deleted = format!("/api/ubl2.1/delete/company/{}/{}", company.nit, company.dv);
    assert_eq!(
        call(&app, "POST", &deleted, Some(&legacy), None)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/session", &owner, None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn platform_administrators_register_companies_from_the_wizard() {
    let app = application(settings(NO_DIAN)).await;
    let admin = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    let nit = crate::support::nit();
    let path = format!(
        "/api/ubl2.1/config/{nit}/{}",
        crate::support::check_digit(&nit)
    );
    let body = crate::support::company_body(&format!("{nit}@asistente.test"));
    let created = admin_call(&app, "POST", &path, &admin, Some(body.clone())).await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text());
    assert!(
        created.json()["token"]
            .as_str()
            .is_some_and(|token| token.starts_with("dian_"))
    );
    let company = register(&app).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    assert_eq!(
        admin_call(&app, "POST", &path, &owner, Some(body.clone()))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        admin_call(&app, "POST", &path, "", Some(body)).await.status,
        StatusCode::UNAUTHORIZED
    );
}
