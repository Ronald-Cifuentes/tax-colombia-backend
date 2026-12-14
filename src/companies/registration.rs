use std::sync::LazyLock;

use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Value, json};
use sqlx::{MySql, Transaction};

use super::{Tenant, by_identification, detailed};
use crate::access::{self, Operator};
use crate::administration::{self, Administrator};
use crate::api::{Body, Failure, Platform, retried};
use crate::colombian_time;
use crate::secrets::Vault;
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
nit required|numeric|digits_between:1,15
dv required|numeric|digits:1|dian_dv:nit
language_id nullable|exists:languages,id
tax_id nullable|exists:taxes,id
type_environment_id nullable|exists:type_environments,id
payroll_type_environment_id nullable|exists:type_environments,id
eqdocs_type_environment_id nullable|exists:type_environments,id
type_operation_id nullable|exists:type_operations,id
type_document_identification_id required|exists:type_document_identifications,id
country_id nullable|exists:countries,id
type_currency_id nullable|exists:type_currencies,id
type_organization_id required|exists:type_organizations,id
type_regime_id required|exists:type_regimes,id
type_liability_id required|exists:type_liabilities,id
type_liability_ids nullable|array|min:1
type_liability_ids.* integer|exists:type_liabilities,id
business_name required|string
municipality_id required|exists:municipalities,id
merchant_registration required|string
address required|string
phone required|numeric|digits_between:7,10
email required|string|email
id_administrador nullable|exists:administrators,id
type_plan_id nullable|integer|min:1|exists:type_plans,id
type_plan2_id nullable|integer|min:1|exists:type_plans,id
type_plan3_id nullable|integer|min:1|exists:type_plans,id
type_plan4_id nullable|integer|min:1|exists:type_plans,id
absolut_plan_documents nullable|integer
renew_plan1 nullable|boolean
renew_plan2 nullable|boolean
renew_plan3 nullable|boolean
renew_plan4 nullable|boolean
renew_absolut_plan nullable|boolean
state nullable|boolean
mail_host nullable|string
mail_port nullable|required_with:mail_host,mail_username,mail_password,mail_encryption|numeric
mail_username nullable|required_with:mail_host,mail_port,mail_password,mail_encryption|string
mail_password nullable|required_with:mail_host,mail_port,mail_username,mail_encryption|string
mail_encryption nullable|required_with:mail_host,mail_port,mail_username,mail_password|string
mail_from_address nullable|email
mail_from_name nullable|string
";

static VALIDATION: LazyLock<Rules> = LazyLock::new(|| Rules::parse(RULES, &[]));

const DEFAULT_CUSTOMER: &str = "2222222222";

pub struct Registrar;

impl FromRequestParts<Platform> for Registrar {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, platform: &Platform) -> Result<Self, Failure> {
        enabled(platform)?;
        let session = !parts.headers.contains_key(AUTHORIZATION)
            && parts.headers.contains_key("x-requested-with");
        if session {
            let administrator = administration::signed_in(platform, &parts.headers).await?;
            return administrator
                .filter(Administrator::is_platform_admin)
                .map(|_| Self)
                .ok_or(Failure::Unauthenticated);
        }
        Operator::from_request_parts(parts, platform)
            .await
            .map(|_| Self)
    }
}

type Statement<'q> = sqlx::query::Query<'q, MySql, sqlx::mysql::MySqlArguments>;

fn profile<'q>(statement: Statement<'q>, data: &Value) -> Statement<'q> {
    statement
        .bind(number(data, "type_operation_id").unwrap_or(10))
        .bind(number(data, "type_document_identification_id"))
        .bind(number(data, "country_id").unwrap_or(46))
        .bind(number(data, "type_currency_id").unwrap_or(35))
        .bind(number(data, "type_organization_id"))
        .bind(number(data, "type_regime_id"))
        .bind(number(data, "type_liability_id"))
        .bind(liabilities(data))
        .bind(number(data, "municipality_id"))
        .bind(text(data, "merchant_registration"))
        .bind(text(data, "address"))
        .bind(text(data, "phone"))
}

