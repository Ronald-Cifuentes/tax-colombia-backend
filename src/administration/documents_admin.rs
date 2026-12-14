use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use dian::catalog;
use dian_transmission::GetStatus;
use serde_json::{Value, json};
use sqlx::Row;

use super::{Administrator, Refusal, managed, page_of, paginated};
use crate::api::Platform;
use crate::dian_gateway::envelope_json;
use crate::documents::id;
use crate::inquiries;
use crate::records;
use crate::storage::Location;

macro_rules! issued_filter {
    () => {
        "FROM documents WHERE identification_number = ? AND (? = 'all' OR (? = 'invoice' AND type_document_id BETWEEN 1 AND 5) \
         OR (? = 'support' AND type_document_id IN (11, 13))) AND (? <> 'number' OR number LIKE ?) AND (? <> 'prefix' OR prefix = ?) \
         AND (? <> 'client' OR client LIKE ?) AND (? <> 'date' OR DATE(date_issue) BETWEEN ? AND ?) AND (? <> 'type' OR type_document_id = ?) \
         AND (? <> 'state' OR state_document_id = ?) AND (? <> 'ambient' OR ambient_id = ?)"
    };
}

macro_rules! received_filter {
    () => {
        "FROM received_documents WHERE customer = ? AND deleted_at IS NULL AND (? <> 'number' OR number LIKE ?) AND (? <> 'prefix' OR prefix = ?) \
         AND (? <> 'nit' OR identification_number = ?) AND (? <> 'name' OR name_seller LIKE ?) AND (? <> 'date' OR DATE(date_issue) BETWEEN ? AND ?)"
    };
}

struct Search {
    field: String,
    term: String,
    until: String,
    page: u64,
}

impl Search {
    fn of(query: &HashMap<String, String>) -> Self {
        let value = |name: &str| query.get(name).cloned().unwrap_or_default();
        let field = value("search_field");
        let term = match (field.as_str(), value("search").as_str()) {
            ("state", "si") | ("ambient", "prod") => "1".to_owned(),
            ("state", "no") => "0".to_owned(),
            ("ambient", "hab") => "2".to_owned(),
            (_, term) => term.to_owned(),
        };
        Self {
            field,
            term,
            until: value("search_to"),
            page: page_of(query),
        }
    }

    fn offset(&self) -> u64 {
        (self.page - 1) * 20
    }

    fn like(&self) -> String {
        format!("%{}%", self.term)
    }

    fn until(&self) -> &str {
        if self.until.is_empty() {
            &self.term
        } else {
            &self.until
        }
    }
}

fn amount(value: &Value) -> String {
    format!(
        "{:.2}",
        crate::validation::numeric(value).unwrap_or_default()
    )
}

fn parsed(value: &Value) -> Value {
    value
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null)
}

fn issued_item(mut row: Value) -> Value {
    let kind = row["type_document_id"].as_u64().unwrap_or_default();
    let client = parsed(&row["client"]);
    let identification_kind = client["type_document_identification_id"]
        .as_u64()
        .and_then(|kind| catalog::type_document_identifications().get(id(kind)))
        .map(|kind| kind.name);
    row["type_document"] =
        json!({"id": kind, "name": catalog::type_documents().get(id(kind)).map(|kind| kind.name)});
    row["client"] = json!({"name": client["name"], "identification_number": client["identification_number"], "dv": client["dv"], "type_document_identification_name": identification_kind});
    for field in ["total_tax", "subtotal", "total"] {
        row[field] = json!(amount(&row[field]));
    }
    for field in ["response_dian", "request_api"] {
        row[field] = parsed(&row[field]);
    }
    row
}

type Statement<'q> = sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>;

fn issued_filters<'q>(
    statement: Statement<'q>,
    nit: &'q str,
    scope: &'q str,
    search: &'q Search,
) -> Statement<'q> {
    let field = search.field.as_str();
    let term = search.term.as_str();
    statement
        .bind(nit)
        .bind(scope)
        .bind(scope)
        .bind(scope)
        .bind(field)
        .bind(search.like())
        .bind(field)
        .bind(term)
        .bind(field)
        .bind(search.like())
        .bind(field)
        .bind(term)
        .bind(search.until())
        .bind(field)
        .bind(term)
        .bind(field)
        .bind(term)
        .bind(field)
        .bind(term)
}

fn received_filters<'q>(
    statement: Statement<'q>,
    nit: &'q str,
    search: &'q Search,
) -> Statement<'q> {
    let field = search.field.as_str();
    statement
        .bind(nit)
        .bind(field)
        .bind(search.like())
        .bind(field)
        .bind(search.term.as_str())
        .bind(field)
        .bind(search.term.as_str())
        .bind(field)
        .bind(search.like())
        .bind(field)
        .bind(search.term.as_str())
        .bind(search.until())
}

