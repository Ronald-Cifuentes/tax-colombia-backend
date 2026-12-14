use axum::http::StatusCode;
use dian_test_credentials::random_secret;
use serde_json::json;
use sha2::Digest;

use crate::support::{
    ACCEPTED, ADMIN_EMAIL, admin_call, admin_password, admin_upload, application,
    attached_document, call, configure, execute, fake_dian, invoice, legacy_password, register,
    settings, sign_in,
};

fn session_cookie(reply: &crate::support::Reply) -> String {
    reply.headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned()
}

fn pending(token: &str) -> String {
    let digest = crate::support::hex(&sha2::Sha256::digest(token.as_bytes()));
    format!("{digest}|{}", legacy_password().hash)
}

#[tokio::test]
async fn the_owner_portal_is_guarded_by_a_hashed_password() {
    let storage = crate::support::scratch_directory("owner");
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.storage.clone_from(&storage);
    let app = application(configured).await;
    let (password, inherited) = (random_secret(), random_secret());
    let change = json!({"password": password, "password_confirmation": password});
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            "/admin-api/portals/owner/password",
            "",
            Some(change.clone())
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/portals/owner/documents", "", None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let missing = admin_call(
        &app,
        "POST",
        "/admin-api/portals/owner/session",
        "",
        Some(json!({"password": password})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    std::fs::write(storage.join("filepassowner.api"), &inherited).expect("legacy owner password");
    let legacy = admin_call(
        &app,
        "POST",
        "/admin-api/portals/owner/session",
        "",
        Some(json!({"password": inherited})),
    )
    .await;
    assert_eq!(legacy.status, StatusCode::NO_CONTENT);
    assert!(
        std::fs::read_to_string(storage.join("filepassowner.api"))
            .expect("rehashed")
            .starts_with("$argon2id$")
    );
    let owner = session_cookie(&legacy);
    let admin = sign_in(&app, ADMIN_EMAIL, admin_password()).await;
    let mismatch = admin_call(
        &app,
        "PUT",
        "/admin-api/portals/owner/password",
        &admin,
        Some(json!({"password": password, "password_confirmation": random_secret()})),
    )
    .await;
    assert!(mismatch.json()["errors"]["password_confirmation"].is_array());
    let changed = admin_call(
        &app,
        "PUT",
        "/admin-api/portals/owner/password",
        &owner,
        Some(change),
    )
    .await
    .json();
    assert_eq!(
        changed,
        json!({"title": "Actualizacion de password", "message": "El password ha sido actualizado satisfactoriamente."})
    );
    let wrong = admin_call(
        &app,
        "POST",
        "/admin-api/portals/owner/session",
        "",
        Some(json!({"password": inherited})),
    )
    .await;
    assert!(wrong.json()["errors"]["password"].is_array());
    let short = admin_call(
        &app,
        "POST",
        "/admin-api/portals/owner/session",
        "",
        Some(json!({"password": &password[..1]})),
    )
    .await;
    assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);
    let listed = admin_call(
        &app,
        "GET",
        "/admin-api/portals/owner/documents?search_field=9&search_value=SETP",
        &owner,
        None,
    )
    .await
    .json();
    assert!(listed["data"].is_array());
}