pub async fn register(
    State(platform): State<Platform>,
    _: Registrar,
    Path(nit): Path<String>,
    body: Body,
) -> Result<Json<Value>, Failure> {
    store(platform, nit, None, body).await
}

pub async fn register_with_check_digit(
    State(platform): State<Platform>,
    _: Registrar,
    Path((nit, dv)): Path<(String, String)>,
    body: Body,
) -> Result<Json<Value>, Failure> {
    store(platform, nit, Some(dv), body).await
}

fn enabled(platform: &Platform) -> Result<(), Failure> {
    if platform.settings.registration {
        Ok(())
    } else {
        Err(Failure::Disabled)
    }
}

fn text(data: &Value, field: &str) -> Option<String> {
    match data.get(field) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        Some(Value::Bool(flag)) => Some(if *flag { "1" } else { "0" }.to_owned()),
        _ => None,
    }
}

fn number(data: &Value, field: &str) -> Option<u64> {
    text(data, field).and_then(|value| value.parse().ok())
}

fn flag(data: &Value, field: &str) -> bool {
    matches!(data.get(field), Some(Value::Bool(true))) || text(data, field).as_deref() == Some("1")
}

fn minute(moment: NaiveDateTime) -> NaiveDateTime {
    moment
        .with_second(0)
        .and_then(|value| value.with_nanosecond(0))
        .unwrap_or(moment)
}

