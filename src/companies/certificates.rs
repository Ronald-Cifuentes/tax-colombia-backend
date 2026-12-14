use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, NaiveDateTime, Utc};
use dian_signature::Credentials;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Company, Tenant, moment};
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::storage::Location;
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
certificate required|string
password required|string
";

#[derive(FromRow)]
struct Stored {
    id: u64,
    name: String,
    password: String,
    expiration_date: Option<NaiveDateTime>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl Stored {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "expiration_date": self.expiration_date.map(|date| date.format("%Y-%m-%d %H:%M:%S").to_string()),
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }
}

pub enum CertificateState {
    Missing,
    Unreadable(String),
    Expired,
    Valid {
        credentials: Box<Credentials>,
        days_left: i64,
    },
}

fn invalid(message: &str, fields: &[&str], detail: &str) -> Response {
    let errors: serde_json::Map<String, Value> = fields
        .iter()
        .map(|field| ((*field).to_owned(), Value::String(detail.to_owned())))
        .collect();
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"message": message, "errors": errors})),
    )
        .into_response()
}

fn expiration(credentials: &Credentials) -> NaiveDateTime {
    DateTime::from_timestamp(credentials.valid_until(), 0).map_or(NaiveDateTime::MAX, |utc| {
        utc.naive_utc() - chrono::TimeDelta::hours(5)
    })
}

pub async fn certificate_state(
    platform: &Platform,
    company: &Company,
) -> Result<CertificateState, Failure> {
    let (database, storage) = (&platform.database, &platform.storage);
    let stored = sqlx::query_as::<_, Stored>(
        "SELECT id, name, password, expiration_date, created_at, updated_at FROM certificates WHERE company_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(company.id)
    .fetch_optional(database)
    .await?;
    let Some(stored) = stored else {
        return Ok(CertificateState::Missing);
    };
    let bytes = storage
        .read_optional(Location::certificate(&stored.name))
        .await?;
    let Some(bytes) = bytes else {
        return Ok(CertificateState::Missing);
    };
    let password = platform.vault.open(&stored.password).unwrap_or_default();
    Ok(match Credentials::from_pkcs12(&bytes, &password) {
        Err(error) => CertificateState::Unreadable(error.to_string()),
        Ok(credentials) => {
            let days_left = colombian_time::days_between(
                colombian_time::today(),
                expiration(&credentials).date(),
            );
            if days_left <= 0 {
                CertificateState::Expired
            } else {
                CertificateState::Valid {
                    credentials: Box::new(credentials),
                    days_left,
                }
            }
        }
    })
}

pub async fn store(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse(RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let encoded = data["certificate"].as_str().unwrap_or_default();
    let password = data["password"].as_str().unwrap_or_default();
    let Ok(bytes) = STANDARD.decode(encoded) else {
        return Ok(invalid(
            "The given data was invalid.",
            &["certificate"],
            "The base64 encoding is not valid.",
        ));
    };
    let credentials = match Credentials::from_pkcs12(&bytes, password) {
        Ok(credentials) => credentials,
        Err(error) => {
            return Ok(invalid(
                &error.to_string(),
                &["certificate", "password"],
                &error.to_string(),
            ));
        }
    };
    let company = &tenant.company;
    let name = format!(
        "{}{}.p12",
        company.identification_number,
        company.dv.as_deref().unwrap_or_default()
    );
    let location = Failure::invariant(Location::certificate(&name), "safe certificate file name")?;
    let now = colombian_time::now();
    let expires = expiration(&credentials);
    platform.storage.write(&location, &bytes).await?;
    sqlx::query("DELETE FROM certificates WHERE company_id = ?")
        .bind(company.id)
        .execute(&platform.database)
        .await?;
    let id = sqlx::query("INSERT INTO certificates (company_id, name, password, expiration_date, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(company.id)
        .bind(&name)
        .bind(platform.vault.seal(password))
        .bind(expires)
        .bind(now)
        .bind(now)
        .execute(&platform.database)
        .await?
        .last_insert_id();
    let stamp = colombian_time::serialized(now);
    Ok(Json(json!({
        "success": true,
        "message": "Certificado creado con éxito",
        "certificado": {
            "name": name,
            "expiration_date": expires.format("%Y/%m/%d %H:%M:%S").to_string(),
            "updated_at": stamp,
            "created_at": stamp,
            "id": id,
        },
    }))
    .into_response())
}

pub async fn end_date(
    State(platform): State<Platform>,
    tenant: Tenant,
) -> Result<Response, Failure> {
    Ok(match certificate_state(&platform, &tenant.company).await? {
        CertificateState::Valid { credentials, .. } => expiration(&credentials)
            .format("%d/%m/%Y")
            .to_string()
            .into_response(),
        CertificateState::Expired => {
            "El certificado digital ya se encuentra vencido...".into_response()
        }
        CertificateState::Unreadable(error) => invalid(
            &error,
            &["certificate"],
            "The base64 encoding is not valid.",
        ),
        CertificateState::Missing => invalid(
            "The certificate could not be read.",
            &["certificate"],
            "The base64 encoding is not valid.",
        ),
    })
}

async fn administrator(database: &MySqlPool, company: &Company) -> Result<bool, Failure> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM administrators WHERE identification_number = ?")
            .bind(&company.identification_number)
            .fetch_one(database)
            .await?;
    Ok(count > 0)
}

async fn certificates(
    platform: &Platform,
    tenant: &Tenant,
    nit: Option<&str>,
) -> Result<Json<Value>, Failure> {
    if !administrator(&platform.database, &tenant.company).await? {
        return Ok(Json(json!({
            "success": false,
            "message": "No se pudo ejecutar la peticion, no pertenece al grupo de ADMINISTRADORES...",
        })));
    }
    let rows: Vec<Stored> = match nit {
        Some(nit) => {
            let digit = validation::nit_check_digit(nit).map(|digit| digit.to_string()).unwrap_or_default();
            sqlx::query_as("SELECT id, name, password, expiration_date, created_at, updated_at FROM certificates WHERE name = ? ORDER BY id")
                .bind(format!("{nit}{digit}.p12"))
                .fetch_all(&platform.database)
                .await?
        }
        None => {
            sqlx::query_as("SELECT id, name, password, expiration_date, created_at, updated_at FROM certificates ORDER BY id LIMIT 1000")
                .fetch_all(&platform.database)
                .await?
        }
    };
    Ok(Json(
        json!({"success": true, "certificates": rows.iter().map(Stored::json).collect::<Vec<_>>()}),
    ))
}

pub async fn listing(
    State(platform): State<Platform>,
    tenant: Tenant,
) -> Result<Json<Value>, Failure> {
    certificates(&platform, &tenant, None).await
}

pub async fn listing_for(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Failure> {
    certificates(&platform, &tenant, Some(&nit)).await
}

pub async fn openssl(_: Tenant) -> Json<Value> {
    Json(json!({
        "success": true,
        "message": "Los certificados PKCS#12, incluidos los heredados, se leen localmente sin OpenSSL ni servicios externos.",
    }))
}
