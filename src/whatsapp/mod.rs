use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{Tenant, moment};
use crate::outbound;
use crate::validation::{self, Lookup, Rules};

#[cfg(test)]
mod tests;

const TIMEOUT: Duration = Duration::from_secs(30);
const REPLY_LIMIT: usize = 1024 * 1024;

#[derive(FromRow)]
struct Configuration {
    id: u64,
    user_id: u64,
    url_whatsapp: Option<String>,
    token_whatsapp: String,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl Configuration {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "url_whatsapp": self.url_whatsapp,
            "token_whatsapp": "********",
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }

    async fn of_user(database: &MySqlPool, user_id: u64) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as("SELECT id, user_id, url_whatsapp, token_whatsapp, created_at, updated_at FROM whatsapp_configs WHERE user_id = ? LIMIT 1")
            .bind(user_id)
            .fetch_optional(database)
            .await
    }
}

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/whatsapp-config", get(show).put(store))
        .route("/whatsapp-config/send-message", post(send_text))
        .route("/whatsapp-config/send-message-pdf", post(send_pdf))
}

async fn store(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse(
            "url_whatsapp required|url\ntoken_whatsapp required|string",
            &[],
        ),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let now = colombian_time::now();
    let updated = sqlx::query("UPDATE whatsapp_configs SET url_whatsapp = ?, token_whatsapp = ?, updated_at = ? WHERE user_id = ?")
        .bind(data["url_whatsapp"].as_str())
        .bind(data["token_whatsapp"].as_str())
        .bind(now)
        .bind(tenant.user.id)
        .execute(&platform.database)
        .await?;
    if updated.rows_affected() == 0 {
        sqlx::query("INSERT INTO whatsapp_configs (user_id, url_whatsapp, token_whatsapp, created_at, updated_at) VALUES (?, ?, ?, ?, ?)")
            .bind(tenant.user.id)
            .bind(data["url_whatsapp"].as_str())
            .bind(data["token_whatsapp"].as_str())
            .bind(now)
            .bind(now)
            .execute(&platform.database)
            .await?;
    }
    let configuration = Configuration::of_user(&platform.database, tenant.user.id).await?;
    Ok(Json(json!({
        "success": true,
        "message": "Configuración de WhatsApp guardada correctamente",
        "data": configuration.map(|configuration| configuration.json()),
    })))
}

async fn show(State(platform): State<Platform>, tenant: Tenant) -> Result<Json<Value>, Failure> {
    let configuration = Configuration::of_user(&platform.database, tenant.user.id).await?;
    Ok(Json(
        json!({"success": true, "data": configuration.map(|configuration| configuration.json())}),
    ))
}

#[must_use]
pub fn colombian_number(number: &str) -> String {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    if digits.starts_with("57") {
        digits
    } else {
        format!("57{digits}")
    }
}

fn provider_failure(error: impl std::fmt::Display) -> String {
    format!("Error cURL: {error}")
}

async fn deliver(
    platform: &Platform,
    configuration: &Configuration,
    path: &str,
    payload: &Value,
) -> Result<(u16, Value), String> {
    let base = configuration
        .url_whatsapp
        .as_deref()
        .unwrap_or_default()
        .trim_end_matches('/');
    let (client, url) = outbound::client(
        &format!("{base}{path}"),
        platform.settings.private_targets,
        TIMEOUT,
    )
    .await?;
    let response = client
        .post(url)
        .bearer_auth(&configuration.token_whatsapp)
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .map_err(provider_failure)?;
    let status = response.status().as_u16();
    let text = outbound::bounded_text(response, REPLY_LIMIT)
        .await
        .map_err(provider_failure)?;
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

fn relayed(outcome: Result<(u16, Value), String>) -> Response {
    match outcome {
        Ok((status, data)) if (200..300).contains(&status) => Json(json!({"success": true, "data": data})).into_response(),
        Ok((_, error)) => (StatusCode::BAD_REQUEST, Json(json!({"success": false, "message": "Error al enviar mensaje", "error": error}))).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"success": false, "message": "Error al procesar la solicitud", "error": error})),
        )
            .into_response(),
    }
}

async fn send_text(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse("number required|string\nmessage required|string", &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let Some(configuration) = Configuration::of_user(&platform.database, tenant.user.id).await?
    else {
        return Ok(relayed(Err(
            "No se encontró configuración de WhatsApp para este usuario.".to_owned(),
        )));
    };
    let payload = json!({"number": colombian_number(data["number"].as_str().unwrap_or_default()), "message": data["message"]});
    Ok(relayed(
        deliver(
            &platform,
            &configuration,
            "/api/message/send-text",
            &payload,
        )
        .await,
    ))
}

pub async fn send_pdf_message(
    platform: &Platform,
    tenant: &Tenant,
    number: &str,
    message: &str,
    file: &str,
    filename: &str,
) -> Result<Response, Failure> {
    let Some(configuration) = Configuration::of_user(&platform.database, tenant.user.id).await?
    else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"success": false, "message": "No se encontró configuración de WhatsApp para este usuario. Por favor configure primero."})),
        )
            .into_response());
    };
    let payload = json!({"number": colombian_number(number), "message": message, "file": file, "filename": filename});
    Ok(relayed(
        deliver(platform, &configuration, "/api/message/send/pdf", &payload).await,
    ))
}

async fn send_pdf(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let rules = "number required|string\nmessage required|string\nfile required|string\nfilename required|string\nsend_whatsapp required|boolean";
    validation::validate(
        &data,
        &Rules::parse(rules, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    if matches!(data["send_whatsapp"], Value::Bool(false))
        || data["send_whatsapp"] == json!(0)
        || data["send_whatsapp"] == json!("0")
    {
        return Ok(
            Json(json!({"success": true, "message": "No se requirió envío por WhatsApp"}))
                .into_response(),
        );
    }
    let text = |field: &str| data[field].as_str().unwrap_or_default().to_owned();
    send_pdf_message(
        &platform,
        &tenant,
        &text("number"),
        &text("message"),
        &text("file"),
        &text("filename"),
    )
    .await
}
