use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, NaiveDateTime, Timelike, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::access::Operator;
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{self, Company, Tenant, moment, stored_moment};
use crate::validation::{self, Lookup, Rules};

#[cfg(test)]
mod tests;

const RULES: &str = "
id required|numeric|digits_between:1,3
name nullable|string|unique:type_plans,name
qty_docs_invoice required|numeric|digits_between:1,10
qty_docs_payroll required|numeric|digits_between:1,10
qty_docs_radian required|numeric|digits_between:1,10
qty_docs_ds required|numeric|digits_between:1,10
period required|numeric|in:1,2,3
state nullable|boolean
observation nullable|string
";

const LISTING_LIMIT: u32 = 1000;

#[derive(Debug, Clone, FromRow)]
pub struct Plan {
    pub id: u64,
    pub name: String,
    pub qty_docs_invoice: u64,
    pub qty_docs_payroll: u64,
    pub qty_docs_radian: u64,
    pub qty_docs_ds: u64,
    pub period: u64,
    pub state: bool,
    pub observations: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl Plan {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "qty_docs_invoice": self.qty_docs_invoice,
            "qty_docs_payroll": self.qty_docs_payroll,
            "qty_docs_radian": self.qty_docs_radian,
            "qty_docs_ds": self.qty_docs_ds,
            "period": self.period,
            "state": u8::from(self.state),
            "observations": self.observations,
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }

    async fn find(database: &MySqlPool, id: u64) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, name, qty_docs_invoice, qty_docs_payroll, qty_docs_radian, qty_docs_ds, period, state, observations, created_at, \
             updated_at FROM type_plans WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(database)
        .await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quota {
    Invoices,
    Payroll,
    Radian,
    SupportDocuments,
}

impl Quota {
    fn plan_id(self, company: &Company) -> u64 {
        match self {
            Self::Invoices => company.type_plan_id,
            Self::Payroll => company.type_plan2_id,
            Self::Radian => company.type_plan3_id,
            Self::SupportDocuments => company.type_plan4_id,
        }
    }

    fn started(self, company: &Company) -> Option<NaiveDateTime> {
        match self {
            Self::Invoices => company.start_plan_date,
            Self::Payroll => company.start_plan_date2,
            Self::Radian => company.start_plan_date3,
            Self::SupportDocuments => company.start_plan_date4,
        }
    }

    fn allowance(self, plan: &Plan) -> u64 {
        match self {
            Self::Invoices => plan.qty_docs_invoice,
            Self::Payroll => plan.qty_docs_payroll,
            Self::Radian => plan.qty_docs_radian,
            Self::SupportDocuments => plan.qty_docs_ds,
        }
    }
}

pub const PLAN_INACTIVE: &str = "El plan en el que esta registrado la empresa se encuentra en el momento INACTIVO para enviar documentos electronicos...";
pub const COMPANY_INACTIVE: &str =
    "La empresa se encuentra en el momento INACTIVA para enviar documentos electronicos...";
const MONTHLY: &str = "La empresa ha llegado al limite de tiempo/documentos del plan por mensualidad, por favor renueve su membresia...";
const YEARLY: &str = "La empresa ha llegado al limite de tiempo/documentos del plan por anualidad, por favor renueve su membresia...";
const PACKAGE: &str = "La empresa ha llegado al limite de documentos del plan por paquetes, por favor renueve su membresia...";
const MIXED: &str = "La empresa ha llegado al limite de documentos del plan mixto, por favor renueve su membresia...";

#[must_use]
pub fn elapsed_months(from: NaiveDateTime, to: NaiveDateTime) -> i64 {
    let months =
        i64::from(to.year() - from.year()) * 12 + i64::from(to.month()) - i64::from(from.month());
    let earlier_in_month =
        (to.day(), to.num_seconds_from_midnight()) < (from.day(), from.num_seconds_from_midnight());
    months - i64::from(earlier_in_month)
}

#[must_use]
pub fn exhausted(period: u64, months: i64, used: u64, allowance: u64) -> Option<&'static str> {
    let documents = used >= allowance;
    match period {
        1 if months >= 1 || documents => Some(MONTHLY),
        1 | 2 if months >= 12 || documents => Some(YEARLY),
        1..=3 if documents => Some(PACKAGE),
        _ => None,
    }
}

