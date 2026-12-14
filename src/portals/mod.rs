use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde_json::{Value, json};

use crate::administration::{Refusal, issue_session, session_subject, set_cookie};
use crate::api::Platform;
use crate::validation::{self, Errors, Lookup, Rules};

mod customers;
mod listings;
mod owner;
pub mod recovery;
mod sellers;

#[cfg(test)]
mod tests;

pub const OWNER: &str = "dian_owner";
pub const SELLER: &str = "dian_seller";
pub const CUSTOMER: &str = "dian_customer";
const PASSWORD_UPDATED: &str = "El password ha sido actualizado satisfactoriamente.";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/owner/session", post(owner::open))
        .route("/owner/documents", get(owner::documents))
        .route("/owner/password", put(owner::password))
        .route("/sellers/{nit}", get(sellers::check))
        .route("/sellers/{nit}/session", post(sellers::open))
        .route("/sellers/{nit}/documents", get(sellers::documents))
        .route(
            "/sellers/{nit}/received-documents",
            get(sellers::received).post(sellers::reception),
        )
        .route("/sellers/{nit}/password", put(sellers::password))
        .route("/sellers/{nit}/password-recovery", post(sellers::recover))
        .route(
            "/sellers/{nit}/password-recovery/{hash}",
            post(sellers::confirm),
        )
        .route("/customers/{nit}/{customer}", get(customers::check))
        .route("/customers/{nit}/{customer}/session", post(customers::open))
        .route(
            "/customers/{nit}/{customer}/documents",
            get(customers::documents),
        )
        .route(
            "/customers/{nit}/{customer}/password",
            put(customers::password),
        )
        .route(
            "/customers/{nit}/password-recovery",
            post(customers::recover),
        )
        .route(
            "/customers/{nit}/password-recovery/{hash}",
            post(customers::confirm),
        )
}

#[must_use]
pub fn notice(title: &str, message: &str) -> Value {
    json!({"title": title, "message": message})
}

#[must_use]
pub fn holder(platform: &Platform, headers: &HeaderMap, cookie: &str) -> Option<String> {
    session_subject(platform, headers, cookie)
}

#[must_use]
pub fn started(platform: &Platform, cookie: &str, subject: &str) -> Response {
    let value = issue_session(platform, subject, None);
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set_cookie(cookie, &value, None));
    response
}

pub fn unauthenticated() -> Refusal {
    Refusal::new(StatusCode::UNAUTHORIZED, "Unauthenticated.")
}

pub async fn presented_password(platform: &Platform, data: &Value) -> Result<String, Refusal> {
    let rules = Rules::parse("password required|string|min:5", &[]);
    validation::validate(
        data,
        &rules,
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    Ok(data["password"].as_str().unwrap_or_default().to_owned())
}

pub async fn new_password(platform: &Platform, data: &Value) -> Result<String, Refusal> {
    let rules = Rules::parse(
        "password required|string|min:5\npassword_confirmation required|string|min:5",
        &[],
    );
    validation::validate(
        data,
        &rules,
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    if data["password"] != data["password_confirmation"] {
        return Err(Errors::single("password_confirmation", "Los campos no concuerdan.").into());
    }
    Ok(data["password"].as_str().unwrap_or_default().to_owned())
}

pub fn password_updated() -> Value {
    notice("Actualizacion de password", PASSWORD_UPDATED)
}
