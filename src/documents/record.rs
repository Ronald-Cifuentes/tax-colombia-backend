use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDateTime;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::api::{Failure, Platform};
use crate::colombian_time;
use crate::companies::{Tenant, resolutions_of};
use crate::webhooks::{Dispatcher, STATE_CHANGED};

#[derive(Debug, Clone, FromRow)]
pub struct StoredDocument {
    pub id: u64,
    pub type_document_id: u64,
    pub customer: String,
    pub prefix: Option<String>,
    pub number: String,
    pub cufe: Option<String>,
    pub pdf: Option<String>,
    pub total: f64,
    pub ambient_id: u32,
    pub date_issue: NaiveDateTime,
}

pub struct Draft<'a> {
    pub nit: &'a str,
    pub type_document_id: u64,
    pub customer: &'a str,
    pub prefix: Option<&'a str>,
    pub number: &'a str,
    pub consecutive: &'a str,
    pub signed_prefix: &'a str,
    pub client: &'a Value,
    pub taxes: &'a Value,
    pub totals: &'a Value,
    pub ambient: u64,
    pub request: &'a Value,
}

fn amount(totals: &Value, field: &str) -> f64 {
    crate::validation::numeric(&totals[field]).unwrap_or_default()
}

pub async fn insert(
    database: &MySqlPool,
    draft: &Draft<'_>,
    state: u32,
) -> Result<u64, sqlx::Error> {
    let now = colombian_time::now();
    let totals = draft.totals;
    Ok(sqlx::query(
        "INSERT INTO documents (identification_number, state_document_id, type_document_id, customer, prefix, number, xml, client_id, client, \
         currency_id, date_issue, sale, total_discount, taxes, total_tax, subtotal, total, version_ubl_id, ambient_id, request_api, pdf, created_at, \
         updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 35, ?, ?, ?, ?, ?, ?, ?, 2, ?, ?, ?, ?, ?)",
    )
    .bind(draft.nit)
    .bind(state)
    .bind(draft.type_document_id)
    .bind(draft.customer.chars().take(15).collect::<String>())
    .bind(draft.prefix)
    .bind(draft.number)
    .bind(format!("{}-{}.xml", draft.signed_prefix, draft.consecutive))
    .bind(draft.customer.chars().take(25).collect::<String>())
    .bind(draft.client.to_string())
    .bind(now)
    .bind(amount(totals, "payable_amount"))
    .bind(amount(totals, "allowance_total_amount"))
    .bind(draft.taxes.to_string())
    .bind(amount(totals, "tax_inclusive_amount") - amount(totals, "tax_exclusive_amount"))
    .bind(amount(totals, "line_extension_amount"))
    .bind(amount(totals, "payable_amount"))
    .bind(draft.ambient)
    .bind(draft.request.to_string())
    .bind(format!("{}-{}.pdf", draft.signed_prefix, draft.consecutive))
    .bind(now)
    .bind(now)
    .execute(database)
    .await?
    .last_insert_id())
}

pub async fn settle(
    database: &MySqlPool,
    id: u64,
    state: u32,
    code: &str,
    response_dian: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE documents SET state_document_id = ?, cufe = ?, response_dian = ?, updated_at = ? WHERE id = ?")
        .bind(state)
        .bind(code)
        .bind(response_dian.to_string())
        .bind(colombian_time::now())
        .bind(id)
        .execute(database)
        .await?;
    Ok(())
}

pub async fn keep_response(
    database: &MySqlPool,
    id: u64,
    response: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE documents SET response_api = ? WHERE id = ?")
        .bind(response.to_string())
        .bind(id)
        .execute(database)
        .await?;
    Ok(())
}

pub async fn mailed(database: &MySqlPool, id: u64) -> Result<(), sqlx::Error> {
    let now = colombian_time::now();
    sqlx::query("UPDATE documents SET send_email_success = 1, send_email_date_time = COALESCE(send_email_date_time, ?) WHERE id = ?")
        .bind(now)
        .bind(id)
        .execute(database)
        .await?;
    Ok(())
}

pub async fn find(
    database: &MySqlPool,
    nit: &str,
    prefix: Option<&str>,
    number: &str,
    state: u32,
) -> Result<Option<StoredDocument>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, type_document_id, customer, prefix, number, cufe, pdf, total, ambient_id, date_issue FROM documents \
         WHERE identification_number = ? AND prefix <=> ? AND number = ? AND state_document_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(nit)
        .bind(prefix)
        .bind(number)
        .bind(state)
        .fetch_optional(database)
        .await
}

