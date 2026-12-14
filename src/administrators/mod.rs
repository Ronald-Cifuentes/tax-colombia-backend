use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::access::{self, Operator};
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{User, moment};
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
identification_number required|numeric|digits_between:1,15
dv required|numeric|digits:1
address nullable|string
phone nullable|numeric|digits_between:7,10
email nullable|string|email|unique:administrators,email
contact_name nullable|string
password nullable|string
plan required|string
state nullable|boolean
observation nullable|string
";

const LISTING_LIMIT: u32 = 1000;

#[derive(FromRow)]
struct Administrator {
    id: u64,
    identification_number: String,
    dv: Option<String>,
    name: String,
    address: Option<String>,
    phone: Option<String>,
    email: String,
    contact_name: Option<String>,
    plan: Option<String>,
    state: bool,
    observation: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl Administrator {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "identification_number": self.identification_number,
            "dv": self.dv,
            "name": self.name,
            "address": self.address,
            "phone": self.phone,
            "email": self.email,
            "contact_name": self.contact_name,
            "plan": self.plan,
            "state": u8::from(self.state),
            "observation": self.observation,
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }
}

async fn find(database: &MySqlPool, nit: &str) -> Result<Option<Administrator>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, identification_number, dv, name, address, phone, email, contact_name, plan, state, observation, created_at, updated_at \
         FROM administrators WHERE identification_number = ?",
    )
    .bind(nit)
    .fetch_optional(database)
    .await
}

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/administrator", put(store))
        .route("/ubl2.1/administrator/query", get(query_all))
        .route("/ubl2.1/administrator/query/{nit}", get(query_one))
        .route(
            "/ubl2.1/administrator/queryusersbyadmin/{nit}",
            get(users_of),
        )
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
    let text = |field: &str| {
        data.get(field).and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_number().map(ToString::to_string))
        })
    };
    let nit = text("identification_number").unwrap_or_default();
    let password = text("password").unwrap_or_else(|| access::random_password(16));
    let state = !matches!(data["state"], Value::Bool(false))
        && data["state"] != json!(0)
        && data["state"] != json!("0");
    let now = colombian_time::now();
    let hashed = access::hash_password(&password);
    if find(&platform.database, &nit).await?.is_some() {
        sqlx::query(
            "UPDATE administrators SET dv = ?, name = ?, address = ?, phone = ?, contact_name = ?, password = ?, plan = ?, state = ?, \
             observation = ?, updated_at = ? WHERE identification_number = ?",
        )
        .bind(text("dv"))
        .bind(text("name"))
        .bind(text("address"))
        .bind(text("phone"))
        .bind(text("contact_name"))
        .bind(&hashed)
        .bind(text("plan"))
        .bind(state)
        .bind(text("observation"))
        .bind(now)
        .bind(&nit)
        .execute(&platform.database)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO administrators (identification_number, dv, name, address, phone, email, contact_name, password, plan, state, \
             observation, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&nit)
        .bind(text("dv"))
        .bind(text("name"))
        .bind(text("address"))
        .bind(text("phone"))
        .bind(text("email"))
        .bind(text("contact_name"))
        .bind(&hashed)
        .bind(text("plan"))
        .bind(state)
        .bind(text("observation"))
        .bind(now)
        .bind(now)
        .execute(&platform.database)
        .await?;
    }
    Ok(Json(
        json!({"success": true, "message": "Administrador creado/actualizado con éxito", "password": password}),
    ))
}

const FOUND: &str = "Administrador/es existe/n, informacion del/los administrador/es:";

fn missing(nit: &str) -> Failure {
    Failure::NotFound(format!(
        "No query results for model [App\\Administrator] {nit}"
    ))
}

async fn query_all(State(platform): State<Platform>, _: Operator) -> Result<Json<Value>, Failure> {
    let administrators: Vec<Administrator> = sqlx::query_as(
        "SELECT id, identification_number, dv, name, address, phone, email, contact_name, plan, state, observation, created_at, updated_at \
         FROM administrators ORDER BY id LIMIT ?",
    )
    .bind(LISTING_LIMIT)
    .fetch_all(&platform.database)
    .await?;
    Ok(Json(
        json!({"success": true, "message": FOUND, "data": administrators.iter().map(Administrator::json).collect::<Vec<_>>()}),
    ))
}

async fn query_one(
    State(platform): State<Platform>,
    _: Operator,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Failure> {
    let administrator = find(&platform.database, &nit)
        .await?
        .ok_or_else(|| missing(&nit))?;
    Ok(Json(
        json!({"success": true, "message": FOUND, "data": administrator.json()}),
    ))
}

async fn users_of(
    State(platform): State<Platform>,
    _: Operator,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Failure> {
    let administrator = find(&platform.database, &nit)
        .await?
        .ok_or_else(|| missing(&nit))?;
    let users: Vec<User> = sqlx::query_as(
        "SELECT id, name, email, api_token, id_administrator, mail_host, mail_port, mail_username, mail_password, mail_encryption, \
         mail_from_address, mail_from_name, email_verified_at, status, can_rips, can_health, code_service_provider, document_number, \
         document_type_id, url_fevrips, created_at, updated_at FROM users WHERE id_administrator = ? ORDER BY id LIMIT ?",
    )
    .bind(administrator.id)
    .bind(LISTING_LIMIT)
    .fetch_all(&platform.database)
    .await?;
    Ok(Json(json!({
        "success": true,
        "message": format!("Usuarios registrados al administrador NIT: {nit}"),
        "user": users.iter().map(User::json).collect::<Vec<_>>(),
    })))
}
