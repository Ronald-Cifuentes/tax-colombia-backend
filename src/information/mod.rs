use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::api::{Failure, Platform};
use crate::colombian_time;
use crate::companies::Tenant;
use crate::records;

#[cfg(test)]
mod tests;

const PAGE_SIZE: u32 = 100;
const PERIOD_LIMIT: u32 = 1000;
const LISTED: [(u64, &str); 4] = [
    (1, "Factura de Venta Nacional"),
    (4, "Nota Credito"),
    (5, "Nota Debito"),
    (15, "Documento Equivalente POS"),
];
const COUNTED: [(u64, &str); 8] = [
    (1, "Factura de Venta Nacional"),
    (4, "Nota Credito"),
    (5, "Nota Debito"),
    (11, "Documento Soporte a No Obligados a Facturar"),
    (
        13,
        "Notas de Ajuste al Documento Soporte a No Obligados a Facturar",
    ),
    (15, "Documento Equivalente POS"),
    (26, "Nota Credito a Documento POS"),
    (25, "Nota Debito a Documento POS"),
];

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/information/{nit}", get(all))
        .route("/information/{nit}/{from}", get(since))
        .route("/information/{nit}/{from}/{to}", get(between))
        .route("/information/{nit}/page/{page}/page", get(page))
        .route("/total_documents/{nit}", get(totals_all))
        .route("/total_documents/{nit}/{from}", get(totals_since))
        .route("/total_documents/{nit}/{from}/{to}", get(totals_between))
}

fn own(tenant: &Tenant, nit: &str) -> Result<(), Failure> {
    if tenant.company.identification_number == nit {
        Ok(())
    } else {
        Err(Failure::Forbidden(
            "Solo puede consultar la información de la empresa asociada a su token.".to_owned(),
        ))
    }
}

fn period(from: Option<String>, to: Option<String>) -> (String, String) {
    match (from, to) {
        (Some(from), Some(to)) => (from, to),
        (Some(day), None) | (None, Some(day)) => (day.clone(), day),
        (None, None) => ("1900-01-01".to_owned(), "2100-01-01".to_owned()),
    }
}

#[must_use]
pub fn document(mut row: Value) -> Value {
    for field in ["client", "taxes"] {
        if let Some(parsed) = row[field]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            row[field] = parsed;
        }
    }
    if let Some(issued) = row["date_issue"]
        .as_str()
        .and_then(|text| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok())
    {
        row["date_issue"] = Value::String(colombian_time::serialized(issued));
    }
    row
}

async fn documents(
    database: &MySqlPool,
    nit: &str,
    kind: u64,
    from: &str,
    to: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    Ok(sqlx::query(
        "SELECT * FROM documents WHERE state_document_id = 1 AND identification_number = ? AND type_document_id = ? AND DATE(date_issue) >= ? \
         AND DATE(date_issue) <= ? ORDER BY id LIMIT ?",
    )
    .bind(nit)
    .bind(kind)
    .bind(from)
    .bind(to)
    .bind(PERIOD_LIMIT)
    .fetch_all(database)
    .await?
    .iter()
    .map(|row| document(records::json(row)))
    .collect())
}

async fn listing(
    platform: Platform,
    tenant: Tenant,
    nit: String,
    from: Option<String>,
    to: Option<String>,
) -> Result<Json<Value>, Failure> {
    own(&tenant, &nit)?;
    let (from, to) = period(from, to);
    let mut data = Vec::with_capacity(LISTED.len());
    for (kind, name) in LISTED {
        let documents = documents(&platform.database, &nit, kind, &from, &to).await?;
        data.push(json!({"type_document_id": kind, "name": name, "count": documents.len(), "documents": documents}));
    }
    Ok(Json(
        json!({"success": true, "message": "NIT Encontrado", "data": data, "company": tenant.user.name}),
    ))
}

async fn all(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Failure> {
    listing(platform, tenant, nit, None, None).await
}

async fn since(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, from)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    listing(platform, tenant, nit, Some(from), None).await
}

async fn between(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, from, to)): Path<(String, String, String)>,
) -> Result<Json<Value>, Failure> {
    listing(platform, tenant, nit, Some(from), Some(to)).await
}

async fn page(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, page)): Path<(String, i64)>,
) -> Result<Json<Value>, Failure> {
    own(&tenant, &nit)?;
    let offset = u64::try_from(page.max(1) - 1).unwrap_or_default() * u64::from(PAGE_SIZE);
    let mut data = Vec::with_capacity(LISTED.len());
    for (kind, name) in LISTED {
        let documents: Vec<Value> = sqlx::query("SELECT * FROM documents WHERE state_document_id = 1 AND identification_number = ? AND type_document_id = ? ORDER BY created_at, id LIMIT ? OFFSET ?")
            .bind(&nit)
            .bind(kind)
            .bind(PAGE_SIZE)
            .bind(offset)
            .fetch_all(&platform.database)
            .await?
            .iter()
            .map(|row| document(records::json(row)))
            .collect();
        data.push(json!({"name": name, "count": documents.len(), "documents": documents}));
    }
    Ok(Json(
        json!({"success": true, "message": "NIT Encontrado", "data": data, "company": tenant.user.name}),
    ))
}

async fn totals(
    platform: Platform,
    tenant: Tenant,
    nit: String,
    from: Option<String>,
    to: Option<String>,
) -> Result<Json<Value>, Failure> {
    own(&tenant, &nit)?;
    let (from, to) = period(from, to);
    let mut data = Vec::with_capacity(COUNTED.len());
    for (kind, name) in COUNTED {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM documents WHERE state_document_id = 1 AND identification_number = ? AND type_document_id = ? AND date_issue >= ? AND date_issue <= ?",
        )
        .bind(&nit)
        .bind(kind)
        .bind(&from)
        .bind(&to)
        .fetch_one(&platform.database)
        .await?;
        data.push(json!({"name": name, "count": count}));
    }
    Ok(Json(
        json!({"success": true, "message": "NIT Encontrado", "data": data, "company": tenant.user.name}),
    ))
}

async fn totals_all(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Failure> {
    totals(platform, tenant, nit, None, None).await
}

async fn totals_since(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, from)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    totals(platform, tenant, nit, Some(from), None).await
}

async fn totals_between(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, from, to)): Path<(String, String, String)>,
) -> Result<Json<Value>, Failure> {
    totals(platform, tenant, nit, Some(from), Some(to)).await
}
