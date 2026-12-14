use axum::Router;
use axum::routing::{get, post, put};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::api::Platform;
use crate::colombian_time;

mod certificates;
pub mod environments;
mod registration;
mod resolutions;
mod settings_mail;
pub mod software;
mod templates;

pub use certificates::{CertificateState, certificate_state};
pub use resolutions::{NumberingRange, of_company as resolutions_of};
pub use software::Software;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/config/{nit}", post(registration::register))
        .route(
            "/ubl2.1/config/{nit}/{dv}",
            post(registration::register_with_check_digit),
        )
        .route(
            "/ubl2.1/config/delete/{nit}/{email}",
            post(registration::destroy),
        )
        .route(
            "/ubl2.1/delete/company/{nit}/{dv}",
            post(registration::delete_own),
        )
        .route("/ubl2.1/config/software", put(software::store))
        .route(
            "/ubl2.1/config/softwaresupportdocument",
            put(software::store),
        )
        .route("/ubl2.1/config/certificate", put(certificates::store))
        .route("/ubl2.1/certificate-end-date", put(certificates::end_date))
        .route("/ubl2.1/certificates-listing", get(certificates::listing))
        .route(
            "/ubl2.1/certificates-listing/{nit}",
            get(certificates::listing_for),
        )
        .route("/ubl2.1/check-openssl-config", get(certificates::openssl))
        .route("/ubl2.1/config/resolution", put(resolutions::store))
        .route(
            "/ubl2.1/config/generateddocuments",
            put(resolutions::initial_document),
        )
        .route("/table/resolutions", get(resolutions::table_all))
        .route(
            "/table/resolutions/{identification_number}",
            get(resolutions::table_for),
        )
        .route(
            "/table/resolutions/{identification_number}/{type_document_id}",
            get(resolutions::table_for_type),
        )
        .route("/ubl2.1/config/environment", put(environments::store))
        .route("/ubl2.1/config/logo", put(templates::logo))
        .route("/templates", get(templates::list).put(templates::select))
        .route("/ubl2.1/emailconfig", get(settings_mail::show))
}

#[derive(Debug, Clone, FromRow)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    pub api_token: Option<String>,
    pub id_administrator: Option<u64>,
    pub mail_host: Option<String>,
    pub mail_port: Option<String>,
    pub mail_username: Option<String>,
    pub mail_password: Option<String>,
    pub mail_encryption: Option<String>,
    pub mail_from_address: Option<String>,
    pub mail_from_name: Option<String>,
    pub email_verified_at: Option<DateTime<Utc>>,
    pub status: bool,
    pub can_rips: bool,
    pub can_health: bool,
    pub code_service_provider: Option<String>,
    pub document_number: Option<String>,
    pub document_type_id: Option<u64>,
    pub url_fevrips: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow)]
