use std::path::PathBuf;

use axum::http::StatusCode;
use dian_test_credentials::random_secret;
use serde_json::json;

use crate::support::{
    ACCEPTED, ADMIN_EMAIL, TEST_SET, admin_call, admin_password, admin_upload, application, call,
    configure, execute, fake_dian, invoice, legacy_password, register, scratch_directory, settings,
    sign_in, status,
};

const NO_DIAN: &str = "http://127.0.0.1:9/WcfDianCustomerServices.svc";
const REJECTED_ZIP: &str = "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\"><s:Body><GetStatusZipResponse xmlns=\"http://wcf.dian.colombia\"><GetStatusZipResult xmlns:b=\"http://schemas.datacontract.org/2004/07/DianResponse\"><b:DianResponse><b:ErrorMessage xmlns:c=\"http://schemas.microsoft.com/2003/10/Serialization/Arrays\"><c:string>Regla: FAD06</c:string></b:ErrorMessage><b:IsValid>false</b:IsValid><b:StatusCode>99</b:StatusCode><b:StatusDescription>Validación contiene errores en campos mandatorios.</b:StatusDescription><b:StatusMessage>Documento con errores</b:StatusMessage></b:DianResponse></GetStatusZipResult></GetStatusZipResponse></s:Body></s:Envelope>";

#[tokio::test]
async fn platform_administrators_read_clean_and_delete_log_files() {
    let storage = scratch_directory("logs");
    let mut configured = settings(NO_DIAN);
    configured.storage.clone_from(&storage);
    let app = application(configured).await;
    let admin = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    let empty = admin_call(&app, "GET", "/admin-api/logs", &admin, None)
        .await
        .json();
    assert_eq!(
        empty,
        json!({"files": [], "current_file": null, "logs": []})
    );
    let logs = storage.join("logs");
    std::fs::create_dir_all(&logs).expect("log folder");
    std::fs::write(
        logs.join("laravel-2026-12-10.log"),
        "[2026-12-10 08:00:00] local.INFO: arranque\n",
    )
    .expect("log");
    std::fs::write(
        logs.join("laravel-2026-12-11.log"),
        "[2026-12-11 12:42:39] local.ERROR: fallo\n#0 pila\n",
    )
    .expect("log");
    std::fs::write(logs.join("notas.txt"), "x").expect("other file");
    std::fs::File::create(logs.join("enorme.log"))
        .and_then(|file| file.set_len(52_428_801))
        .expect("sparse log");
    let book = admin_call(&app, "GET", "/admin-api/logs", &admin, None)
        .await
        .json();
    assert_eq!(
        book["files"],
        json!([
            "laravel-2026-12-11.log",
            "laravel-2026-12-10.log",
            "enorme.log"
        ])
    );
    assert_eq!(book["logs"][0]["level_class"], "danger");
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/logs?file=enorme.log", &admin, None)
            .await
            .json()["logs"],
        json!(null)
    );
    let older = admin_call(
        &app,
        "GET",
        "/admin-api/logs?file=laravel-2026-12-10.log",
        &admin,
        None,
    )
    .await
    .json();
    assert_eq!(
        (
            older["current_file"].clone(),
            older["logs"][0]["text"].clone()
        ),
        (json!("laravel-2026-12-10.log"), json!("arranque"))
    );
    let downloaded = admin_call(
        &app,
        "GET",
        "/admin-api/logs/laravel-2026-12-10.log/download",
        &admin,
        None,
    )
    .await;
    assert_eq!(
        downloaded.text(),
        "[2026-12-10 08:00:00] local.INFO: arranque\n"
    );
    platform_administrators_read_clean_and_delete_log_files_1(&app, &admin, &logs).await;
}

