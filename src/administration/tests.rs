use std::collections::HashMap;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use serde_json::json;

use super::logbook::entries;
use super::production::zip_outcome;
use super::{Refusal, cookie, page_of, paginated, set_cookie};
use crate::api::Failure;
use crate::validation::Errors;

#[test]
fn cookies_are_read_from_every_cookie_header() {
    let mut headers = HeaderMap::new();
    headers.append(
        header::COOKIE,
        HeaderValue::from_static("a=1; dian_admin=valor"),
    );
    headers.append(header::COOKIE, HeaderValue::from_static("otro"));
    assert_eq!(cookie(&headers, "dian_admin").as_deref(), Some("valor"));
    assert_eq!(cookie(&headers, "falta"), None);
    assert_eq!(
        set_cookie("c", "v", Some(5)),
        "c=v; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=5"
    );
    assert_eq!(
        set_cookie("c", "v", None),
        "c=v; Path=/; HttpOnly; Secure; SameSite=Lax"
    );
}

#[test]
fn pages_follow_the_laravel_paginator() {
    assert_eq!(
        paginated(vec![json!(1)], 41, 2),
        json!({"data": [1], "current_page": 2, "last_page": 3, "total": 41})
    );
    assert_eq!(paginated(Vec::new(), 0, 1)["last_page"], 1);
    let query: HashMap<String, String> = [("page".to_owned(), "0".to_owned())].into();
    assert_eq!(page_of(&query), 1);
    assert_eq!(page_of(&HashMap::new()), 1);
}

#[test]
fn failures_become_laravel_shaped_refusals() {
    let cases = [
        (Failure::Unauthenticated, StatusCode::UNAUTHORIZED),
        (Failure::Disabled, StatusCode::FORBIDDEN),
        (Failure::Forbidden("no".to_owned()), StatusCode::FORBIDDEN),
        (Failure::NotFound("no".to_owned()), StatusCode::NOT_FOUND),
        (
            Failure::Invalid(Errors::single("email", "mal")),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            Failure::TooManyRequests(1),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            Failure::Contention("x".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            Failure::Internal("x".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    for (failure, status) in cases {
        assert_eq!(Refusal::from(failure).into_response().status(), status);
    }
    assert_eq!(
        Refusal::from(sqlx::Error::RowNotFound)
            .into_response()
            .status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        Refusal::from(std::io::Error::other("x"))
            .into_response()
            .status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        Refusal::from(Errors::single("a", "b"))
            .into_response()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[test]
fn laravel_logs_are_split_into_entries_with_their_stacks() {
    let log = "[2026-12-11 12:42:39] local.ERROR: Fallo en /app/x.php:12 in /app/y.php:40\n#0 trace\n#1 more\n[2026-12-11 12:43:00+0500] production.info: listo\n[2026-12-11 12:44:00] sin nivel\n[2026-12-11 12:45:00] notice: suelto\n";
    let parsed = entries(log);
    assert_eq!(parsed.len(), 3);
    assert_eq!(
        parsed[0],
        json!({"context": "", "level": "notice", "level_class": "info", "date": "2026-12-11 12:45:00", "text": "suelto", "stack": ""})
    );
    assert_eq!(parsed[1]["date"], "2026-12-11 12:43:00+0500");
    assert_eq!(
        (
            parsed[1]["context"].clone(),
            parsed[1]["level_class"].clone()
        ),
        (json!("production"), json!("info"))
    );
    assert_eq!(parsed[2]["text"], "Fallo en /app/x.php:12");
    assert_eq!(parsed[2]["stack"], "#0 trace\n#1 more\n");
    assert_eq!(parsed[2]["level_class"], "danger");
    let plain = entries("uno\ndos");
    assert_eq!(
        plain[0],
        json!({"context": "", "level": "", "level_class": "", "date": 2, "text": "dos", "stack": ""})
    );
    let prefixed = entries("basura [2026-12-11 12:42:39] local.WARNING: aviso in x\n");
    assert_eq!(
        (prefixed[0]["text"].clone(), prefixed[0]["stack"].clone()),
        (json!("aviso in x"), json!("basura "))
    );
    assert_eq!(
        entries("[2026-12-11 12:42:39] local.debugger sin dos puntos").len(),
        1
    );
    assert_eq!(
        entries("[2026-12-11 12:42:3x] local.ERROR: x")[0]["date"],
        1
    );
}

#[test]
fn zip_answers_explain_rejections() {
    let wrap = |response: serde_json::Value| json!({"ResponseDian": {"Envelope": {"Body": {"GetStatusZipResponse": {"GetStatusZipResult": {"DianResponse": response}}}}}});
    assert_eq!(
        zip_outcome(&wrap(json!({"IsValid": "true"}))).0["success"],
        true
    );
    let pending = zip_outcome(&wrap(
        json!({"IsValid": "false", "StatusDescription": "Documento en Proceso de validación"}),
    ));
    assert!(
        pending.0["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("El documento está en proceso"))
    );
    let rejected = zip_outcome(&wrap(
        json!({"IsValid": "false", "StatusDescription": "Rechazado", "StatusMessage": {"a": 1}, "ErrorMessage": {"string": ["uno", 2]}}),
    ));
    assert_eq!(rejected.0["error"], "Rechazado<br>{\"a\":1}<br>uno<br>2");
    let bare = zip_outcome(&wrap(
        json!({"IsValid": "false", "StatusMessage": "detalle", "ErrorMessage": {"string": "solo"}}),
    ));
    assert_eq!(bare.0["error"], "Error desconocido<br>detalle<br>solo");
    assert_eq!(
        zip_outcome(&wrap(json!({"IsValid": "false", "StatusDescription": "x"}))).0["error"],
        "x"
    );
}
