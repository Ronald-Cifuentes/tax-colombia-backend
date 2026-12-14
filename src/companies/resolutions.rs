use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Company, Tenant, moment};
use crate::api::{Body, Failure, Platform, retried};
use crate::colombian_time;
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
delete_all_type_resolutions nullable|boolean
type_document_id required|exists:type_documents,id
prefix nullable|string|max:4
resolution nullable|required_if:type_document_id,=,1|string
resolution_date nullable|required_if:type_document_id,=,1|date_format:Y-m-d
technical_key nullable|required_if:type_document_id,=,1|string
from required|integer
to required|integer|min:{minimum}
date_from nullable|required_if:type_document_id,=,1|date_format:Y-m-d
date_to nullable|required_if:type_document_id,=,1|date_format:Y-m-d|after:date_from
";

#[derive(Debug, Clone, FromRow)]
pub struct NumberingRange {
    pub id: u64,
    pub type_document_id: u64,
    pub type_environment_id: Option<u64>,
    pub prefix: Option<String>,
    pub resolution: Option<String>,
    pub resolution_date: Option<NaiveDate>,
    pub technical_key: Option<String>,
    pub from: i64,
    pub to: i64,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "SELECT id, type_document_id, type_environment_id, prefix, resolution, resolution_date, technical_key, `from`, `to`, \
     date_from, date_to, created_at, updated_at FROM resolutions WHERE company_id = ?";

impl NumberingRange {
    #[must_use]
    pub fn consecutive(&self, number: i64) -> String {
        format!("{}{number}", self.prefix.as_deref().unwrap_or_default())
    }

    #[must_use]
    pub fn json(&self, number: Option<i64>) -> Value {
        let number = number.unwrap_or(self.from);
        json!({
            "id": self.id,
            "type_document_id": self.type_document_id,
            "prefix": self.prefix,
            "resolution": self.resolution,
            "resolution_date": self.resolution_date.map(|date| date.to_string()),
            "technical_key": self.technical_key,
            "from": self.from,
            "to": self.to,
            "date_from": self.date_from.map(|date| date.to_string()),
            "date_to": self.date_to.map(|date| date.to_string()),
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
            "type_environment_id": self.type_environment_id,
            "number": number,
            "next_consecutive": self.consecutive(number),
        })
    }

    #[must_use]
    pub fn listed(&self) -> Value {
        let mut value = self.json(None);
        value["type_document"] = dian::catalog::type_documents().get(u32::try_from(self.type_document_id).unwrap_or_default()).map_or(
            Value::Null,
            |kind| json!({"id": kind.id, "name": kind.name, "code": kind.code, "cufe_algorithm": kind.algorithm, "prefix": kind.prefix}),
        );
        value
    }
}

pub async fn of_company(
    database: &MySqlPool,
    company_id: u64,
) -> Result<Vec<NumberingRange>, sqlx::Error> {
    sqlx::query_as(COLUMNS)
        .bind(company_id)
        .fetch_all(database)
        .await
}

fn integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

pub async fn store(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    let minimum = data
        .get("from")
        .and_then(integer)
        .map_or(1, |from| from + 1)
        .to_string();
    let rules = Rules::parse(RULES, &[("minimum", Some(&minimum))]);
    validation::validate(
        &data,
        &rules,
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let company = &tenant.company;
    let text = |field: &str| data.get(field).and_then(Value::as_str).map(str::to_owned);
    let whole = |field: &str| data.get(field).and_then(integer).unwrap_or_default();
    let type_document_id = u64::try_from(whole("type_document_id")).unwrap_or_default();
    let environment = company.environment_for(type_document_id);
    let id = retried(|| async {
        let mut transaction = platform.database.begin().await?;
        if data
            .get("delete_all_type_resolutions")
            .is_some_and(|flag| flag == &json!(true) || flag == &json!(1) || flag == &json!("1"))
        {
            sqlx::query("DELETE FROM resolutions WHERE company_id = ? AND type_document_id = ? AND type_environment_id = ?")
                .bind(company.id)
                .bind(type_document_id)
                .bind(environment)
                .execute(&mut *transaction)
                .await?;
        }
        let existing: Option<u64> = sqlx::query_scalar(
            "SELECT id FROM resolutions WHERE company_id = ? AND type_document_id = ? AND resolution <=> ? AND prefix <=> ? \
             AND type_environment_id <=> ? LIMIT 1",
        )
        .bind(company.id)
        .bind(type_document_id)
        .bind(text("resolution"))
        .bind(text("prefix"))
        .bind(environment)
        .fetch_optional(&mut *transaction)
        .await?;
        let now = colombian_time::now();
        let id = match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE resolutions SET resolution_date = ?, technical_key = ?, `from` = ?, `to` = ?, date_from = ?, date_to = ?, updated_at = ? WHERE id = ?",
                )
                .bind(text("resolution_date"))
                .bind(text("technical_key"))
                .bind(whole("from"))
                .bind(whole("to"))
                .bind(text("date_from"))
                .bind(text("date_to"))
                .bind(now)
                .bind(id)
                .execute(&mut *transaction)
                .await?;
                id
            }
            None => sqlx::query(
                "INSERT INTO resolutions (company_id, type_document_id, type_environment_id, prefix, resolution, resolution_date, technical_key, \
                 `from`, `to`, date_from, date_to, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(company.id)
            .bind(type_document_id)
            .bind(environment)
            .bind(text("prefix"))
            .bind(text("resolution"))
            .bind(text("resolution_date"))
            .bind(text("technical_key"))
            .bind(whole("from"))
            .bind(whole("to"))
            .bind(text("date_from"))
            .bind(text("date_to"))
            .bind(now)
            .bind(now)
            .execute(&mut *transaction)
            .await?
            .last_insert_id(),
        };
        transaction.commit().await?;

        Ok(id)
    })
    .await?;
    let resolution = of_company(&platform.database, company.id)
        .await?
        .into_iter()
        .find(|resolution| resolution.id == id);
    Ok(Json(json!({
        "success": true,
        "message": "Resolución creada/actualizada con éxito",
        "resolution": resolution.map(|resolution| resolution.json(None)),
    })))
}