async fn platform_administrators_read_clean_and_delete_log_files_1(
    app: &axum::Router,
    admin: &str,
    logs: &std::path::Path,
) {
    assert_eq!(
        admin_call(
            app,
            "POST",
            "/admin-api/logs/laravel-2026-12-11.log/clean",
            admin,
            None
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        std::fs::read(logs.join("laravel-2026-12-11.log"))
            .expect("cleaned")
            .len(),
        0
    );
    assert_eq!(
        admin_call(app, "DELETE", "/admin-api/logs/enorme.log", admin, None)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert!(!logs.join("enorme.log").exists());
    assert_eq!(
        admin_call(app, "DELETE", "/admin-api/logs/notas.txt", admin, None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let company = register(app).await;
    let owner = sign_in(app, &company.email, &company.password).await;
    assert_eq!(
        admin_call(app, "GET", "/admin-api/logs", &owner, None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn rut_documents_are_read_with_the_configured_pdftotext() {
    let app = application(settings(NO_DIAN)).await;
    let admin = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    let missing = admin_upload(&app, "/admin-api/companies/rut", &admin, "", b"").await;
    assert_eq!(
        (missing.status, missing.json()["message"].clone()),
        (StatusCode::BAD_REQUEST, json!("No se envió el archivo RUT"))
    );
    let text = admin_upload(&app, "/admin-api/companies/rut", &admin, "rut.txt", b"x").await;
    assert_eq!(text.json()["message"], "El archivo debe ser un PDF válido.");
    let read = admin_upload(
        &app,
        "/admin-api/companies/rut",
        &admin,
        "RUT.PDF",
        b"%PDF-1.4",
    )
    .await
    .json();
    assert_eq!(
        (read["success"].clone(), read["fields"]["nit"].clone()),
        (json!(true), json!("900123456"))
    );
    let mut unconfigured = settings(NO_DIAN);
    unconfigured.pdftotext = None;
    let bare = application(unconfigured).await;
    let admin = sign_in(&bare, ADMIN_EMAIL, admin_password()).await;
    let reply = admin_upload(
        &bare,
        "/admin-api/companies/rut",
        &admin,
        "rut.pdf",
        b"%PDF",
    )
    .await
    .json();
    assert_eq!(
        reply["message"],
        "Poppler (pdftotext) no está configurado. Añade la ruta en .env como PDFTOTEXT_PATH="
    );
    let mut silent = settings(NO_DIAN);
    silent.pdftotext = Some(PathBuf::from("/usr/bin/true"));
    let quiet = application(silent).await;
    let admin = sign_in(&quiet, ADMIN_EMAIL, admin_password()).await;
    let reply = admin_upload(
        &quiet,
        "/admin-api/companies/rut",
        &admin,
        "rut.pdf",
        b"%PDF",
    )
    .await
    .json();
    assert_eq!(
        reply["message"],
        "No se pudo extraer el texto del PDF. Verifique que el RUT no sea un documento escaneado."
    );
}

async fn step(
    app: &axum::Router,
    cookie: &str,
    nit: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    admin_call(
        app,
        "POST",
        &format!("/admin-api/companies/{nit}/production/process"),
        cookie,
        Some(body),
    )
    .await
    .json()
}

#[tokio::test]
async fn the_enablement_process_sends_checks_and_promotes() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let nit = &company.nit;
    assert_eq!(
        step(&app, &owner, nit, json!({"step": 1, "test_set_id": " "})).await["error"],
        "Debe ingresar el TestSetId entregado por la DIAN."
    );
    let community = step(&app, &owner, nit, json!({"step": 1, "type": "payroll"})).await;
    assert_eq!(
        community["error"],
        "Nomina y Documentos equivalentes no estan disponibles en la version Community."
    );
    dian.answer("SendTestSetAsync", 200, TEST_SET);
    let sent = step(
        &app,
        &owner,
        nit,
        json!({"step": "1", "test_set_id": "abc-123", "type": "invoice"}),
    )
    .await;
    assert_eq!(
        sent,
        json!({"success": true, "zipkey": "358f9538-1f80-4ed5-a3f6-aaa1ef36bebd"})
    );
    dian.answer("SendTestSetAsync", 503, "<html>caido</html>");
    assert!(
        step(
            &app,
            &owner,
            nit,
            json!({"step": 1, "test_set_id": "abc-123"})
        )
        .await["error"]
            .is_string()
    );
    assert_eq!(
        step(&app, &owner, nit, json!({"step": 2})).await["error"],
        "No se recibió ZipKey."
    );
    dian.answer("GetStatusZip", 200, REJECTED_ZIP);
    let rejected = step(&app, &owner, nit, json!({"step": 2, "zipkey": "358f"})).await;
    assert_eq!(
        rejected["error"],
        "Validación contiene errores en campos mandatorios.<br>Documento con errores<br>Regla: FAD06"
    );
    let promoted = step(&app, &owner, nit, json!({"step": 3, "type": "invoice"})).await;
    assert_eq!(promoted["success"], true);
    let profile = admin_call(
        &app,
        "GET",
        &format!("/admin-api/companies/{nit}"),
        &owner,
        None,
    )
    .await
    .json();
    assert_eq!(profile["environments"]["invoice"]["environment_id"], 1);
    assert_eq!(
        step(&app, &owner, nit, json!({"step": 3, "type": "otro"})).await["error"],
        "Tipo de documento no válido para el cambio de ambiente."
    );
    assert_eq!(
        step(&app, &owner, nit, json!({"step": 7})).await["error"],
        "Petición inválida."
    );
}

#[tokio::test]
async fn software_environments_and_numbering_ranges_are_managed_per_family() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    let base = format!("/admin-api/companies/{}", company.nit);
    let ranges = admin_call(
        &app,
        "POST",
        &format!("{base}/production/numbering-ranges"),
        &owner,
        Some(json!({"type": "invoice"})),
    )
    .await;
    assert_eq!(ranges.status, StatusCode::OK);
    assert!(ranges.json()["message"].is_string());
    configure(&app, &company).await;
    let software = json!({"id": "a3b1c2d4-0000-4000-8000-000000000002", "pin": "54321"});
    for family in ["invoice", "support"] {
        let stored = admin_call(
            &app,
            "PUT",
            &format!("{base}/software/{family}"),
            &owner,
            Some(software.clone()),
        )
        .await;
        assert_eq!(stored.status, StatusCode::OK, "{}", stored.text());
    }
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            &format!("{base}/software/payroll"),
            &owner,
            Some(software)
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let invalid = admin_call(
        &app,
        "PUT",
        &format!("{base}/software/invoice"),
        &owner,
        Some(json!({"pin": "1"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    for family in ["invoice", "support", "event"] {
        let changed = admin_call(
            &app,
            "PUT",
            &format!("{base}/environments/{family}"),
            &owner,
            Some(json!({"environment_id": 2})),
        )
        .await;
        assert_eq!(changed.status, StatusCode::OK, "{family}");
    }
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            &format!("{base}/environments/otro"),
            &owner,
            Some(json!({"environment_id": 2}))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    dian.answer(
        "GetNumberingRange",
        200,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/get-numbering-range.xml"
        )),
    );
    software_environments_and_numbering_ranges_are_managed_per_family_1(&app, &dian, &base, &owner)
        .await;
}

async fn software_environments_and_numbering_ranges_are_managed_per_family_1(
    app: &axum::Router,
    dian: &crate::support::fake_dian::Dian,
    base: &str,
    owner: &str,
) {
    for family in ["invoice", "support"] {
        let answer = admin_call(
            app,
            "POST",
            &format!("{base}/production/numbering-ranges"),
            owner,
            Some(json!({"type": family})),
        )
        .await
        .json();
        assert!(answer["ResponseDian"]["Envelope"].is_object(), "{answer}");
    }
    dian.answer("GetNumberingRange", 503, "<html>caido</html>");
    let failed = admin_call(
        app,
        "POST",
        &format!("{base}/production/numbering-ranges"),
        owner,
        Some(json!({"type": "invoice"})),
    )
    .await;
    assert!(
        failed.json().get("ResponseDian").is_none(),
        "{}",
        failed.text()
    );
}

#[tokio::test]
async fn received_documents_are_listed_for_their_buyer() {
    let app = application(settings(NO_DIAN)).await;
    let company = register(&app).await;
    let owner = sign_in(&app, &company.email, &company.password).await;
    execute(
        "INSERT INTO received_documents (identification_number, dv, name_seller, state_document_id, type_document_id, customer, prefix, number, cufe, \
         date_issue, sale, subtotal, total, total_discount, total_tax, ambient_id, xml, pdf) VALUES (900765432, '6', 'PROVEEDOR DEMO', 1, 1, ?, 'FEPV', \
         'FEPV1234', 'cufe-recibido', '2026-12-10 09:30:00', 119000, 100000, 119000, 0, 19000, 2, 'attached.xml', 'document.pdf')",
        &[&company.nit],
    )
    .await;
    let base = format!("/admin-api/companies/{}/received-documents", company.nit);
    for (query, total) in [
        ("", 1),
        ("?search_field=name&search=DEMO", 1),
        ("?search_field=nit&search=900765432", 1),
        ("?search_field=prefix&search=NO", 0),
        (
            "?search_field=date&search=2026-12-01&search_to=2026-12-31",
            1,
        ),
    ] {
        assert_eq!(
            admin_call(&app, "GET", &format!("{base}{query}"), &owner, None)
                .await
                .json()["total"],
            total,
            "{query}"
        );
    }
    let listed = admin_call(&app, "GET", &base, &owner, None).await.json();
    assert_eq!(
        (
            listed["data"][0]["total"].clone(),
            listed["data"][0]["type_document_name"].clone()
        ),
        (json!("119000.00"), json!("Factura de Venta Nacional"))
    );
}

#[tokio::test]
async fn events_accept_the_sessions_of_the_ui() {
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
        Some(invoice(990_000_401)),
    )
    .await;
    let nit = &company.nit;
    let form = |event: &str, number: &str| json!({"company_idnumber": nit, "customer_idnumber": "900765432", "prefix": "SETP", "docnumber": number, "eventcode": event});
    assert_eq!(
        status(
            &app,
            "POST",
            "/api/accept-reject-document",
            None,
            Some(form("5", "990000401"))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        admin_call(
            &app,
            "POST",
            "/api/accept-reject-document",
            "",
            Some(form("5", "990000401"))
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    let stranger = register(&app).await;
    let outsider = sign_in(&app, &stranger.email, &stranger.password).await;
    assert_eq!(
        admin_call(
            &app,
            "POST",
            "/api/accept-reject-document",
            &outsider,
            Some(form("5", "990000401"))
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    let owner = sign_in(&app, &company.email, &company.password).await;
    dian.answer(
        "SendEventUpdateStatus",
        200,
        crate::support::answer_as("SendEventUpdateStatus", true),
    );
    let accepted = admin_call(
        &app,
        "POST",
        "/api/accept-reject-document",
        &owner,
        Some(form("5", "990000401")),
    )
    .await;
    assert_eq!(accepted.json()["success"], true, "{}", accepted.text());
    execute(
        "UPDATE companies SET allow_seller_login = 1, password = ? WHERE identification_number = ?",
        &[&legacy_password().hash, nit],
    )
    .await;
    events_accept_the_sessions_of_the_ui_1(&app, nit).await;
}

async fn events_accept_the_sessions_of_the_ui_1(app: &axum::Router, nit: &str) {
    let form = |event: &str, number: &str| json!({"company_idnumber": nit, "customer_idnumber": "900765432", "prefix": "SETP", "docnumber": number, "eventcode": event});
    let seller = admin_call(
        app,
        "POST",
        &format!("/admin-api/portals/sellers/{nit}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    let seller = seller.headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned();
    assert_eq!(
        admin_call(
            app,
            "POST",
            "/api/accept-reject-document",
            &seller,
            Some(form("5", "1"))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    events_accept_the_sessions_of_the_ui_1_sessions(app, nit).await;
}

async fn events_accept_the_sessions_of_the_ui_1_sessions(app: &axum::Router, nit: &str) {
    let form = |event: &str, number: &str| json!({"company_idnumber": nit, "customer_idnumber": "900765432", "prefix": "SETP", "docnumber": number, "eventcode": event});
    let admin = sign_in(app, ADMIN_EMAIL, admin_password()).await;
    let owner_password = random_secret();
    let password = json!({"password": owner_password, "password_confirmation": owner_password});
    admin_call(
        app,
        "PUT",
        "/admin-api/portals/owner/password",
        &admin,
        Some(password),
    )
    .await;
    let opened = admin_call(
        app,
        "POST",
        "/admin-api/portals/owner/session",
        "",
        Some(json!({"password": owner_password})),
    )
    .await;
    let owner_portal = opened.headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned();
    assert_eq!(
        admin_call(
            app,
            "POST",
            "/api/accept-reject-document",
            &owner_portal,
            Some(form("5", "1"))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    execute(
        "INSERT INTO customers (identification_number, name, password) VALUES (?, 'PROPIO', ?)",
        &[nit, &legacy_password().hash],
    )
    .await;
    let buyer = admin_call(
        app,
        "POST",
        &format!("/admin-api/portals/customers/{nit}/{nit}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    let buyer = buyer.headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned();
    let as_buyer = json!({"company_idnumber": "900765432", "customer_idnumber": nit, "prefix": "FEPV", "docnumber": "1", "eventcode": "1"});
    assert_eq!(
        admin_call(
            app,
            "POST",
            "/api/accept-reject-document",
            &buyer,
            Some(as_buyer)
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}