async fn store(
    platform: Platform,
    nit: String,
    dv: Option<String>,
    Body(body): Body,
) -> Result<Json<Value>, Failure> {
    let mut data = body;
    for (field, value) in [("nit", Some(nit.clone())), ("dv", dv.clone())] {
        if let (Some(value), Some(fields)) = (value, data.as_object_mut()) {
            fields.entry(field).or_insert(Value::String(value));
        }
    }
    validation::validate(
        &data,
        &VALIDATION,
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let vault = &platform.vault;
    let committed = retried(|| async {
        let existing = by_identification(&platform.database, &nit).await?;
        let mut transaction = platform.database.begin().await?;
        let now = colombian_time::now();
        let outcome = match existing {
            None => Some(create(&mut transaction, vault, &data, &nit, dv.as_deref(), now).await?),
            Some(tenant) => {
                update(&mut transaction, vault, &data, &tenant, dv.as_deref(), now).await?
            }
        };
        transaction.commit().await?;
        Ok(outcome)
    })
    .await?;
    let Some(outcome) = committed else {
        return Ok(Json(json!({
            "message": "Error de registro, el correo electronico ya existe o es el mismo que tiene registrado actualmente.",
            "success": false,
        })));
    };
    let found = by_identification(&platform.database, &nit).await?;
    let tenant = Failure::invariant(found, "registered company")?;
    Ok(Json(json!({
        "success": true,
        "message": "Empresa creada/actualizada con éxito",
        "password": outcome.password,
        "token": outcome.token,
        "company": detailed(&platform.database, &tenant).await?,
    })))
}

struct Outcome {
    password: Option<String>,
    token: Option<String>,
}

struct PlanDates {
    first: Option<NaiveDateTime>,
    second: Option<NaiveDateTime>,
    third: Option<NaiveDateTime>,
    fourth: Option<NaiveDateTime>,
    absolute: Option<NaiveDateTime>,
}

async fn create(
    transaction: &mut Transaction<'_, MySql>,
    vault: &Vault,
    data: &Value,
    nit: &str,
    dv: Option<&str>,
    now: NaiveDateTime,
) -> Result<Outcome, Failure> {
    let password = access::random_password(16);
    let token = access::issue_token();
    let started = |field: &str| {
        data.get(field)
            .is_some_and(|value| !value.is_null())
            .then(|| minute(now))
    };
    let user_id = sqlx::query(
        "INSERT INTO users (name, email, password, api_token, id_administrator, mail_host, mail_port, mail_username, mail_password, \
         mail_encryption, mail_from_address, mail_from_name, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(text(data, "business_name"))
    .bind(text(data, "email"))
    .bind(access::hash_password(&password))
    .bind(vault.token_key(&token))
    .bind(number(data, "id_administrator"))
    .bind(text(data, "mail_host"))
    .bind(text(data, "mail_port"))
    .bind(text(data, "mail_username"))
    .bind(text(data, "mail_password"))
    .bind(text(data, "mail_encryption"))
    .bind(text(data, "mail_from_address"))
    .bind(text(data, "mail_from_name"))
    .bind(now)
    .bind(now)
    .execute(&mut **transaction)
    .await?
    .last_insert_id();
    let dates = PlanDates {
        first: started("type_plan_id"),
        second: started("type_plan2_id"),
        third: started("type_plan3_id"),
        fourth: started("type_plan4_id"),
        absolute: started("absolut_plan_documents"),
    };
    let company = NewCompany {
        data,
        user_id,
        nit,
        dv,
        tax_id: number(data, "tax_id").unwrap_or(if number(data, "type_regime_id") == Some(2) {
            15
        } else {
            1
        }),
        dates,
        now,
    };
    let company_id = insert_company(transaction, &company).await?;
    sqlx::query(
        "INSERT INTO customers (identification_number, name, email, password, companies_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(DEFAULT_CUSTOMER)
    .bind("Cliente por Defecto")
    .bind(text(data, "email"))
    .bind(access::hash_password(&access::random_password(16)))
    .bind(company_id)
    .bind(now)
    .bind(now)
    .execute(&mut **transaction)
    .await?;
    Ok(Outcome {
        password: Some(password),
        token: Some(token),
    })
}

struct NewCompany<'a> {
    data: &'a Value,
    user_id: u64,
    nit: &'a str,
    dv: Option<&'a str>,
    tax_id: u64,
    dates: PlanDates,
    now: NaiveDateTime,
}

async fn insert_company(
    transaction: &mut Transaction<'_, MySql>,
    company: &NewCompany<'_>,
) -> Result<u64, Failure> {
    let NewCompany {
        data,
        user_id,
        nit,
        dv,
        tax_id,
        ref dates,
        now,
    } = *company;
    let environment = |field: &str| number(data, field).unwrap_or(2);
    let identity = sqlx::query(
        "INSERT INTO companies (user_id, identification_number, dv, language_id, tax_id, type_environment_id, payroll_type_environment_id, \
         eqdocs_type_environment_id, support_document_type_environment_id, event_type_environment_id, type_operation_id, \
         type_document_identification_id, country_id, type_currency_id, type_organization_id, type_regime_id, type_liability_id, \
         type_liability_ids, municipality_id, merchant_registration, address, phone, type_plan_id, type_plan2_id, type_plan3_id, \
         type_plan4_id, absolut_plan_documents, state, start_plan_date, start_plan_date2, start_plan_date3, start_plan_date4, \
         absolut_start_plan_date, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(nit)
    .bind(dv)
    .bind(number(data, "language_id").unwrap_or(79))
    .bind(tax_id)
    .bind(environment("type_environment_id"))
    .bind(environment("payroll_type_environment_id"))
    .bind(environment("eqdocs_type_environment_id"))
    .bind(environment("support_document_type_environment_id"))
    .bind(environment("event_type_environment_id"));
    Ok(profile(identity, data)
        .bind(number(data, "type_plan_id").unwrap_or(0))
        .bind(number(data, "type_plan2_id").unwrap_or(0))
        .bind(number(data, "type_plan3_id").unwrap_or(0))
        .bind(number(data, "type_plan4_id").unwrap_or(0))
        .bind(number(data, "absolut_plan_documents"))
        .bind(data.get("state").is_none_or(|_| flag(data, "state")))
        .bind(dates.first)
        .bind(dates.second)
        .bind(dates.third)
        .bind(dates.fourth)
        .bind(dates.absolute)
        .bind(now)
        .bind(now)
        .execute(&mut **transaction)
        .await?
        .last_insert_id())
}

fn liabilities(data: &Value) -> Option<String> {
    data.get("type_liability_ids")
        .filter(|ids| ids.is_array())
        .map(Value::to_string)
}

fn renewed(
    data: &Value,
    plan: &str,
    renew: &str,
    start: &str,
    current_plan: u64,
    current: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Option<NaiveDateTime> {
    let requested = number(data, plan);
    if requested.is_some_and(|requested| requested != current_plan)
        || (requested.is_some() && flag(data, renew))
    {
        return Some(minute(now));
    }
    provided_moment(data, start).or(current)
}

fn provided_moment(data: &Value, field: &str) -> Option<NaiveDateTime> {
    text(data, field).and_then(|value| {
        NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M"))
            .ok()
    })
}

async fn updated_user(
    transaction: &mut Transaction<'_, MySql>,
    vault: &Vault,
    data: &Value,
    tenant: &Tenant,
    now: NaiveDateTime,
) -> Result<Option<String>, sqlx::Error> {
    let issued = tenant.user.api_token.is_none().then(access::issue_token);
    sqlx::query(
        "UPDATE users SET name = ?, email = ?, id_administrator = ?, mail_host = ?, mail_port = ?, mail_username = ?, mail_password = ?, \
         mail_encryption = ?, mail_from_address = ?, mail_from_name = ?, api_token = COALESCE(?, api_token), updated_at = ? WHERE id = ?",
    )
    .bind(text(data, "business_name"))
    .bind(text(data, "email"))
    .bind(number(data, "id_administrator").or(tenant.user.id_administrator))
    .bind(text(data, "mail_host"))
    .bind(text(data, "mail_port"))
    .bind(text(data, "mail_username"))
    .bind(text(data, "mail_password"))
    .bind(text(data, "mail_encryption"))
    .bind(text(data, "mail_from_address"))
    .bind(text(data, "mail_from_name"))
    .bind(issued.as_deref().map(|token| vault.token_key(token)))
    .bind(now)
    .bind(tenant.user.id)
    .execute(&mut **transaction)
    .await?;
    Ok(issued)
}

async fn update(
    transaction: &mut Transaction<'_, MySql>,
    vault: &Vault,
    data: &Value,
    tenant: &Tenant,
    dv: Option<&str>,
    now: NaiveDateTime,
) -> Result<Option<Outcome>, Failure> {
    let email_taken: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE email = ? AND id <> ?")
            .bind(text(data, "email"))
            .bind(tenant.user.id)
            .fetch_one(&mut **transaction)
            .await?;
    if email_taken > 0 {
        return Ok(None);
    }
    let company = &tenant.company;
    let issued = updated_user(transaction, vault, data, tenant, now).await?;
    let tax_id = number(data, "tax_id").unwrap_or(if number(data, "type_regime_id") == Some(2) {
        15
    } else {
        company.tax_id
    });
    let identity = sqlx::query(
        "UPDATE companies SET dv = ?, language_id = ?, tax_id = ?, type_operation_id = ?, type_document_identification_id = ?, country_id = ?, \
         type_currency_id = ?, type_organization_id = ?, type_regime_id = ?, type_liability_id = ?, type_liability_ids = ?, municipality_id = ?, \
         merchant_registration = ?, address = ?, phone = ?, type_plan_id = ?, type_plan2_id = ?, type_plan3_id = ?, type_plan4_id = ?, \
         absolut_plan_documents = ?, state = ?, start_plan_date = ?, start_plan_date2 = ?, start_plan_date3 = ?, start_plan_date4 = ?, \
         absolut_start_plan_date = ?, updated_at = ? WHERE id = ?",
    )
    .bind(dv)
    .bind(number(data, "language_id").unwrap_or(79))
    .bind(tax_id);
    profile(identity, data)
        .bind(number(data, "type_plan_id").unwrap_or(company.type_plan_id))
        .bind(number(data, "type_plan2_id").unwrap_or(company.type_plan2_id))
        .bind(number(data, "type_plan3_id").unwrap_or(company.type_plan3_id))
        .bind(number(data, "type_plan4_id").unwrap_or(company.type_plan4_id))
        .bind(number(data, "absolut_plan_documents"))
        .bind(if data.get("state").is_some_and(|state| !state.is_null()) {
            flag(data, "state")
        } else {
            company.state
        })
        .bind(renewed(
            data,
            "type_plan_id",
            "renew_plan",
            "start_plan_date",
            company.type_plan_id,
            company.start_plan_date,
            now,
        ))
        .bind(renewed(
            data,
            "type_plan2_id",
            "renew_plan2",
            "start_plan_date2",
            company.type_plan2_id,
            company.start_plan_date2,
            now,
        ))
        .bind(renewed(
            data,
            "type_plan3_id",
            "renew_plan3",
            "start_plan_date3",
            company.type_plan3_id,
            company.start_plan_date3,
            now,
        ))
        .bind(renewed(
            data,
            "type_plan4_id",
            "renew_plan4",
            "start_plan_date4",
            company.type_plan4_id,
            company.start_plan_date4,
            now,
        ))
        .bind(absolute_renewal(
            data,
            company.absolut_plan_documents,
            company.absolut_start_plan_date,
            now,
        ))
        .bind(now)
        .bind(company.id)
        .execute(&mut **transaction)
        .await?;
    Ok(Some(Outcome {
        password: None,
        token: issued,
    }))
}

fn absolute_renewal(
    data: &Value,
    current_documents: Option<i64>,
    current: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Option<NaiveDateTime> {
    let requested =
        text(data, "absolut_plan_documents").and_then(|value| value.parse::<i64>().ok());
    if requested.is_some_and(|requested| Some(requested) != current_documents)
        || (requested.is_some() && flag(data, "renew_absolut_plan"))
    {
        return Some(minute(now));
    }
    provided_moment(data, "absolut_start_plan_date").or(current)
}

async fn purge(
    transaction: &mut Transaction<'_, MySql>,
    tenant: &Tenant,
) -> Result<(), sqlx::Error> {
    let company = tenant.company.id;
    for statement in [
        "DELETE FROM company_user WHERE company_id = ?",
        "DELETE FROM customers WHERE companies_id = ?",
        "DELETE FROM items WHERE companies_id = ?",
    ] {
        sqlx::query(statement)
            .bind(company)
            .execute(&mut **transaction)
            .await?;
    }
    sqlx::query("DELETE FROM documents WHERE identification_number = ?")
        .bind(&tenant.company.identification_number)
        .execute(&mut **transaction)
        .await?;
    sqlx::query("DELETE FROM company_user WHERE user_id = ?")
        .bind(tenant.user.id)
        .execute(&mut **transaction)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(tenant.user.id)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub async fn destroy(
    State(platform): State<Platform>,
    _: Registrar,
    Path((nit, email)): Path<(String, String)>,
) -> Result<(), Failure> {
    if let Some(tenant) = by_identification(&platform.database, &nit)
        .await?
        .filter(|tenant| tenant.user.email == email)
    {
        purged(&platform, &tenant).await?;
    }
    Ok(())
}

async fn purged(platform: &Platform, tenant: &Tenant) -> Result<(), Failure> {
    retried(|| async {
        let mut transaction = platform.database.begin().await?;
        purge(&mut transaction, tenant).await?;
        Ok(transaction.commit().await?)
    })
    .await
}

pub async fn delete_own(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((nit, _dv)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    enabled(&platform)?;
    if tenant.company.identification_number != nit {
        return Err(Failure::Forbidden(
            "Solo puede eliminar la empresa asociada a su token.".to_owned(),
        ));
    }
    purged(&platform, &tenant).await?;
    Ok(Json(
        json!({"message": "Empresa eliminada con exito.", "success": true}),
    ))
}