pub async fn used(
    database: &MySqlPool,
    company: &Company,
    quota: Option<Quota>,
) -> Result<u64, sqlx::Error> {
    const DOCUMENTS: &str = "SELECT COUNT(*) FROM documents WHERE identification_number = ? AND state_document_id = 1 AND type_document_id BETWEEN 1 AND 5 AND created_at >= ?";
    const SUPPORT: &str = "SELECT COUNT(*) FROM documents WHERE identification_number = ? AND state_document_id = 1 AND type_document_id IN (11, 13) AND created_at >= ?";
    const RECEIVED: &str = "SELECT COUNT(*) FROM received_documents WHERE customer = ? AND state_document_id = 1 AND created_at >= ?";
    const ACCEPTED: &str = "SELECT COUNT(*) FROM documents WHERE identification_number = ? AND state_document_id = 1 AND aceptacion = 1 AND created_at >= ?";
    let (statements, since): (&[&'static str], Option<NaiveDateTime>) =
        match (quota, company.absolut_start_plan_date) {
            (None, absolute) => (&[DOCUMENTS, SUPPORT, RECEIVED, ACCEPTED], absolute),
            (Some(Quota::Invoices), None) => (&[DOCUMENTS], company.start_plan_date),
            (Some(Quota::Radian), None) => (&[RECEIVED, ACCEPTED], company.start_plan_date3),
            (Some(Quota::SupportDocuments), None) => (&[SUPPORT], company.start_plan_date4),
            _ => (&[], None),
        };
    let mut total = 0;
    for statement in statements.iter().filter(|_| since.is_some()) {
        let counted: i64 = sqlx::query_scalar(*statement)
            .bind(&company.identification_number)
            .bind(since)
            .fetch_one(database)
            .await?;
        total += u64::try_from(counted).unwrap_or_default();
    }
    Ok(total)
}

pub async fn refusal(
    database: &MySqlPool,
    company: &Company,
    quota: Quota,
) -> Result<Option<&'static str>, sqlx::Error> {
    let plan = Plan::find(database, quota.plan_id(company)).await?;
    if plan.as_ref().is_some_and(|plan| !plan.state) {
        return Ok(Some(PLAN_INACTIVE));
    }
    if !company.state {
        return Ok(Some(COMPANY_INACTIVE));
    }
    let absolute = company.absolut_plan_documents.unwrap_or_default();
    match plan {
        Some(plan) if plan.period != 0 && absolute == 0 => {
            let months = quota.started(company).map_or(0, |started| {
                elapsed_months(started, minute(colombian_time::now()))
            });
            let consumed = used(database, company, Some(quota)).await?;
            Ok(exhausted(
                plan.period,
                months,
                consumed,
                quota.allowance(&plan),
            ))
        }
        _ if absolute != 0 => {
            let consumed = used(database, company, None).await?;
            Ok((i64::try_from(consumed).unwrap_or(i64::MAX) >= absolute).then_some(MIXED))
        }
        _ => Ok(None),
    }
}

fn minute(moment: NaiveDateTime) -> NaiveDateTime {
    moment
        .with_second(0)
        .and_then(|value| value.with_nanosecond(0))
        .unwrap_or(moment)
}

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/plan", put(store))
        .route("/ubl2.1/plan/query", get(query_all))
        .route("/ubl2.1/plan/query/{id}", get(query_one))
        .route("/ubl2.1/plan/queryusersbyplan/{id}", get(companies_of))
        .route("/ubl2.1/plan/infoplanuser", get(information))
}

