use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use dian::catalog;
use serde_json::{Value, json};

use super::{Administrator, Refusal, managed, page_of, paginated};
use crate::api::{Body, Platform};
use crate::colombian_time;
use crate::documents::{id, text};
use crate::records;
use crate::validation::{self, Lookup, Rules};

const COMPLETE: &str = "
type_document_id required|exists:type_documents,id
prefix nullable|string|max:4
resolution required|string
resolution_date required|date_format:Y-m-d
technical_key required|string
from required|integer
to required|integer
date_from required|date_format:Y-m-d
date_to required|date_format:Y-m-d
";

const SIMPLIFIED: &str = "
type_document_id required|exists:type_documents,id
prefix nullable|string|max:4
from required|integer
to required|integer
";

fn rules(data: &Value) -> Rules {
    let code = text(&data["type_document_id"])
        .and_then(|kind| kind.parse().ok())
        .and_then(|kind| catalog::type_documents().get(kind))
        .map_or("", |kind| kind.code);
    Rules::parse(
        if matches!(code, "91" | "92" | "93" | "94") {
            SIMPLIFIED
        } else {
            COMPLETE
        },
        &[],
    )
}

fn item(mut row: Value) -> Value {
    let kind = row["type_document_id"].as_u64().unwrap_or_default();
    row["type_document"] = json!(
        catalog::type_documents()
            .get(id(kind))
            .map(|kind| json!({"name": kind.name, "code": kind.code}))
    );
    row
}

pub async fn list(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let kinds = query.get("type_document_ids").cloned().unwrap_or_default();
    let page = page_of(&query);
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM resolutions WHERE company_id = ? AND (? = '' OR FIND_IN_SET(type_document_id, ?))")
        .bind(tenant.company.id)
        .bind(&kinds)
        .bind(&kinds)
        .fetch_one(&platform.database)
        .await?;
    let rows = sqlx::query(
        "SELECT id, type_document_id, prefix, resolution, DATE_FORMAT(resolution_date, '%Y-%m-%d') AS resolution_date, technical_key, `from`, `to`, \
         DATE_FORMAT(date_from, '%Y-%m-%d') AS date_from, DATE_FORMAT(date_to, '%Y-%m-%d') AS date_to, type_environment_id FROM resolutions \
         WHERE company_id = ? AND (? = '' OR FIND_IN_SET(type_document_id, ?)) ORDER BY id LIMIT 20 OFFSET ?",
    )
    .bind(tenant.company.id)
    .bind(&kinds)
    .bind(&kinds)
    .bind((page - 1) * 20)
    .fetch_all(&platform.database)
    .await?;
    Ok(Json(paginated(
        rows.iter().map(records::json).map(item).collect(),
        total,
        page,
    )))
}

pub async fn create(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Body(data): Body,
) -> Result<(StatusCode, Json<Value>), Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    validation::validate(
        &data,
        &rules(&data),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let field = |name: &str| text(&data[name]);
    let kind = field("type_document_id")
        .and_then(|kind| kind.parse::<u64>().ok())
        .unwrap_or_default();
    let now = colombian_time::now();
    sqlx::query(
        "INSERT INTO resolutions (company_id, type_document_id, type_environment_id, prefix, resolution, resolution_date, technical_key, `from`, `to`, \
         date_from, date_to, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(tenant.company.id)
    .bind(kind)
    .bind(tenant.company.environment_for(kind))
    .bind(field("prefix"))
    .bind(field("resolution"))
    .bind(field("resolution_date"))
    .bind(field("technical_key"))
    .bind(field("from"))
    .bind(field("to"))
    .bind(field("date_from"))
    .bind(field("date_to"))
    .bind(now)
    .bind(now)
    .execute(&platform.database)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"success": true, "message": "Resolución creada exitosamente."})),
    ))
}

pub async fn update(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((nit, resolution)): Path<(String, u64)>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    validation::validate(
        &data,
        &rules(&data),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let field = |name: &str| text(&data[name]);
    let updated = sqlx::query(
        "UPDATE resolutions SET type_document_id = ?, resolution = ?, resolution_date = ?, technical_key = ?, `from` = ?, `to` = ?, date_from = ?, \
         date_to = ?, updated_at = ? WHERE id = ? AND company_id = ?",
    )
    .bind(field("type_document_id"))
    .bind(field("resolution"))
    .bind(field("resolution_date"))
    .bind(field("technical_key"))
    .bind(field("from"))
    .bind(field("to"))
    .bind(field("date_from"))
    .bind(field("date_to"))
    .bind(colombian_time::now())
    .bind(resolution)
    .bind(tenant.company.id)
    .execute(&platform.database)
    .await?;
    (updated.rows_affected() == 1)
        .then_some(())
        .ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "Resolución no encontrada."))?;
    Ok(Json(
        json!({"success": true, "message": "Resolución actualizada exitosamente."}),
    ))
}

pub async fn environment(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((nit, resolution)): Path<(String, u64)>,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let kind: Option<u64> = sqlx::query_scalar("SELECT type_document_id FROM resolutions WHERE id = ? AND company_id = ? AND type_environment_id IS NULL")
        .bind(resolution)
        .bind(tenant.company.id)
        .fetch_optional(&platform.database)
        .await?;
    let kind = kind.ok_or_else(|| {
        Refusal::new(
            StatusCode::NOT_FOUND,
            "Resolución no encontrada o con ambiente asignado.",
        )
    })?;
    sqlx::query("UPDATE resolutions SET type_environment_id = ?, updated_at = ? WHERE id = ?")
        .bind(tenant.company.environment_for(kind))
        .bind(colombian_time::now())
        .bind(resolution)
        .execute(&platform.database)
        .await?;
    Ok(Json(
        json!({"success": true, "message": "Ambiente asignado a la resolución."}),
    ))
}
