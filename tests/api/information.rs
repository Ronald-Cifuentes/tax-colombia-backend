use axum::http::StatusCode;

use crate::support::{
    ACCEPTED, application, call, configure, fake_dian, get, invoice, register, settings, status,
};

#[tokio::test]
async fn document_summaries_are_limited_to_the_own_company() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let token = Some(company.token.as_str());
    dian.answer("SendBillSync", 200, ACCEPTED);
    call(
        &app,
        "POST",
        "/api/ubl2.1/invoice",
        token,
        Some(invoice(990_000_070)),
    )
    .await;
    let nit = &company.nit;
    let all = get(&app, &format!("/api/information/{nit}"), token).await;
    assert_eq!(all["data"][0]["count"], 1, "{all}");
    assert_eq!(
        all["data"][0]["documents"][0]["client"]["identification_number"],
        "900765432"
    );
    let today = (chrono::Utc::now() - chrono::TimeDelta::hours(5))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(
        get(&app, &format!("/api/information/{nit}/{today}"), token).await["data"][0]["count"],
        1
    );
    assert_eq!(
        get(
            &app,
            &format!("/api/information/{nit}/2000-01-01/2000-01-02"),
            token
        )
        .await["data"][0]["count"],
        0
    );
    assert_eq!(
        get(&app, &format!("/api/information/{nit}/page/1/page"), token).await["data"][0]["count"],
        1
    );
    assert_eq!(
        get(&app, &format!("/api/information/{nit}/page/2/page"), token).await["data"][0]["count"],
        0
    );
    assert_eq!(
        get(&app, &format!("/api/total_documents/{nit}"), token).await["data"][0]["count"],
        1
    );
    assert_eq!(
        get(
            &app,
            &format!("/api/total_documents/{nit}/{today}%2000:00:00"),
            token
        )
        .await["data"][0]["count"],
        0
    );
    assert_eq!(
        get(
            &app,
            &format!("/api/total_documents/{nit}/2000-01-01/2100-01-01"),
            token
        )
        .await["data"][0]["count"],
        1
    );
    assert_eq!(
        status(&app, "GET", "/api/information/800197268", token, None).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&app, "GET", &format!("/api/information/{nit}"), None, None).await,
        StatusCode::UNAUTHORIZED
    );
}