pub async fn issued(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let nit = tenant.company.identification_number.as_str();
    let scope = query
        .get("scope")
        .cloned()
        .unwrap_or_else(|| "all".to_owned());
    let search = Search::of(&query);
    let counted = issued_filters(
        sqlx::query(concat!("SELECT COUNT(*) ", issued_filter!())),
        nit,
        &scope,
        &search,
    )
    .fetch_one(&platform.database)
    .await?;
    let total: i64 = counted.try_get(0)?;
    let listing = sqlx::query(concat!(
        "SELECT id, identification_number, prefix, number, DATE_FORMAT(date_issue, '%Y-%m-%d %H:%i:%s') AS date_issue, ambient_id, state_document_id, \
         type_document_id, client, total_tax, subtotal, total, xml, pdf, cufe, response_dian, request_api ",
        issued_filter!(),
        " ORDER BY id DESC LIMIT 20 OFFSET ?"
    ));
    let rows = issued_filters(listing, nit, &scope, &search)
        .bind(search.offset())
        .fetch_all(&platform.database)
        .await?;
    Ok(Json(paginated(
        rows.iter().map(records::json).map(issued_item).collect(),
        total,
        search.page,
    )))
}

pub async fn received(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let nit = tenant.company.identification_number.as_str();
    let search = Search::of(&query);
    let counted = received_filters(
        sqlx::query(concat!("SELECT COUNT(*) ", received_filter!())),
        nit,
        &search,
    )
    .fetch_one(&platform.database)
    .await?;
    let total: i64 = counted.try_get(0)?;
    let listing = sqlx::query(concat!(
        "SELECT id, type_document_id, DATE_FORMAT(date_issue, '%Y-%m-%d %H:%i:%s') AS date_issue, identification_number, dv, name_seller, prefix, number, \
         total_tax, total, xml, pdf, cufe, acu_recibo, rec_bienes, aceptacion, rechazo ",
        received_filter!(),
        " ORDER BY id DESC LIMIT 20 OFFSET ?"
    ));
    let rows = received_filters(listing, nit, &search)
        .bind(search.offset())
        .fetch_all(&platform.database)
        .await?;
    Ok(Json(paginated(
        rows.iter().map(records::json).map(received_item).collect(),
        total,
        search.page,
    )))
}

#[must_use]
pub fn received_item(mut row: Value) -> Value {
    let kind = row["type_document_id"].as_u64().unwrap_or_default();
    row["type_document_name"] = json!(
        catalog::type_documents()
            .get(id(kind))
            .map(|kind| kind.name)
    );
    for field in ["total_tax", "total"] {
        row[field] = json!(amount(&row[field]));
    }
    row
}

pub async fn status(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((nit, cufe)): Path<(String, String)>,
) -> Result<Response, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let inquiry = match inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let environment = tenant.company.type_environment_id;
    Ok(
        match inquiries::ask(
            &platform,
            &tenant,
            &inquiry,
            &GetStatus { track_id: &cufe },
            environment,
            None,
        )
        .await?
        {
            Ok(answer) => Json(envelope_json(&answer)).into_response(),
            Err(refusal) => refusal,
        },
    )
}

pub async fn accept(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(document): Path<u64>,
) -> Result<Json<Value>, Refusal> {
    let owner: Option<String> =
        sqlx::query_scalar("SELECT identification_number FROM documents WHERE id = ?")
            .bind(document)
            .fetch_optional(&platform.database)
            .await?;
    let tenant = managed(&platform, &administrator, &owner.unwrap_or_default()).await?;
    sqlx::query("UPDATE documents SET state_document_id = 1, updated_at = ? WHERE id = ?")
        .bind(crate::colombian_time::now())
        .bind(document)
        .execute(&platform.database)
        .await?;
    let event = json!({"document_id": document, "state_document_id": 1});
    platform
        .webhooks
        .notify(tenant.company.id, crate::webhooks::STATE_CHANGED, event)
        .await?;
    Ok(Json(json!({"success": true})))
}

pub async fn records(
    State(platform): State<Platform>,
    administrator: Administrator,
) -> Result<Json<Value>, Refusal> {
    let nit = administrator
        .company
        .as_ref()
        .map(|company| company.identification_number.clone())
        .unwrap_or_default();
    let rows = sqlx::query(
        "SELECT id AS `key`, number, client, currency_id, DATE_FORMAT(date_issue, '%Y-%m-%d') AS date, sale, total_discount, total_tax, subtotal, total, \
         xml, pdf FROM documents WHERE identification_number = ? ORDER BY id DESC LIMIT 1000",
    )
    .bind(nit)
    .fetch_all(&platform.database)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(records::json)
        .map(|mut row| {
            row["client"] = parsed(&row["client"])["name"].clone();
            row["currency"] = json!(
                row["currency_id"]
                    .as_u64()
                    .and_then(|currency| catalog::type_currencies().get(id(currency)))
                    .map(|currency| currency.code)
            );
            row
        })
        .collect();
    Ok(Json(json!({"data": data})))
}

pub async fn download(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((kind, file)): Path<(String, String)>,
) -> Result<Response, Refusal> {
    let nit = administrator
        .company
        .as_ref()
        .map(|company| company.identification_number.clone())
        .unwrap_or_default();
    let matching = file
        .rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case(&kind));
    let stored = if matching {
        platform
            .storage
            .read_optional(Location::public(&nit, &file))
            .await?
    } else {
        None
    };
    let bytes =
        stored.ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "Archivo no encontrado."))?;
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{file}\""))
        .unwrap_or(HeaderValue::from_static("attachment"));
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(crate::downloads::media_type(&file)),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}
