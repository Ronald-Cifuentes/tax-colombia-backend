use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Refusal, cookie, set_cookie, user_json};
use crate::access;
use crate::api::{Body, Platform};
use crate::colombian_time;
use crate::companies::{self, Company, User};
use crate::validation::{self, Errors, Lookup, Rules};

const COOKIE: &str = "dian_admin";
const SESSION_SECONDS: i64 = 2 * 60 * 60;
const REMEMBERED_SECONDS: i64 = 30 * 24 * 60 * 60;

pub struct Administrator {
    pub user: User,
    pub company: Option<Company>,
}

impl Administrator {
    #[must_use]
    pub fn is_platform_admin(&self) -> bool {
        self.user.id == 1
    }
}

#[must_use]
pub fn issue_session(platform: &Platform, subject: &str, lifetime: Option<i64>) -> String {
    let expires = chrono::Utc::now().timestamp() + lifetime.unwrap_or(SESSION_SECONDS);
    let message = format!("{subject}.{expires}");
    format!("{message}.{}", platform.vault.sign(&message))
}

#[must_use]
pub fn session_subject(platform: &Platform, headers: &HeaderMap, name: &str) -> Option<String> {
    let value = cookie(headers, name)?;
    let (message, signature) = value.rsplit_once('.')?;
    let (subject, expires) = message.rsplit_once('.')?;
    let fresh = expires
        .parse::<i64>()
        .is_ok_and(|expires| expires > chrono::Utc::now().timestamp());
    (fresh && platform.vault.verify(message, signature)).then(|| subject.to_owned())
}

pub async fn signed_in(
    platform: &Platform,
    headers: &HeaderMap,
) -> Result<Option<Administrator>, sqlx::Error> {
    let Some(id) =
        session_subject(platform, headers, COOKIE).and_then(|subject| subject.parse::<u64>().ok())
    else {
        return Ok(None);
    };
    let Some(user) = companies::user_by_id(&platform.database, id).await? else {
        return Ok(None);
    };
    let company = companies::company_of(&platform.database, user.id).await?;
    Ok(Some(Administrator { user, company }))
}

impl FromRequestParts<Platform> for Administrator {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, platform: &Platform) -> Result<Self, Refusal> {
        signed_in(platform, &parts.headers)
            .await?
            .ok_or_else(|| Refusal::new(StatusCode::UNAUTHORIZED, "Unauthenticated."))
    }
}

pub async fn current(
    State(platform): State<Platform>,
    administrator: Administrator,
) -> Json<Value> {
    Json(json!({"user": user_json(&platform, &administrator.user)}))
}

pub async fn open(State(platform): State<Platform>, Body(data): Body) -> Result<Response, Refusal> {
    let rules = Rules::parse("email required|string|email\npassword required|string", &[]);
    validation::validate(
        &data,
        &rules,
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let email = data["email"].as_str().unwrap_or_default();
    let presented = data["password"].as_str().unwrap_or_default();
    let stored: Option<(u64, String)> =
        sqlx::query_as("SELECT id, password FROM users WHERE email = ? LIMIT 1")
            .bind(email)
            .fetch_optional(&platform.database)
            .await?;
    let rejected = || {
        Refusal::from(Errors::single(
            "email",
            "Estas credenciales no coinciden con nuestros registros.",
        ))
    };
    let (id, hash) = stored.ok_or_else(rejected)?;
    let outdated = access::verify_password(&hash, presented).ok_or_else(rejected)?;
    if outdated {
        sqlx::query("UPDATE users SET password = ?, updated_at = ? WHERE id = ?")
            .bind(access::hash_password(presented))
            .bind(colombian_time::now())
            .bind(id)
            .execute(&platform.database)
            .await?;
    }
    let user = companies::user_by_id(&platform.database, id)
        .await?
        .ok_or_else(rejected)?;
    let remembered = data.get("remember") == Some(&Value::Bool(true));
    let value = issue_session(
        &platform,
        &id.to_string(),
        remembered.then_some(REMEMBERED_SECONDS),
    );
    let mut response = Json(json!({"user": user_json(&platform, &user)})).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        set_cookie(COOKIE, &value, remembered.then_some(REMEMBERED_SECONDS)),
    );
    Ok(response)
}

pub async fn close() -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set_cookie(COOKIE, "", Some(0)));
    response
}
