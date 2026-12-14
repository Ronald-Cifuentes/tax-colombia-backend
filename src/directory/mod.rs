use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::api::Platform;
use crate::companies::Tenant;
use crate::scraping;

#[cfg(test)]
mod tests;

const TITLE: &str = "titEtiqueta";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/name-by-nit/{nit}", get(name_by_nit))
        .route("/ubl2.1/SearchCompany/{nit}", get(search_company))
}

async fn page(platform: &Platform, nit: &str) -> String {
    let safe: String = nit.chars().filter(char::is_ascii_alphanumeric).collect();
    platform
        .dian
        .fetch(&format!("{}/{safe}", platform.settings.company_directory))
        .await
        .unwrap_or_default()
}

#[must_use]
pub fn split_name(name: &str) -> Value {
    let parts: Vec<&str> = name.split(' ').collect();
    let (first, others, surname, second_surname) = match parts.as_slice() {
        [first] => (*first, "", "", ""),
        [surname, first] => (*first, "", *surname, ""),
        [surname, second_surname, first] => (*first, "", *surname, *second_surname),
        [surname, second_surname, first, others] => (*first, *others, *surname, *second_surname),
        _ => return Value::Null,
    };
    json!({"success": true, "result": {"primer_nombre": first, "otros_nombres": others, "primer_apellido": surname, "segundo_apellido": second_surname}})
}

#[must_use]
pub fn company_summary(html: &str) -> Value {
    if scraping::identified(html, TITLE).is_none() {
        return json!({"success": "false", "message": "No se encontro el NIT"});
    }
    let cells = scraping::cells(html);
    let at = |index: usize| cells.get(index).cloned().unwrap_or_default();
    json!({"success": "true", "name": at(6), "type": at(8), "direction": at(12), "state": at(10), "activity": at(18)})
}

async fn name_by_nit(
    State(platform): State<Platform>,
    _: Tenant,
    Path(nit): Path<String>,
) -> Json<Value> {
    let html = page(&platform, &nit).await;
    Json(scraping::identified(&html, TITLE).map_or_else(
        || json!({"success": false, "message": "No se encontro el NIT."}),
        |(name, _)| split_name(&name),
    ))
}

async fn search_company(
    State(platform): State<Platform>,
    _: Tenant,
    Path(nit): Path<String>,
) -> Json<Value> {
    Json(company_summary(&page(&platform, &nit).await))
}