pub struct Company {
    pub id: u64,
    pub user_id: u64,
    pub identification_number: String,
    pub dv: Option<String>,
    pub language_id: u64,
    pub tax_id: u64,
    pub type_environment_id: u64,
    pub payroll_type_environment_id: u64,
    pub eqdocs_type_environment_id: u64,
    pub support_document_type_environment_id: Option<u64>,
    pub event_type_environment_id: Option<u64>,
    pub type_operation_id: u64,
    pub type_document_identification_id: u64,
    pub country_id: u64,
    pub type_currency_id: u64,
    pub type_organization_id: u64,
    pub type_regime_id: u64,
    pub type_liability_id: u64,
    pub type_liability_ids: Option<String>,
    pub municipality_id: u64,
    pub merchant_registration: String,
    pub address: String,
    pub phone: String,
    pub storage_mode: Option<String>,
    pub type_plan_id: u64,
    pub type_plan2_id: u64,
    pub type_plan3_id: u64,
    pub type_plan4_id: u64,
    pub absolut_plan_documents: Option<i64>,
    pub start_plan_date: Option<NaiveDateTime>,
    pub start_plan_date2: Option<NaiveDateTime>,
    pub start_plan_date3: Option<NaiveDateTime>,
    pub start_plan_date4: Option<NaiveDateTime>,
    pub absolut_start_plan_date: Option<NaiveDateTime>,
    pub state: bool,
    pub graphic_representation_template: i32,
    pub allow_seller_login: bool,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct Tenant {
    pub user: User,
    pub company: Company,
}

macro_rules! company_query {
    ($condition:literal) => {
        concat!(
            "SELECT id, user_id, identification_number, dv, language_id, tax_id, type_environment_id, payroll_type_environment_id, \
             eqdocs_type_environment_id, support_document_type_environment_id, event_type_environment_id, type_operation_id, \
             type_document_identification_id, country_id, type_currency_id, type_organization_id, type_regime_id, type_liability_id, \
             type_liability_ids, municipality_id, merchant_registration, address, phone, storage_mode, type_plan_id, type_plan2_id, \
             type_plan3_id, type_plan4_id, absolut_plan_documents, start_plan_date, start_plan_date2, start_plan_date3, \
             start_plan_date4, absolut_start_plan_date, state, graphic_representation_template, allow_seller_login, created_at, \
             updated_at FROM companies WHERE ",
            $condition
        )
    };
}

macro_rules! user_query {
    ($condition:literal) => {
        concat!(
            "SELECT id, name, email, api_token, id_administrator, mail_host, mail_port, mail_username, mail_password, \
             mail_encryption, mail_from_address, mail_from_name, email_verified_at, status, can_rips, can_health, \
             code_service_provider, document_number, document_type_id, url_fevrips, created_at, updated_at FROM users WHERE ",
            $condition
        )
    };
}

pub async fn authenticated(
    database: &MySqlPool,
    token_key: &str,
) -> Result<Option<Tenant>, sqlx::Error> {
    let user = sqlx::query_as::<_, User>(user_query!("api_token = ? LIMIT 1"))
        .bind(token_key)
        .fetch_optional(database)
        .await?;
    Ok(match user {
        Some(user) => company_of(database, user.id)
            .await?
            .map(|company| Tenant { user, company }),
        None => None,
    })
}

pub async fn user_by_id(database: &MySqlPool, id: u64) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>(user_query!("id = ?"))
        .bind(id)
        .fetch_optional(database)
        .await
}

pub async fn company_of(
    database: &MySqlPool,
    user_id: u64,
) -> Result<Option<Company>, sqlx::Error> {
    sqlx::query_as::<_, Company>(company_query!(
        "user_id = ? OR id IN (SELECT company_id FROM company_user WHERE user_id = ?) ORDER BY user_id <> ?, id LIMIT 1"
    ))
    .bind(user_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_optional(database)
    .await
}

pub async fn by_identification(
    database: &MySqlPool,
    nit: &str,
) -> Result<Option<Tenant>, sqlx::Error> {
    let Some(company) =
        sqlx::query_as::<_, Company>(company_query!("identification_number = ? LIMIT 1"))
            .bind(nit)
            .fetch_optional(database)
            .await?
    else {
        return Ok(None);
    };
    let user = sqlx::query_as::<_, User>(user_query!("id = ?"))
        .bind(company.user_id)
        .fetch_one(database)
        .await?;
    Ok(Some(Tenant { user, company }))
}

#[must_use]
pub fn moment(value: Option<DateTime<Utc>>) -> Value {
    value.map_or(Value::Null, |stored| {
        Value::String(colombian_time::serialized(stored.naive_utc()))
    })
}

#[must_use]
pub fn stored_moment(value: Option<NaiveDateTime>) -> Value {
    value.map_or(Value::Null, |stored| {
        Value::String(stored.format("%Y-%m-%d %H:%M:%S").to_string())
    })
}

fn masked(secret: Option<&str>) -> Value {
    secret
        .filter(|value| !value.is_empty())
        .map_or(Value::Null, |_| Value::String("********".to_owned()))
}

impl User {
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "email": self.email,
            "email_verified_at": moment(self.email_verified_at),
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
            "id_administrator": self.id_administrator,
            "mail_host": self.mail_host,
            "mail_port": self.mail_port,
            "mail_username": self.mail_username,
            "mail_password": masked(self.mail_password.as_deref()),
            "mail_encryption": self.mail_encryption,
            "status": self.status,
            "can_rips": u8::from(self.can_rips),
            "can_health": self.can_health,
            "code_service_provider": self.code_service_provider,
            "document_number": self.document_number,
            "document_type_id": self.document_type_id,
            "url_fevrips": self.url_fevrips,
            "mail_from_address": self.mail_from_address,
            "mail_from_name": self.mail_from_name,
        })
    }
}