#[tokio::test]
async fn sellers_sign_in_list_their_documents_and_receive_purchases() {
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
        Some(invoice(990_000_301)),
    )
    .await;
    let nit = &company.nit;
    let base = format!("/admin-api/portals/sellers/{nit}");
    assert_eq!(
        admin_call(&app, "GET", &base, "", None).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        admin_call(&app, "GET", "/admin-api/portals/sellers/1", "", None)
            .await
            .json()["title"],
        "Error en el ingreso para empresas"
    );
    execute(
        "UPDATE companies SET allow_seller_login = 1 WHERE identification_number = ?",
        &[nit],
    )
    .await;
    let unset = admin_call(
        &app,
        "POST",
        &format!("{base}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    assert_eq!(unset.status, StatusCode::UNPROCESSABLE_ENTITY);
    execute(
        "UPDATE companies SET allow_seller_login = 1, password = ? WHERE identification_number = ?",
        &[&legacy_password().hash, nit],
    )
    .await;
    assert_eq!(
        admin_call(&app, "GET", &base, "", None).await.status,
        StatusCode::NO_CONTENT
    );
    let wrong = admin_call(
        &app,
        "POST",
        &format!("{base}/session"),
        "",
        Some(json!({"password": random_secret()})),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    let opened = admin_call(
        &app,
        "POST",
        &format!("{base}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    assert_eq!(opened.status, StatusCode::NO_CONTENT);
    let seller = session_cookie(&opened);
    assert_eq!(
        admin_call(&app, "GET", &format!("{base}/documents"), "", None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let documents = admin_call(
        &app,
        "GET",
        &format!("{base}/documents?search_field=1&search_value=301"),
        &seller,
        None,
    )
    .await
    .json();
    assert_eq!(documents["total"], 1);
    assert_eq!(
        documents["data"][0]["type_document_name"],
        "Factura de Venta Nacional"
    );
    let attached = attached_document(nit);
    let token = random_secret();
    sellers_sign_in_list_their_documents_and_receive_purchases_1(
        &app, nit, &base, &seller, &attached,
    )
    .await;
    sellers_sign_in_list_their_documents_and_receive_purchases_2(
        &app, &company, nit, &base, &seller, &token,
    )
    .await;
    sellers_sign_in_list_their_documents_and_receive_purchases_3(&app, &base, &token).await;
}

async fn sellers_sign_in_list_their_documents_and_receive_purchases_1(
    app: &axum::Router,
    nit: &str,
    base: &str,
    seller: &str,
    attached: &str,
) {
    for (file, bytes, expected) in [
        (
            "factura.pdf",
            b"%PDF".to_vec(),
            "El archivo factura.pdf no corresponde a ningun registro de la base de datos",
        ),
        (
            "roto.xml",
            b"<".to_vec(),
            "El archivo roto.xml no se pudo cargar, revise los problemas asociados",
        ),
        (
            "otro.xml",
            b"<Invoice/>".to_vec(),
            "El archivo otro.xml no es un AttachedDocument XML",
        ),
        (
            "sin.xml",
            b"<AttachedDocument/>".to_vec(),
            "El archivo sin.xml no se encontro el ApplicationResponse dentro del AttachedDocument XML",
        ),
        (
            "vacio.xml",
            b"<AttachedDocument><ApplicationResponse/></AttachedDocument>".to_vec(),
            "El archivo vacio.xml no corresponde al AttachedDocument XML de un documento Invoice",
        ),
        (
            "ajeno.xml",
            attached_document("1").into_bytes(),
            &format!(
                "El archivo ajeno.xml no corresponde un AttachedDocument XML del adquiriente {nit}"
            ),
        ),
        (
            "compra.xml",
            attached.as_bytes().to_vec(),
            "El archivo compra.xml fue cargado satisfactoriamente...",
        ),
        (
            "compra.xml",
            attached.as_bytes().to_vec(),
            "El archivo compra.xml ya existe en la base de datos...",
        ),
        (
            "compra.pdf",
            b"%PDF".to_vec(),
            "El archivo compra.pdf fue cargado exitosamente",
        ),
        (
            "..",
            b"x".to_vec(),
            "El archivo .. no se pudo cargar, revise los problemas asociados",
        ),
    ] {
        let reply = admin_upload(
            app,
            &format!("{base}/received-documents"),
            seller,
            file,
            &bytes,
        )
        .await
        .json();
        assert_eq!(reply["message"], expected, "{file}");
    }
    let received = admin_call(
        app,
        "GET",
        &format!("{base}/received-documents?search_field=2&search_value=900765432"),
        seller,
        None,
    )
    .await
    .json();
    assert_eq!(
        (
            received["total"].clone(),
            received["data"][0]["pdf"].clone()
        ),
        (json!(1), json!("compra.pdf"))
    );
}

async fn sellers_sign_in_list_their_documents_and_receive_purchases_2(
    app: &axum::Router,
    company: &crate::support::Company,
    nit: &str,
    base: &str,
    seller: &str,
    token: &str,
) {
    let flagged = admin_call(
        app,
        "GET",
        &format!("{base}/received-documents?search_field=4"),
        seller,
        None,
    )
    .await
    .json();
    assert_eq!(flagged["total"], 0);
    let replacement = random_secret();
    let change = json!({"password": replacement, "password_confirmation": replacement});
    assert_eq!(
        admin_call(
            app,
            "PUT",
            &format!("{base}/password"),
            "",
            Some(change.clone())
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        admin_call(
            app,
            "PUT",
            &format!("{base}/password"),
            seller,
            Some(change.clone())
        )
        .await
        .status,
        StatusCode::OK
    );
    let owner = sign_in(app, &company.email, &company.password).await;
    assert_eq!(
        admin_call(
            app,
            "PUT",
            &format!("{base}/password"),
            &owner,
            Some(change)
        )
        .await
        .status,
        StatusCode::OK
    );
    let recovery = admin_call(app, "POST", &format!("{base}/password-recovery"), "", None)
        .await
        .json();
    assert_eq!(recovery["title"], "Solicitud de nuevo password");
    assert_eq!(
        admin_call(
            app,
            "POST",
            "/admin-api/portals/sellers/1/password-recovery",
            "",
            None
        )
        .await
        .json()["message"],
        "No se encontró la empresa."
    );
    execute(
        "UPDATE companies SET newpassword = ? WHERE identification_number = ?",
        &[&pending(token), nit],
    )
    .await;
    let refused = admin_call(
        app,
        "POST",
        &format!("{base}/password-recovery/{}", random_secret()),
        "",
        None,
    )
    .await
    .json();
    assert_eq!(
        refused["message"],
        "No ha sido posible realizar la operacion, consulte con su administrador de plataforma."
    );
    execute("UPDATE users u JOIN companies c ON c.user_id = u.id SET u.email = '' WHERE c.identification_number = ?", &[nit]).await;
    let mailless = admin_call(app, "POST", &format!("{base}/password-recovery"), "", None)
        .await
        .json();
    assert_eq!(
        mailless["message"],
        "No hay email registrado para enviar la recuperación."
    );
}

async fn sellers_sign_in_list_their_documents_and_receive_purchases_3(
    app: &axum::Router,
    base: &str,
    token: &str,
) {
    let confirmed = admin_call(
        app,
        "POST",
        &format!("{base}/password-recovery/{token}"),
        "",
        None,
    )
    .await
    .json();
    assert_eq!(
        confirmed["message"],
        "Se ha actualizado satisfactoriamente su password de ingreso a la plataforma."
    );
    assert_eq!(
        admin_call(
            app,
            "POST",
            &format!("{base}/session"),
            "",
            Some(json!({"password": legacy_password().plain}))
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    let rehashed = admin_call(
        app,
        "POST",
        &format!("{base}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    assert_eq!(rehashed.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn customers_reach_their_documents_and_recover_their_password() {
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
        Some(invoice(990_000_302)),
    )
    .await;
    let customer = "900765432".to_owned();
    let nit = &company.nit;
    let base = format!("/admin-api/portals/customers/{nit}/{customer}");
    assert_eq!(
        admin_call(&app, "GET", &base, "", None).await.status,
        StatusCode::NO_CONTENT
    );
    let unknown = admin_call(
        &app,
        "GET",
        &format!("/admin-api/portals/customers/{nit}/1"),
        "",
        None,
    )
    .await;
    assert_eq!(
        (unknown.status, unknown.json()["title"].clone()),
        (
            StatusCode::NOT_FOUND,
            json!("Error en el ingreso para adquirientes")
        )
    );
    execute(
        "UPDATE customers SET password = ? WHERE identification_number = ?",
        &[&legacy_password().hash, &customer],
    )
    .await;
    assert_eq!(
        admin_call(
            &app,
            "POST",
            &format!("{base}/session"),
            "",
            Some(json!({"password": random_secret()}))
        )
        .await
        .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let opened = admin_call(
        &app,
        "POST",
        &format!("{base}/session"),
        "",
        Some(json!({"password": legacy_password().plain})),
    )
    .await;
    let session = session_cookie(&opened);
    assert_eq!(
        admin_call(&app, "GET", &format!("{base}/documents"), "", None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let documents = admin_call(&app, "GET", &format!("{base}/documents"), &session, None)
        .await
        .json();
    assert_eq!(documents["data"][0]["number"], "990000302");
    let replacement = random_secret();
    let change = json!({"password": replacement, "password_confirmation": replacement});
    assert_eq!(
        admin_call(
            &app,
            "PUT",
            &format!("{base}/password"),
            "",
            Some(change.clone())
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    customers_reach_their_documents_and_recover_their_password_1(
        &app, nit, &base, &customer, &session, &change,
    )
    .await;
}

async fn customers_reach_their_documents_and_recover_their_password_1(
    app: &axum::Router,
    nit: &str,
    base: &str,
    customer: &str,
    session: &str,
    change: &serde_json::Value,
) {
    assert_eq!(
        admin_call(
            app,
            "PUT",
            &format!("{base}/password"),
            session,
            Some(change.clone())
        )
        .await
        .json()["title"],
        "Actualizacion de password"
    );
    let admin = sign_in(app, ADMIN_EMAIL, admin_password()).await;
    let absent = admin_call(
        app,
        "PUT",
        &format!("/admin-api/portals/customers/{nit}/1/password"),
        &admin,
        Some(change.clone()),
    )
    .await
    .json();
    assert_eq!(absent["message"], "No se encontró el adquiriente.");
    let recovery = admin_call(
        app,
        "POST",
        &format!("/admin-api/portals/customers/{customer}/password-recovery"),
        "",
        None,
    )
    .await
    .json();
    assert_eq!(recovery["title"], "Solicitud de nuevo password");
    let token = random_secret();
    execute(
        "UPDATE customers SET newpassword = ? WHERE identification_number = ?",
        &[&pending(&token), customer],
    )
    .await;
    let confirmed = admin_call(
        app,
        "POST",
        &format!("/admin-api/portals/customers/{customer}/password-recovery/{token}"),
        "",
        None,
    )
    .await
    .json();
    assert_eq!(confirmed["title"], "Confirmacion de nuevo password");
    let none = admin_call(
        app,
        "POST",
        &format!(
            "/admin-api/portals/customers/1/password-recovery/{}",
            random_secret()
        ),
        "",
        None,
    )
    .await
    .json();
    assert_eq!(
        none["message"],
        "No ha sido posible realizar la operacion, consulte con su administrador de plataforma."
    );
}
