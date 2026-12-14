use axum::http::StatusCode;
use serde_json::json;

use crate::support::{
    application, call, company_body, fake_dian, get, operator_key, post, register, settings, status,
};

#[tokio::test]
async fn plans_administrators_and_initial_documents_are_managed() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let operator = Some(operator_key());
    let company = register(&app).await;
    let token = Some(company.token.as_str());

    let plan = json!({"id": 31, "name": format!("Mensual {}", company.nit), "qty_docs_invoice": 10, "qty_docs_payroll": 5, "qty_docs_radian": 5, "qty_docs_ds": 5, "period": 1, "state": true});
    let stored = call(&app, "PUT", "/api/ubl2.1/plan", operator, Some(plan))
        .await
        .json();
    assert_eq!(stored["plan"]["state"], true, "{stored}");
    assert_eq!(
        status(&app, "PUT", "/api/ubl2.1/plan", token, Some(json!({}))).await,
        StatusCode::UNAUTHORIZED
    );
    let yearly = json!({"id": 32, "name": format!("Anual {}", company.nit), "qty_docs_invoice": 10, "qty_docs_payroll": 5, "qty_docs_radian": 5, "qty_docs_ds": 5, "period": 2, "state": "0"});
    assert_eq!(
        call(&app, "PUT", "/api/ubl2.1/plan", operator, Some(yearly))
            .await
            .json()["plan"]["state"],
        false
    );
    let renamed = call(&app, "PUT", "/api/ubl2.1/plan", operator, Some(json!({"id": 32, "qty_docs_invoice": "7", "qty_docs_payroll": 5, "qty_docs_radian": 5, "qty_docs_ds": 5, "period": "2"}))).await.json();
    assert_eq!(
        renamed["plan"]["name"],
        format!("Anual {}", company.nit),
        "{renamed}"
    );
    assert_eq!(renamed["plan"]["qty_docs_invoice"], 7);
    let all = get(&app, "/api/ubl2.1/plan/query", operator).await;
    assert!(
        all["data"]
            .as_array()
            .is_some_and(|plans| plans.iter().any(|plan| plan["id"] == 31))
    );
    assert_eq!(
        get(&app, "/api/ubl2.1/plan/query/31", operator).await["data"]["period"],
        1
    );
    assert_eq!(
        status(&app, "GET", "/api/ubl2.1/plan/query/999999", operator, None).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(
            &app,
            "GET",
            "/api/ubl2.1/plan/queryusersbyplan/999999",
            operator,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );

    let mut assigned = company_body(&company.email);
    assigned["type_plan_id"] = json!(31);
    assigned["type_plan2_id"] = json!(32);
    let package = json!({"id": 33, "name": format!("Paquete {}", company.nit), "qty_docs_invoice": 1, "qty_docs_payroll": 1, "qty_docs_radian": 1, "qty_docs_ds": 3, "period": 3, "state": true});
    call(&app, "PUT", "/api/ubl2.1/plan", operator, Some(package)).await;
    assigned["type_plan4_id"] = json!(33);
    let reassigned = call(
        &app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv),
        operator,
        Some(assigned.clone()),
    )
    .await;
    assert_eq!(reassigned.status, StatusCode::OK, "{}", reassigned.text());
    let users = get(&app, "/api/ubl2.1/plan/queryusersbyplan/31", operator).await;
    assert!(
        users["user"]
            .as_array()
            .is_some_and(|users| !users.is_empty()),
        "{users}"
    );
    let information = get(&app, "/api/ubl2.1/plan/infoplanuser", token).await;
    assert_eq!(information["period"], "MENSUAL", "{information}");
    assert_eq!(information["period2"], "ANUAL");
    assert_eq!(information["period3"], "SIN LIMITES - NO PLAN");
    assert_eq!(information["period4"], "PAQUETE");
    assert_eq!(information["docs_left_ds"], 3);
    assert_eq!(information["docs_left_invoice"], 10);
    assigned["absolut_plan_documents"] = json!(20);
    plans_administrators_and_initial_documents_are_managed_1(
        &app, &company, token, operator, &assigned,
    )
    .await;
    plans_administrators_and_initial_documents_are_managed_2(&app, &company, token, operator).await;
}

