use axum::Json;
use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use serde_json::{Value, json};

use crate::api::{Failure, Platform};
use crate::companies::{self, Company, User};
use crate::validation::Errors;

mod companies_admin;
mod documents_admin;
pub mod logbook;
mod production;
mod resolutions_admin;
mod session;

#[cfg(test)]
mod tests;

pub use documents_admin::received_item;
pub use session::{Administrator, issue_session, session_subject, signed_in};

const PER_PAGE: u64 = 20;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route(
            "/session",
            get(session::current)
                .post(session::open)
                .delete(session::close),
        )
        .route("/catalogs", get(companies_admin::catalogs))
        .route("/taxes", get(companies_admin::taxes))
        .route("/companies", get(companies_admin::list))
        .route("/companies/records", get(companies_admin::records))
        .route(
            "/companies/{reference}",
            get(companies_admin::profile).put(companies_admin::update),
        )
        .route(
            "/companies/{reference}/mail-settings",
            get(companies_admin::mail_settings).put(companies_admin::store_mail_settings),
        )
        .route(
            "/companies/{reference}/documents",
            get(documents_admin::issued),
        )
        .route(
            "/companies/{reference}/documents/{cufe}/xml",
            get(documents_admin::status),
        )
        .route(
            "/companies/{reference}/received-documents",
            get(documents_admin::received),
        )
        .route("/documents/{id}/state", post(documents_admin::accept))
        .route("/documents/records", get(documents_admin::records))
        .route(
            "/documents/download/{kind}/{file}",
            get(documents_admin::download),
        )
        .route(
            "/companies/{reference}/resolutions",
            get(resolutions_admin::list).post(resolutions_admin::create),
        )
        .route(
            "/companies/{reference}/resolutions/{id}",
            put(resolutions_admin::update),
        )
        .route(
            "/companies/{reference}/resolutions/{id}/environment",
            patch(resolutions_admin::environment),
        )
        .route(
            "/companies/{reference}/software/{family}",
            put(production::software),
        )
        .route(
            "/companies/{reference}/environments/{family}",
            put(production::environment),
        )
        .route(
            "/companies/{reference}/production/numbering-ranges",
            post(production::numbering_ranges),
        )
        .route(
            "/companies/{reference}/production/process",
            post(production::process),
        )
        .route("/companies/rut", post(crate::rut::extract))
        .route("/logs", get(logbook::index))
        .route("/logs/{file}/download", get(logbook::download))
        .route("/logs/{file}/clean", post(logbook::clean))
        .route("/logs/{file}", delete(logbook::remove))
        .nest("/portals", crate::portals::routes())
        .layer(axum::middleware::from_fn(guard))
}

pub struct Refusal(StatusCode, Value);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

impl Refusal {
    #[must_use]
    pub fn new(status: StatusCode, message: &str) -> Self {
        Self(status, json!({"message": message}))
    }

    #[must_use]
    pub fn notice(status: StatusCode, title: &str, message: &str) -> Self {
        Self(status, json!({"title": title, "message": message}))
    }
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Unauthenticated => Self::new(StatusCode::UNAUTHORIZED, "Unauthenticated."),
            Failure::Disabled => {
                Self::new(StatusCode::FORBIDDEN, "Access to this route is disabled.")
            }
            Failure::Forbidden(message) => Self::new(StatusCode::FORBIDDEN, &message),
            Failure::NotFound(message) => Self::new(StatusCode::NOT_FOUND, &message),
            Failure::Invalid(errors) => Self(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({"message": "The given data was invalid.", "errors": errors.fields()}),
            ),
            Failure::TooManyRequests(_) | Failure::Contention(_) | Failure::Internal(_) => {
                tracing::error!("administration request failed");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Server Error")
            }
        }
    }
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        Failure::from(error).into()
    }
}

impl From<Errors> for Refusal {
    fn from(errors: Errors) -> Self {
        Failure::from(errors).into()
    }
}

impl From<std::io::Error> for Refusal {
    fn from(error: std::io::Error) -> Self {
        Failure::from(error).into()
    }
}

pub async fn guard(request: Request, next: Next) -> Response {
    let safe = matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    if safe || request.headers().contains_key("x-requested-with") {
        next.run(request).await
    } else {
        Refusal::new(
            StatusCode::FORBIDDEN,
            "Las solicitudes de la administración deben enviar X-Requested-With.",
        )
        .into_response()
    }
}

#[must_use]
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
}

#[must_use]
pub fn set_cookie(name: &str, value: &str, max_age: Option<i64>) -> HeaderValue {
    let lifetime = max_age
        .map(|seconds| format!("; Max-Age={seconds}"))
        .unwrap_or_default();
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; Secure; SameSite=Lax{lifetime}"
    ))
    .expect("cookie values are ASCII")
}

#[must_use]
pub fn paginated(data: Vec<Value>, total: i64, page: u64) -> Value {
    paginated_by(data, total, page, PER_PAGE)
}

#[must_use]
pub fn paginated_by(data: Vec<Value>, total: i64, page: u64, per_page: u64) -> Value {
    let total = u64::try_from(total).unwrap_or_default();
    json!({"data": Value::Array(data), "current_page": page, "last_page": total.div_ceil(per_page).max(1), "total": total})
}

#[must_use]
pub fn page_of(query: &std::collections::HashMap<String, String>) -> u64 {
    query
        .get("page")
        .and_then(|page| page.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1)
}

pub fn user_json(platform: &Platform, user: &User) -> Value {
    let stored = user.api_token.as_deref().unwrap_or_default();
    let token = platform
        .vault
        .reveal_token(stored)
        .or_else(|| (!stored.is_empty()).then(|| stored.to_owned()));
    json!({"id": user.id, "name": user.name, "email": user.email, "api_token": token, "is_platform_admin": user.id == 1})
}

pub async fn managed(
    platform: &Platform,
    administrator: &Administrator,
    nit: &str,
) -> Result<companies::Tenant, Refusal> {
    let tenant = companies::by_identification(&platform.database, nit)
        .await?
        .ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "Empresa no encontrada."))?;
    administrator.authorize(&tenant.company)?;
    Ok(tenant)
}

impl Administrator {
    pub fn authorize(&self, company: &Company) -> Result<(), Refusal> {
        let owns = self
            .company
            .as_ref()
            .is_some_and(|own| own.id == company.id);
        (self.is_platform_admin() || owns)
            .then_some(())
            .ok_or_else(|| {
                Refusal::new(
                    StatusCode::FORBIDDEN,
                    "No tienes permiso para administrar esta empresa.",
                )
            })
    }
}
