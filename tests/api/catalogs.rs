use axum::http::StatusCode;
use serde_json::json;

use crate::support::{
    application, call, fake_dian, get, operator_key, post, register, settings, status,
};

#[tokio::test]
async fn catalogs_are_public_to_tenants_and_payment_methods_belong_to_the_operator() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let operator = Some(operator_key());

    let selected = get(
        &app,
        "/api/ubl2.1/listing?models=TypeDocument,%20Country",
        token,
    )
    .await;
    assert_eq!(
        selected.as_object().map(serde_json::Map::len),
        Some(2),
        "{selected}"
    );
    let listing = get(&app, "/api/ubl2.1/listing", token).await;
    assert!(
        listing["TypeDocument"]
            .as_array()
            .is_some_and(|types| types.len() >= 26),
        "{}",
        listing["TypeDocument"]
    );
    assert!(listing["Municipality"][0]["department"].is_object());
    let health = get(
        &app,
        "/api/table/health_type_document_identifications",
        token,
    )
    .await;
    assert!(
        health["health_type_document_identifications"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    );
    let medellin = get(
        &app,
        "/api/table/municipality-code-by-facturador/12601",
        token,
    )
    .await;
    assert_eq!(medellin["municipality_name"], "Medellín");
    assert_eq!(
        status(
            &app,
            "GET",
            "/api/table/municipality-code-by-facturador/0",
            token,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
    let many = post(
        &app,
        "/api/table/municipality-codes-by-facturador",
        token,
        json!({"codefacturadores": ["12601", 12533, " ", "0"]}),
    )
    .await;
    assert_eq!(many["missing"], json!(["0"]));
    assert_eq!(many["data"]["12533"]["municipality_name"], "Abejorral");
    let not_list = call(
        &app,
        "POST",
        "/api/table/municipality-codes-by-facturador",
        token,
        Some(json!({"codefacturadores": "12601"})),
    )
    .await;
    assert_eq!(not_list.status, StatusCode::UNPROCESSABLE_ENTITY);
    let empty = call(
        &app,
        "POST",
        "/api/table/municipality-codes-by-facturador",
        token,
        Some(json!({"codefacturadores": [" "]})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(get(&app, "/api/table/payment-forms", token).await["payment_forms"].is_array());
    assert!(get(&app, "/api/table/payment-methods", token).await["payment_methods"].is_array());
    catalogs_are_public_to_tenants_and_payment_methods_belong_to_the_operator_1(
        &app, &company, token, operator,
    )
    .await;
    catalogs_are_public_to_tenants_and_payment_methods_belong_to_the_operator_2(
        &app, &company, operator,
    )
    .await;
}

async fn catalogs_are_public_to_tenants_and_payment_methods_belong_to_the_operator_1(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    operator: Option<&str>,
) {
    assert_eq!(
        get(app, "/api/table/items?search=cafe", token).await["data"],
        json!([])
    );

    let name = format!("Pago {}", company.nit);
    assert_eq!(
        status(
            app,
            "POST",
            "/api/table/payment-methods",
            token,
            Some(json!({"name": name, "code": "ZZ"}))
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    let created = call(
        app,
        "POST",
        "/api/table/payment-methods",
        operator,
        Some(json!({"name": name, "code": "ZZ"})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.json()["id"].as_u64().expect("payment method id");
    let renamed = call(
        app,
        "PUT",
        &format!("/api/table/payment-methods/{id}"),
        operator,
        Some(json!({"name": format!("{name} 2")})),
    )
    .await
    .json();
    assert_eq!(renamed["payment_method"]["name"], format!("{name} 2"));
    let recoded = call(
        app,
        "PUT",
        &format!("/api/table/payment-methods/{id}"),
        operator,
        Some(json!({"code": "ZY"})),
    )
    .await
    .json();
    assert_eq!(recoded["payment_method"]["code"], "ZY");
    assert_eq!(
        status(
            app,
            "PUT",
            "/api/table/payment-methods/999999",
            operator,
            Some(json!({"code": "ZY"}))
        )
        .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(
            app,
            "DELETE",
            &format!("/api/table/payment-methods/{id}"),
            operator,
            None
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        status(
            app,
            "DELETE",
            &format!("/api/table/payment-methods/{id}"),
            operator,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
}

async fn catalogs_are_public_to_tenants_and_payment_methods_belong_to_the_operator_2(
    app: &axum::Router,
    company: &crate::support::Company,
    operator: Option<&str>,
) {
    let name = format!("Pago {}", company.nit);
    call(
        app,
        "POST",
        "/api/table/payment-methods",
        operator,
        Some(json!({"name": name, "code": "ZX"})),
    )
    .await;
    let by_fields = call(
        app,
        "DELETE",
        "/api/table/payment-methods",
        operator,
        Some(json!({"name": name, "code": "ZX"})),
    )
    .await
    .json();
    assert_eq!(by_fields["deleted"], 1);
    assert_eq!(
        status(
            app,
            "DELETE",
            "/api/table/payment-methods",
            operator,
            Some(json!({"name": name, "code": "ZX"}))
        )
        .await,
        StatusCode::NOT_FOUND
    );
}
