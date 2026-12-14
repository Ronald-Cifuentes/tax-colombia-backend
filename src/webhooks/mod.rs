use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::routing::{delete, get};
use axum::{Json, Router};
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{FromRow, MySqlPool};
use tokio::sync::Notify;

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{Tenant, moment};
use crate::secrets::Vault;
use crate::validation::{self, Errors, Lookup, Rules};
use crate::{access, outbound};

#[cfg(test)]
mod tests;

const MAX_ATTEMPTS: u32 = 8;
const BATCH: u32 = 50;
const LEASE_MINUTES: i64 = 5;
const POLL: Duration = Duration::from_secs(30);
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(15);
const SUBSCRIPTIONS_PER_COMPANY: i64 = 10;
pub const STATE_CHANGED: &str = "document.state_changed";

#[derive(Clone)]
pub struct Dispatcher {
    database: MySqlPool,
    wake: Arc<Notify>,
    vault: Arc<Vault>,
}

#[derive(FromRow)]
struct Subscription {
    id: u64,
    url: String,
    active: bool,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl Subscription {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "url": self.url,
            "active": self.active,
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }
}

#[derive(FromRow)]
struct Due {
    id: u64,
    event: String,
    payload: String,
    attempts: u32,
    url: String,
    secret: String,
}

pub fn reported(round: Result<(), sqlx::Error>) {
    if let Err(error) = round {
        tracing::warn!(%error, "webhook delivery round failed");
    }
}

impl Dispatcher {
    #[must_use]
    pub fn start(database: MySqlPool, private_targets: bool, vault: Arc<Vault>) -> Self {
        let dispatcher = Self {
            database,
            wake: Arc::new(Notify::new()),
            vault,
        };
        let worker = dispatcher.clone();
        tokio::spawn(async move {
            loop {
                reported(worker.deliver_due(private_targets).await);
                let _ = tokio::time::timeout(POLL, worker.wake.notified()).await;
            }
        });
        dispatcher
    }

    pub async fn notify(
        &self,
        company_id: u64,
        event: &str,
        data: Value,
    ) -> Result<(), sqlx::Error> {
        let now = colombian_time::now();
        let payload =
            json!({"event": event, "created_at": colombian_time::serialized(now), "data": data})
                .to_string();
        let inserted = sqlx::query(
            "INSERT INTO webhook_deliveries (webhook_id, event, payload, attempts, next_attempt_at, created_at) \
             SELECT id, ?, ?, 0, ?, ? FROM webhooks WHERE company_id = ? AND active = 1",
        )
        .bind(event)
        .bind(payload)
        .bind(now)
        .bind(now)
        .bind(company_id)
        .execute(&self.database)
        .await?;
        if inserted.rows_affected() > 0 {
            self.wake.notify_one();
        }
        Ok(())
    }

