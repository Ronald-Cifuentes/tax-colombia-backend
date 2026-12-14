use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::api::Platform;
use crate::colombian_time;

#[cfg(test)]
mod tests;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/currencies", get(currencies))
        .route("/ubl2.1/trm", get(latest))
}

async fn latest_id(platform: &Platform) -> Result<u64, String> {
    let url = format!(
        "{}/dian/cifras/scripts/HEconomics?type=All",
        platform.settings.dian.website
    );
    let body = platform.dian.fetch(&url).await?;
    let parsed: Value = serde_json::from_str(&body).map_err(|error| error.to_string())?;
    parsed["results"][0]["id"]
        .as_u64()
        .ok_or_else(|| "No se pudo obtener el ID de la DIAN".to_owned())
}

fn failure(prefix: &str, error: &str) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"success": false, "message": format!("{prefix}{error}")})),
    )
        .into_response()
}

async fn latest(State(platform): State<Platform>) -> Response {
    match latest_id(&platform).await {
        Ok(id) => Json(json!({"success": true, "data": id})).into_response(),
        Err(error) => failure("Error al obtener los datos económicos: ", &error),
    }
}

async fn detail(platform: &Platform) -> Result<String, String> {
    let id = latest_id(platform).await?;
    let url = format!(
        "{}/dian/cifras/Paginas/DetalleTRM.aspx?DianId={id}&IsDlg=1",
        platform.settings.dian.website
    );
    Ok(platform.dian.fetch(&url).await?)
}

pub async fn current_dollar(platform: &Platform) -> Option<String> {
    let html = detail(platform).await.ok()?;
    rates(&html, "")
        .first()
        .filter(|rate| rate["moneda"] == "Dólar Americano")
        .and_then(|rate| rate["valor"].as_f64())
        .map(|value| format!("{value:.2}"))
}

async fn currencies(State(platform): State<Platform>) -> Response {
    match detail(&platform).await {
        Ok(html) => Json(json!({"success": true, "currencies": rates(&html, &colombian_time::today().to_string())})).into_response(),
        Err(error) => failure("Error al obtener las tasas de cambio: ", &error),
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<(&'a str, usize)> {
    let opened = text.find(start)? + start.len();
    let closed = text[opened..].find(end)? + opened;
    Some((&text[opened..closed], closed + end.len()))
}

fn amount(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    (!trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b',' || byte == b'.'))
    .then_some(trimmed)
}

#[must_use]
pub fn rates(html: &str, today: &str) -> Vec<Value> {
    let mut currencies = Vec::new();
    let mut rest = html;
    while let Some((name, after_name)) = between(rest, "<td class=\"col-sm-6\">", "</td>") {
        let Some((value, after_value)) =
            between(&rest[after_name..], "currencyValue\">", "</span>")
        else {
            break;
        };
        let parsed = amount(value).and_then(|value| value.replace(',', ".").parse::<f64>().ok());
        let name = name.trim();
        if let (false, false, Some(parsed)) =
            (name.is_empty(), name.contains("Dólar Americano"), parsed)
        {
            currencies.push(json!({"moneda": name, "valor": parsed, "fecha": today}));
        }
        rest = &rest[after_name + after_value..];
    }
    let dollar = between(html, "<span class=\"col-sm-12 dollarValue\">", "</span>")
        .and_then(|(value, _)| amount(value))
        .and_then(|value| value.replace(',', "").parse::<f64>().ok());
    if let Some(value) = dollar {
        currencies.insert(
            0,
            json!({"moneda": "Dólar Americano", "valor": value / 100.0, "fecha": today}),
        );
    }
    currencies
}