async fn plans_administrators_and_initial_documents_are_managed_1(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    operator: Option<&str>,
    assigned: &serde_json::Value,
) {
    call(
        app,
        "POST",
        &format!("/api/ubl2.1/config/{}/{}", company.nit, company.dv),
        operator,
        Some(assigned.clone()),
    )
    .await;
    let mixed = get(app, "/api/ubl2.1/plan/infoplanuser", token).await;
    assert_eq!(mixed["absolut_plan"], "PLAN MIXTO", "{mixed}");
    assert_eq!(mixed["docs_left_absolut"], 20);

    let administrator = json!({"identification_number": company.nit, "dv": company.dv, "name": "ADMINISTRADOR", "plan": "Premium", "email": format!("admin-{}@empresa.test", company.nit), "state": true});
    let created = call(
        app,
        "PUT",
        "/api/ubl2.1/administrator",
        operator,
        Some(administrator),
    )
    .await
    .json();
    assert!(
        created["password"]
            .as_str()
            .is_some_and(|password| password.len() >= 12),
        "{created}"
    );
    let chosen_password = dian_test_credentials::random_secret();
    let chosen = json!({"identification_number": company.nit, "dv": company.dv, "name": "ADMINISTRADOR", "plan": "Premium", "password": chosen_password, "state": false});
    assert_eq!(
        call(
            app,
            "PUT",
            "/api/ubl2.1/administrator",
            operator,
            Some(chosen)
        )
        .await
        .json()["password"],
        chosen_password
    );
    let listed = get(app, "/api/ubl2.1/administrator/query", operator).await;
    assert!(listed["data"].as_array().is_some_and(|administrators| {
        administrators
            .iter()
            .all(|administrator| administrator.get("password").is_none())
    }));
    assert_eq!(
        get(
            app,
            &format!("/api/ubl2.1/administrator/query/{}", company.nit),
            operator
        )
        .await["data"]["plan"],
        "Premium"
    );
    assert_eq!(
        status(
            app,
            "GET",
            "/api/ubl2.1/administrator/query/1",
            operator,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
    let managed = get(
        app,
        &format!(
            "/api/ubl2.1/administrator/queryusersbyadmin/{}",
            company.nit
        ),
        operator,
    )
    .await;
    assert_eq!(managed["user"], json!([]));
}

async fn plans_administrators_and_initial_documents_are_managed_2(
    app: &axum::Router,
    company: &crate::support::Company,
    token: Option<&str>,
    operator: Option<&str>,
) {
    assert_eq!(
        status(
            app,
            "GET",
            "/api/ubl2.1/administrator/queryusersbyadmin/1",
            operator,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );

    let initial = json!({"identification_number": company.nit, "type_document_id": 1, "prefix": "SETP", "number": 990_000_500});
    let first = call(
        app,
        "PUT",
        "/api/ubl2.1/config/generateddocuments",
        token,
        Some(initial.clone()),
    )
    .await
    .json();
    assert_eq!(
        first,
        json!({"success": true, "message": "Documento Inicial creado/actualizado con éxito", "number": 990_000_500})
    );
    let mut moved = initial.clone();
    moved["number"] = json!(990_000_600);
    assert_eq!(
        call(
            app,
            "PUT",
            "/api/ubl2.1/config/generateddocuments",
            token,
            Some(moved)
        )
        .await
        .json()["number"],
        990_000_600
    );
    let mut foreign = initial;
    foreign["identification_number"] = json!("800197268");
    assert_eq!(
        status(
            app,
            "PUT",
            "/api/ubl2.1/config/generateddocuments",
            token,
            Some(foreign)
        )
        .await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn webhooks_are_limited_and_require_https_on_public_deployments() {
    let (dian_url, _dian) = fake_dian::start().await;
    let mut public = settings(&dian_url);
    public.private_targets = false;
    let app = application(public).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());
    let plain = call(
        &app,
        "POST",
        "/api/ubl2.1/webhooks",
        token,
        Some(json!({"url": "http://hooks.example.com/x"})),
    )
    .await;
    assert_eq!(plain.status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut identifiers = Vec::new();
    for index in 0..10 {
        let created = post(
            &app,
            "/api/ubl2.1/webhooks",
            token,
            json!({"url": format!("https://hooks.example.com/{index}")}),
        )
        .await;
        assert_eq!(created["secret"].as_str().map(str::len), Some(64));
        identifiers.push(created["webhook"]["id"].as_u64().expect("webhook id"));
    }
    let eleventh = call(
        &app,
        "POST",
        "/api/ubl2.1/webhooks",
        token,
        Some(json!({"url": "https://hooks.example.com/11"})),
    )
    .await;
    assert_eq!(eleventh.status, StatusCode::UNPROCESSABLE_ENTITY);
    let listed = get(&app, "/api/ubl2.1/webhooks", token).await;
    assert_eq!(listed["webhooks"].as_array().map(Vec::len), Some(10));
    assert!(listed["webhooks"][0].get("secret").is_none());
    let removed = call(
        &app,
        "DELETE",
        &format!("/api/ubl2.1/webhooks/{}", identifiers[0]),
        token,
        None,
    )
    .await
    .json();
    assert_eq!(removed["message"], "Webhook eliminado con éxito");
    assert_eq!(
        status(
            &app,
            "DELETE",
            &format!("/api/ubl2.1/webhooks/{}", identifiers[0]),
            token,
            None
        )
        .await,
        StatusCode::NOT_FOUND
    );
}