    async fn deliver_due(&self, private_targets: bool) -> Result<(), sqlx::Error> {
        let now = colombian_time::now();
        let mut transaction = self.database.begin().await?;
        let due: Vec<Due> = sqlx::query_as(
            "SELECT d.id, d.event, d.payload, d.attempts, w.url, w.secret FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id \
             WHERE d.delivered_at IS NULL AND d.attempts < ? AND d.next_attempt_at <= ? AND w.active = 1 ORDER BY d.next_attempt_at \
             LIMIT ? FOR UPDATE SKIP LOCKED",
        )
        .bind(MAX_ATTEMPTS)
        .bind(now)
        .bind(BATCH)
        .fetch_all(&mut *transaction)
        .await?;
        for delivery in &due {
            sqlx::query("UPDATE webhook_deliveries SET next_attempt_at = ? WHERE id = ?")
                .bind(now + TimeDelta::minutes(LEASE_MINUTES))
                .bind(delivery.id)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        for delivery in due {
            let secret = self.vault.open(&delivery.secret).unwrap_or_default();
            let outcome = send(&delivery, private_targets, &secret).await;
            self.settle(&delivery, outcome).await?;
        }
        Ok(())
    }

    async fn settle(
        &self,
        delivery: &Due,
        outcome: Result<u16, String>,
    ) -> Result<(), sqlx::Error> {
        let now = colombian_time::now();
        let (status, error) = match &outcome {
            Ok(status) if (200..300).contains(status) => {
                sqlx::query("UPDATE webhook_deliveries SET delivered_at = ?, attempts = attempts + 1, last_status = ?, last_error = NULL WHERE id = ?")
                    .bind(now)
                    .bind(status)
                    .bind(delivery.id)
                    .execute(&self.database)
                    .await?;
                return Ok(());
            }
            Ok(status) => (Some(*status), format!("HTTP {status}")),
            Err(error) => (None, error.chars().take(500).collect()),
        };
        sqlx::query("UPDATE webhook_deliveries SET attempts = attempts + 1, last_status = ?, last_error = ?, next_attempt_at = ? WHERE id = ?")
            .bind(status)
            .bind(error)
            .bind(retry_at(now, delivery.attempts + 1))
            .bind(delivery.id)
            .execute(&self.database)
            .await?;
        Ok(())
    }
}

#[must_use]
pub fn retry_at(now: NaiveDateTime, attempts: u32) -> NaiveDateTime {
    now + TimeDelta::seconds(30 * 2_i64.pow(attempts.min(10)))
}

#[must_use]
pub fn signature(secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts keys of any length");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

async fn send(delivery: &Due, private_targets: bool, secret: &str) -> Result<u16, String> {
    let (client, url) = outbound::client(&delivery.url, private_targets, DELIVERY_TIMEOUT).await?;
    let timestamp = Utc::now().timestamp();
    let response = client
        .post(url)
        .header("content-type", "application/json")
        .header("x-dian-event", &delivery.event)
        .header("x-dian-delivery", delivery.id)
        .header(
            "x-dian-signature",
            format!(
                "t={timestamp},v1={}",
                signature(secret, timestamp, &delivery.payload)
            ),
        )
        .body(delivery.payload.clone())
        .send()
        .await
        .map_err(|error| error.to_string())?;
    Ok(response.status().as_u16())
}

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/webhooks", get(list).post(subscribe))
        .route("/ubl2.1/webhooks/{id}", delete(unsubscribe))
}

async fn subscriptions(
    database: &MySqlPool,
    company_id: u64,
) -> Result<Vec<Subscription>, sqlx::Error> {
    sqlx::query_as("SELECT id, url, active, created_at, updated_at FROM webhooks WHERE company_id = ? ORDER BY id")
        .bind(company_id)
        .fetch_all(database)
        .await
}

async fn list(State(platform): State<Platform>, tenant: Tenant) -> Result<Json<Value>, Failure> {
    let webhooks = subscriptions(&platform.database, tenant.company.id).await?;
    Ok(Json(
        json!({"success": true, "webhooks": webhooks.iter().map(Subscription::json).collect::<Vec<_>>()}),
    ))
}

async fn subscribe(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse("url required|string|url|max:2048", &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let url = data["url"].as_str().unwrap_or_default();
    if !url.starts_with("https://") && !platform.settings.private_targets {
        return Err(Errors::single("url", "El campo url debe usar https.").into());
    }
    if subscriptions(&platform.database, tenant.company.id)
        .await?
        .len()
        >= usize::try_from(SUBSCRIPTIONS_PER_COMPANY).unwrap_or_default()
    {
        return Err(Errors::single(
            "url",
            "La empresa alcanzó el máximo de webhooks permitidos.",
        )
        .into());
    }
    let secret = access::random_secret();
    let sealed = platform.vault.seal(&secret);
    let now = colombian_time::now();
    let id = sqlx::query("INSERT INTO webhooks (company_id, url, secret, active, created_at, updated_at) VALUES (?, ?, ?, 1, ?, ?)")
        .bind(tenant.company.id)
        .bind(url)
        .bind(&sealed)
        .bind(now)
        .bind(now)
        .execute(&platform.database)
        .await?
        .last_insert_id();
    let created = subscriptions(&platform.database, tenant.company.id)
        .await?
        .into_iter()
        .find(|webhook| webhook.id == id);
    Ok(Json(json!({
        "success": true,
        "message": "Webhook registrado con éxito",
        "webhook": created.map(|webhook| webhook.json()),
        "secret": secret,
    })))
}

async fn unsubscribe(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(id): Path<u64>,
) -> Result<Json<Value>, Failure> {
    let removed = sqlx::query("DELETE FROM webhooks WHERE id = ? AND company_id = ?")
        .bind(id)
        .bind(tenant.company.id)
        .execute(&platform.database)
        .await?;
    if removed.rows_affected() == 0 {
        return Err(Failure::NotFound("Webhook no encontrado".to_owned()));
    }
    Ok(Json(
        json!({"success": true, "message": "Webhook eliminado con éxito"}),
    ))
}