async fn table(
    platform: &Platform,
    tenant: &Tenant,
    nit: Option<String>,
    type_document_id: Option<String>,
) -> Result<Json<Value>, Failure> {
    let own: &Company = &tenant.company;
    if nit
        .as_deref()
        .is_some_and(|nit| nit != own.identification_number)
    {
        return Ok(Json(json!({"resolutions": []})));
    }
    let wanted = type_document_id.and_then(|id| id.parse::<u64>().ok());
    let resolutions: Vec<Value> = of_company(&platform.database, own.id)
        .await?
        .iter()
        .filter(|resolution| {
            wanted.is_none_or(|kind| {
                resolution.type_document_id == kind
                    && resolution.type_environment_id == Some(own.environment_for(kind))
            })
        })
        .map(NumberingRange::listed)
        .collect();
    Ok(Json(json!({"resolutions": resolutions})))
}

pub async fn table_all(
    State(platform): State<Platform>,
    tenant: Tenant,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Failure> {
    table(
        &platform,
        &tenant,
        query.get("identification_number").cloned(),
        query.get("type_document_id").cloned(),
    )
    .await
}

pub async fn table_for(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Failure> {
    table(
        &platform,
        &tenant,
        Some(nit),
        query.get("type_document_id").cloned(),
    )
    .await
}

pub async fn table_for_type(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, kind)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    table(&platform, &tenant, Some(nit), Some(kind)).await
}

const INITIAL_RULES: &str = "
identification_number required|numeric|digits_between:1,15
type_document_id required|exists:type_documents,id
prefix nullable|string|max:4
number required|integer
";

pub async fn initial_document(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse(INITIAL_RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let field = |name: &str| data.get(name).and_then(crate::documents::text);
    if field("identification_number").as_deref()
        != Some(tenant.company.identification_number.as_str())
    {
        return Err(Failure::Forbidden(
            "Solo puede configurar documentos de la empresa asociada a su token.".to_owned(),
        ));
    }
    let type_document_id = field("type_document_id")
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or_default();
    let prefix = field("prefix");
    let number = field("number").unwrap_or_default();
    let now = colombian_time::now();
    let updated = sqlx::query(
        "UPDATE documents SET number = ?, state_document_id = 1, customer = '222222222222', xml = 'INITIAL_NUMBER.XML', client_id = '222222222222', \
         client = '[]', currency_id = 35, sale = 0, total_discount = 0, taxes = '[]', total_tax = 0, subtotal = 0, total = 0, version_ubl_id = 2, \
         ambient_id = 2, request_api = '[]', pdf = 'INITIAL_NUMBER.PDF', date_issue = ?, updated_at = ? WHERE identification_number = ? \
         AND type_document_id = ? AND prefix <=> ? AND cufe = 'cufe-initial-number'",
    )
    .bind(&number)
    .bind(now)
    .bind(now)
    .bind(&tenant.company.identification_number)
    .bind(type_document_id)
    .bind(&prefix)
    .execute(&platform.database)
    .await?;
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO documents (number, state_document_id, customer, xml, client_id, client, currency_id, sale, total_discount, taxes, total_tax, \
             subtotal, total, version_ubl_id, ambient_id, request_api, pdf, date_issue, created_at, updated_at, identification_number, type_document_id, \
             prefix, cufe) VALUES (?, 1, '222222222222', 'INITIAL_NUMBER.XML', '222222222222', '[]', 35, 0, 0, '[]', 0, 0, 0, 2, 2, '[]', \
             'INITIAL_NUMBER.PDF', ?, ?, ?, ?, ?, ?, 'cufe-initial-number')",
        )
        .bind(&number)
        .bind(now)
        .bind(now)
        .bind(now)
        .bind(&tenant.company.identification_number)
        .bind(type_document_id)
        .bind(&prefix)
        .execute(&platform.database)
        .await?;
    }
    Ok(Json(
        json!({"success": true, "message": "Documento Inicial creado/actualizado con éxito", "number": data["number"]}),
    ))
}
