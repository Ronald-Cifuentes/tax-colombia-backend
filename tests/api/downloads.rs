use axum::http::StatusCode;
use serde_json::json;

use crate::support::{
    ACCEPTED, application, call, call_raw, configure, fake_dian, get, invoice, post, register,
    settings, status,
};

#[tokio::test]
async fn stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled() {
    let (dian_url, dian) = fake_dian::start().await;
    let configured = settings(&dian_url);
    let storage = configured.storage.clone();
    let app = application(configured).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_110)),
    )
    .await;
    let nit = &company.nit;

    let attachment = call(
        &app,
        "GET",
        &format!("/api/invoice/{nit}/FES-SETP990000110.xml"),
        None,
        None,
    )
    .await;
    assert_eq!(attachment.headers["content-type"], "application/xml");
    assert!(
        attachment.headers["content-disposition"]
            .to_str()
            .expect("disposition")
            .starts_with("attachment")
    );
    let inline = call(
        &app,
        "GET",
        &format!("/api/view/{nit}/FES-SETP990000110.pdf"),
        None,
        None,
    )
    .await;
    assert!(
        inline.headers["content-disposition"]
            .to_str()
            .expect("disposition")
            .starts_with("inline")
    );
    assert_eq!(
        status(
            &app,
            "GET",
            &format!("/api/view/{nit}/nada.pdf"),
            None,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(
            &app,
            "GET",
            &format!("/api/invoice/{nit}/nada.pdf"),
            None,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(
            &app,
            "GET",
            &format!("/api/receivedfile/{nit}/nada.xml"),
            None,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
    stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_1(&app, nit).await;
    stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_2(
        &app, nit, token, &storage,
    )
    .await;
    stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_3(&dian_url, nit).await;
}

async fn stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_1(
    app: &axum::Router,
    nit: &str,
) {
    assert_eq!(
        status(
            app,
            "GET",
            &format!("/api/receivedfile/{nit}/FES-SETP990000110.xml"),
            None,
            None
        )
        .await,
        StatusCode::OK
    );
    let attached = get(
        app,
        &format!("/api/download/{nit}/Attachment-SETP990000110.xml/BASE64"),
        None,
    )
    .await;
    assert_eq!(
        attached["message"],
        "Archivo: ad09001234560002600000001.xml se encontro."
    );
    let zipped = get(
        app,
        &format!("/api/download/{nit}/ZipAttachm-SETP990000110.zip"),
        None,
    )
    .await;
    assert_eq!(
        zipped["message"],
        "No se encontro el archivo: ad09001234560002600000001.zip"
    );
    let unresolved = get(
        app,
        &format!("/api/download/{nit}/Attachment-NADA.xml/BASE64"),
        None,
    )
    .await;
    assert_eq!(unresolved["message"], "No se encontro el archivo: .xml");
    let pdf = call(
        app,
        "GET",
        &format!("/api/download/{nit}/FES-SETP990000110.pdf/INLINE"),
        None,
        None,
    )
    .await;
    assert!(pdf.body.starts_with(b"%PDF"));
    let plain = call(
        app,
        "GET",
        &format!("/api/download/{nit}/FES-SETP990000110.pdf"),
        None,
        None,
    )
    .await;
    assert_eq!(plain.headers["content-type"], "application/pdf");
    let posted = post(
        app,
        "/api/download-file",
        None,
        json!({"identification": nit, "file": "FES-SETP990000110.xml", "type_response": "BASE64"}),
    )
    .await;
    assert_eq!(posted["success"], true);
    let form = call_raw(
        app,
        "/api/download-file",
        "application/x-www-form-urlencoded",
        format!("identification={nit}&file=FES-SETP990000110.xml&type_response=BASE64")
            .into_bytes(),
    )
    .await
    .json();
    assert_eq!(
        form["message"],
        "Archivo: FES-SETP990000110.xml se encontro."
    );
}

async fn stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_2(
    app: &axum::Router,
    nit: &str,
    token: Option<&str>,
    storage: &std::path::Path,
) {
    let boundary = "limite";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"identification\"\r\n\r\n{nit}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\nFES-SETP990000110.xml\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"type_response\"\r\n\r\nBASE64\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"adjunto\"; filename=\"a.txt\"\r\n\r\nignorado\r\n--{boundary}--\r\n"
    );
    let parts = call_raw(
        app,
        "/api/download-file",
        &format!("multipart/form-data; boundary={boundary}"),
        multipart.into_bytes(),
    )
    .await
    .json();
    assert_eq!(parts["success"], true, "{parts}");
    let broken = call_raw(
        app,
        "/api/download-file",
        "multipart/form-data",
        b"--x".to_vec(),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    let own = call(
        app,
        "GET",
        &format!("/api/ubl2.1/download/{nit}/FES-SETP990000110.xml"),
        token,
        None,
    )
    .await;
    assert_eq!(own.status, StatusCode::OK);
    assert_eq!(
        get(
            app,
            &format!("/api/ubl2.1/download/{nit}/FES-SETP990000110.xml/BASE64"),
            token
        )
        .await["success"],
        true
    );
    assert_eq!(
        status(
            app,
            "GET",
            "/api/ubl2.1/download/800197268/FES-SETP990000110.xml",
            token,
            None
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            app,
            "GET",
            "/api/ubl2.1/download/800197268/x.xml/BASE64",
            token,
            None
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(app, "GET", "/api/invoice/xml/nada.xml", None, None).await,
        StatusCode::NOT_FOUND
    );
    std::fs::write(storage.join("raiz.xml"), b"<raiz/>").expect("root file");
    assert_eq!(
        call(app, "GET", "/api/invoice/xml/raiz.xml", None, None)
            .await
            .body,
        b"<raiz/>"
    );
    assert_eq!(
        status(app, "GET", "/api/invoice/pdf/nada.pdf", None, None).await,
        StatusCode::NOT_FOUND
    );
}

async fn stored_files_are_downloaded_by_their_owner_or_publicly_when_enabled_3(
    dian_url: &str,
    nit: &str,
) {
    let mut private = settings(dian_url);
    private.public_download = false;
    let closed = application(private).await;
    for path in [
        format!("/api/invoice/{nit}/x.pdf"),
        format!("/api/view/{nit}/x.pdf"),
        format!("/api/download/{nit}/x.pdf"),
        format!("/api/download/{nit}/x.pdf/BASE64"),
        format!("/api/receivedfile/{nit}/x.xml"),
    ] {
        assert_eq!(
            status(&closed, "GET", &path, None, None).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert_eq!(
        status(&closed, "POST", "/api/download-file", None, Some(json!({}))).await,
        StatusCode::FORBIDDEN
    );
}