pub async fn by_id(database: &MySqlPool, id: u64) -> Result<StoredDocument, sqlx::Error> {
    sqlx::query_as("SELECT id, type_document_id, customer, prefix, number, cufe, pdf, total, ambient_id, date_issue FROM documents WHERE id = ?")
        .bind(id)
        .fetch_one(database)
        .await
}

pub async fn duplicate(
    database: &MySqlPool,
    nit: &str,
    type_document_id: u64,
    prefix: Option<&str>,
    number: &str,
) -> Result<Option<StoredDocument>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, type_document_id, customer, prefix, number, cufe, pdf, total, ambient_id, date_issue FROM documents WHERE type_document_id = ? \
         AND identification_number = ? AND prefix <=> ? AND number = ? AND state_document_id = 1 ORDER BY id LIMIT 1",
    )
    .bind(type_document_id)
    .bind(nit)
    .bind(prefix)
    .bind(number)
    .fetch_optional(database)
    .await
}

pub async fn last_number(
    database: &MySqlPool,
    nit: &str,
    type_document_id: u64,
    prefix: Option<&str>,
    accepted_only: bool,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT CAST(MAX(CAST(number AS UNSIGNED)) AS SIGNED) FROM documents WHERE identification_number = ? AND type_document_id = ? \
         AND prefix <=> ? AND (state_document_id = 1 OR ? = 0)",
    )
    .bind(nit)
    .bind(type_document_id)
    .bind(prefix)
    .bind(accepted_only)
    .fetch_one(database)
    .await
}

async fn current(
    platform: &Platform,
    tenant: &Tenant,
    type_document_id: u64,
    prefix: Option<String>,
    accepted_only: bool,
) -> Result<Json<Value>, Failure> {
    let resolutions = resolutions_of(&platform.database, tenant.company.id).await?;
    let resolution = resolutions
        .iter()
        .filter(|resolution| resolution.type_document_id == type_document_id)
        .find(|resolution| {
            prefix
                .as_ref()
                .is_none_or(|prefix| resolution.prefix.as_deref() == Some(prefix.as_str()))
        });
    let Some(resolution) = resolution else {
        return Ok(Json(json!({
            "message": "No se pudo realizar la operacion..",
            "success": false,
            "Excepction": "Attempt to read property \"prefix\" on null",
        })));
    };
    let last = last_number(
        &platform.database,
        &tenant.company.identification_number,
        type_document_id,
        resolution.prefix.as_deref(),
        accepted_only,
    )
    .await?;
    Ok(Json(
        json!({"number": last.map_or(resolution.from, |number| number + 1), "success": true, "prefix": resolution.prefix}),
    ))
}

fn unprefixed(prefix: String) -> Option<String> {
    (prefix != "null").then_some(prefix)
}

pub async fn current_number(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(type_document_id): Path<u64>,
) -> Result<Json<Value>, Failure> {
    current(&platform, &tenant, type_document_id, None, true).await
}

pub async fn current_number_prefixed(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((type_document_id, prefix)): Path<(u64, String)>,
) -> Result<Json<Value>, Failure> {
    current(
        &platform,
        &tenant,
        type_document_id,
        unprefixed(prefix),
        true,
    )
    .await
}

pub async fn current_number_any_state(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((type_document_id, prefix, ignore)): Path<(u64, String, String)>,
) -> Result<Json<Value>, Failure> {
    let ignore_state = matches!(ignore.trim(), "true" | "1");
    current(
        &platform,
        &tenant,
        type_document_id,
        unprefixed(prefix),
        !ignore_state,
    )
    .await
}

pub async fn changed(
    webhooks: &Dispatcher,
    company_id: u64,
    document: &Value,
) -> Result<(), sqlx::Error> {
    webhooks
        .notify(company_id, STATE_CHANGED, document.clone())
        .await
}

pub async fn mark_accepted(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((type_document_id, number)): Path<(u64, String)>,
) -> Result<Json<Value>, Failure> {
    let pending: Option<(u64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, prefix, cufe FROM documents WHERE identification_number = ? AND type_document_id = ? AND state_document_id = 0 AND number = ? \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(&tenant.company.identification_number)
    .bind(type_document_id)
    .bind(&number)
    .fetch_optional(&platform.database)
    .await?;
    if let Some((id, prefix, cufe)) = pending {
        sqlx::query("UPDATE documents SET state_document_id = 1, updated_at = ? WHERE id = ?")
            .bind(colombian_time::now())
            .bind(id)
            .execute(&platform.database)
            .await?;
        let event = json!({"type_document_id": type_document_id, "prefix": prefix, "number": number, "cufe": cufe, "state_document_id": 1, "previous_state_document_id": 0});
        changed(&platform.webhooks, tenant.company.id, &event).await?;
    }
    Ok(Json(json!({"success": true})))
}