impl Company {
    #[must_use]
    pub fn environment_for(&self, type_document_id: u64) -> u64 {
        match type_document_id {
            8 | 14 => self
                .event_type_environment_id
                .unwrap_or(self.type_environment_id),
            9 | 10 => self.payroll_type_environment_id,
            11 | 13 => self
                .support_document_type_environment_id
                .unwrap_or(self.type_environment_id),
            15..=26 => self.eqdocs_type_environment_id,
            _ => self.type_environment_id,
        }
    }

    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "identification_number": self.identification_number,
            "dv": self.dv,
            "language_id": self.language_id,
            "tax_id": self.tax_id,
            "type_environment_id": self.type_environment_id,
            "payroll_type_environment_id": self.payroll_type_environment_id,
            "eqdocs_type_environment_id": self.eqdocs_type_environment_id,
            "support_document_type_environment_id": self.support_document_type_environment_id,
            "event_type_environment_id": self.event_type_environment_id,
            "type_operation_id": self.type_operation_id,
            "type_document_identification_id": self.type_document_identification_id,
            "country_id": self.country_id,
            "type_currency_id": self.type_currency_id,
            "type_organization_id": self.type_organization_id,
            "type_regime_id": self.type_regime_id,
            "type_liability_id": self.type_liability_id,
            "type_liability_ids": self.type_liability_ids.as_deref().and_then(|ids| serde_json::from_str::<Value>(ids).ok()),
            "municipality_id": self.municipality_id,
            "merchant_registration": self.merchant_registration,
            "address": self.address,
            "phone": self.phone,
            "storage_mode": self.storage_mode,
            "password": Value::Null,
            "newpassword": Value::Null,
            "type_plan_id": self.type_plan_id,
            "type_plan2_id": self.type_plan2_id,
            "type_plan3_id": self.type_plan3_id,
            "type_plan4_id": self.type_plan4_id,
            "start_plan_date": stored_moment(self.start_plan_date),
            "start_plan_date2": stored_moment(self.start_plan_date2),
            "start_plan_date3": stored_moment(self.start_plan_date3),
            "start_plan_date4": stored_moment(self.start_plan_date4),
            "absolut_start_plan_date": stored_moment(self.absolut_start_plan_date),
            "state": u8::from(self.state),
            "graphic_representation_template": self.graphic_representation_template,
            "allow_seller_login": u8::from(self.allow_seller_login),
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }
}

#[derive(FromRow)]
struct SendCounter {
    id: u64,
    company_id: u64,
    type_document_id: u64,
    year: i64,
    next_consecutive: i64,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

pub async fn detailed(database: &MySqlPool, tenant: &Tenant) -> Result<Value, sqlx::Error> {
    let sends: Vec<SendCounter> = sqlx::query_as(
        "SELECT id, company_id, type_document_id, CAST(`year` AS SIGNED) AS `year`, next_consecutive, created_at, updated_at \
         FROM sends WHERE company_id = ? ORDER BY id",
    )
    .bind(tenant.company.id)
    .fetch_all(database)
    .await?;
    let mut company = tenant.company.json();
    company["user"] = tenant.user.json();
    company["send"] = sends
        .iter()
        .map(|send| {
            json!({
                "id": send.id,
                "company_id": send.company_id,
                "type_document_id": send.type_document_id,
                "year": send.year,
                "next_consecutive": send.next_consecutive,
                "created_at": moment(send.created_at),
                "updated_at": moment(send.updated_at),
            })
        })
        .collect();
    Ok(company)
}