async fn store(
    State(platform): State<Platform>,
    _: Operator,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse(RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let number = |field: &str| {
        data[field]
            .as_u64()
            .or_else(|| {
                data[field]
                    .as_str()
                    .and_then(|text| text.trim().parse().ok())
            })
            .unwrap_or_default()
    };
    let id = number("id");
    let existing = Plan::find(&platform.database, id).await?;
    let name = data["name"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| existing.as_ref().map(|plan| plan.name.clone()));
    let state = !matches!(data["state"], Value::Bool(false))
        && data["state"] != json!(0)
        && data["state"] != json!("0");
    let now = colombian_time::now();
    sqlx::query(
        "INSERT INTO type_plans (id, name, qty_docs_invoice, qty_docs_payroll, qty_docs_radian, qty_docs_ds, period, state, observations, \
         created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE name = VALUES(name), \
         qty_docs_invoice = VALUES(qty_docs_invoice), qty_docs_payroll = VALUES(qty_docs_payroll), qty_docs_radian = VALUES(qty_docs_radian), \
         qty_docs_ds = VALUES(qty_docs_ds), period = VALUES(period), state = VALUES(state), observations = VALUES(observations), \
         updated_at = VALUES(updated_at)",
    )
    .bind(id)
    .bind(&name)
    .bind(number("qty_docs_invoice"))
    .bind(number("qty_docs_payroll"))
    .bind(number("qty_docs_radian"))
    .bind(number("qty_docs_ds"))
    .bind(number("period"))
    .bind(state)
    .bind(data["observations"].as_str())
    .bind(now)
    .bind(now)
    .execute(&platform.database)
    .await?;
    let stored = Failure::invariant(Plan::find(&platform.database, id).await?, "stored plan")?;
    let mut plan = stored.json();
    plan["state"] = Value::Bool(state);
    Ok(Json(
        json!({"success": true, "message": "Plan creado/actualizado con éxito", "plan": plan}),
    ))
}

async fn query_all(State(platform): State<Platform>, _: Operator) -> Result<Json<Value>, Failure> {
    let plans: Vec<Plan> = sqlx::query_as(
        "SELECT id, name, qty_docs_invoice, qty_docs_payroll, qty_docs_radian, qty_docs_ds, period, state, observations, created_at, updated_at \
         FROM type_plans WHERE id > 0 ORDER BY id LIMIT ?",
    )
    .bind(LISTING_LIMIT)
    .fetch_all(&platform.database)
    .await?;
    Ok(Json(json!({
        "success": true,
        "message": "Plan/es existe/n, informacion del/los plan/es:",
        "data": plans.iter().map(Plan::json).collect::<Vec<_>>(),
    })))
}

fn missing(id: u64) -> Failure {
    Failure::NotFound(format!("No query results for model [App\\TypePlan] {id}"))
}

async fn query_one(
    State(platform): State<Platform>,
    _: Operator,
    Path(id): Path<u64>,
) -> Result<Json<Value>, Failure> {
    let plan = Plan::find(&platform.database, id)
        .await?
        .ok_or_else(|| missing(id))?;
    Ok(Json(
        json!({"success": true, "message": "Plan/es existe/n, informacion del/los plan/es:", "data": plan.json()}),
    ))
}

async fn companies_of(
    State(platform): State<Platform>,
    _: Operator,
    Path(id): Path<u64>,
) -> Result<Json<Value>, Failure> {
    Plan::find(&platform.database, id)
        .await?
        .ok_or_else(|| missing(id))?;
    let identifications: Vec<String> = sqlx::query_scalar(
        "SELECT c.identification_number FROM companies c JOIN users u ON u.id = c.user_id WHERE c.type_plan_id = ? ORDER BY c.id LIMIT ?",
    )
        .bind(id)
        .bind(LISTING_LIMIT)
        .fetch_all(&platform.database)
        .await?;
    let mut users = Vec::with_capacity(identifications.len());
    for identification in identifications {
        let found = companies::by_identification(&platform.database, &identification).await?;
        let tenant = Failure::invariant(found, "company user")?;
        users.push(companies::detailed(&platform.database, &tenant).await?);
    }
    Ok(Json(
        json!({"success": true, "message": format!("Usuarios registrados al plan ID: {id}"), "user": users}),
    ))
}

fn period(plan: &Plan, started: Option<NaiveDateTime>) -> (&'static str, Value) {
    let renovation = |months: u32| {
        let start = started.unwrap_or_else(colombian_time::now);
        Value::String(
            colombian_time::plus_months(start, months)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        )
    };
    match plan.period {
        1 => ("MENSUAL", renovation(1)),
        2 => ("ANUAL", renovation(12)),
        3 => ("PAQUETE", Value::Null),
        _ => ("SIN LIMITES - NO PLAN", Value::Null),
    }
}

async fn information(
    State(platform): State<Platform>,
    tenant: Tenant,
) -> Result<Json<Value>, Failure> {
    let company = &tenant.company;
    let message = format!(
        "Informacion del plan vigente para el usuario: {}",
        company.identification_number
    );
    if company.absolut_plan_documents.unwrap_or_default() != 0 {
        let used = used(&platform.database, company, None).await?;
        return Ok(Json(json!({
            "success": true,
            "message": message,
            "absolut_plan": "PLAN MIXTO",
            "absolut_start_plan_date": stored_moment(company.absolut_start_plan_date),
            "absolut_plan_documents": company.absolut_plan_documents,
            "docs_left_absolut": company.absolut_plan_documents.unwrap_or_default() - i64::try_from(used).unwrap_or(i64::MAX),
        })));
    }
    let mut body = json!({"success": true, "message": message});
    for (suffix, quota) in [
        ("", Quota::Invoices),
        ("2", Quota::Payroll),
        ("3", Quota::Radian),
        ("4", Quota::SupportDocuments),
    ] {
        let plan = Plan::find(&platform.database, quota.plan_id(company))
            .await?
            .ok_or(missing(quota.plan_id(company)))?;
        let started = quota.started(company);
        let (label, renovation) = period(&plan, started);
        body[format!("plan{suffix}")] = plan.json();
        body[format!("period{suffix}")] = json!(label);
        body[format!("start_plan_date{suffix}")] = stored_moment(started);
        body[format!("renovation_date{suffix}")] = renovation;
    }
    for (key, quota) in [
        ("docs_left_invoice", Quota::Invoices),
        ("docs_left_payroll", Quota::Payroll),
        ("docs_left_radian", Quota::Radian),
        ("docs_left_ds", Quota::SupportDocuments),
    ] {
        let plan = Plan::find(&platform.database, quota.plan_id(company))
            .await?
            .ok_or(missing(quota.plan_id(company)))?;
        let consumed = used(&platform.database, company, Some(quota)).await?;
        let allowance = i64::try_from(quota.allowance(&plan)).unwrap_or(i64::MAX);
        body[key] = json!(allowance.saturating_sub(i64::try_from(consumed).unwrap_or(i64::MAX)));
    }
    Ok(Json(body))
}
