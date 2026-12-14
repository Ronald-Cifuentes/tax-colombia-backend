use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::validation::Errors;

const SERVER_ERROR: &str = "Error interno del servidor";

#[derive(Debug)]
pub enum Failure {
    Unauthenticated,
    Disabled,
    Forbidden(String),
    NotFound(String),
    Invalid(Errors),
    TooManyRequests(u64),
    Contention(String),
    Internal(String),
}

impl Failure {
    pub fn internal(error: impl std::fmt::Display) -> Self {
        Self::Internal(error.to_string())
    }

    pub fn rejected(error: impl std::fmt::Display) -> Self {
        Self::Invalid(Errors::single("request", error.to_string()))
    }

    pub fn invariant<T>(value: Option<T>, expectation: &'static str) -> Result<T, Self> {
        value.ok_or_else(|| Self::Internal(format!("broken invariant: {expectation}")))
    }
}

const RETRY_PAUSES: [u64; 3] = [10, 40, 160];

#[must_use]
pub fn contended(number: Option<u32>) -> bool {
    matches!(number, Some(1205 | 1213))
}

impl Failure {
    #[must_use]
    pub fn classified(contended: bool, message: String) -> Self {
        if contended {
            Self::Contention(message)
        } else {
            Self::Internal(message)
        }
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        let number = error
            .as_database_error()
            .and_then(|database| database.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>())
            .map(sqlx::mysql::MySqlDatabaseError::number);
        Self::classified(contended(number.map(u32::from)), error.to_string())
    }
}

pub async fn retried<T, F, Fut>(mut attempt: F) -> Result<T, Failure>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, Failure>>,
{
    for pause in RETRY_PAUSES {
        match attempt().await {
            Err(Failure::Contention(message)) => {
                tracing::warn!(%message, pause, "database contention, retrying the transaction");
                tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
            }
            outcome => return outcome,
        }
    }
    attempt().await
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::internal(error)
    }
}

impl From<Errors> for Failure {
    fn from(errors: Errors) -> Self {
        Self::Invalid(errors)
    }
}

fn exception(status: StatusCode, error: &str) -> Response {
    reply(
        status,
        json!({"success": false, "message": SERVER_ERROR, "error": error}),
    )
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Unauthenticated => exception(StatusCode::UNAUTHORIZED, "Unauthenticated."),
            Self::Disabled => reply(
                StatusCode::FORBIDDEN,
                json!({"code": 403, "status": false, "message": "Access to this route is disabled."}),
            ),
            Self::Forbidden(message) => reply(
                StatusCode::FORBIDDEN,
                json!({"success": false, "message": message}),
            ),
            Self::NotFound(message) => reply(
                StatusCode::NOT_FOUND,
                json!({"success": false, "message": message}),
            ),
            Self::Invalid(errors) => {
                let mut body =
                    json!({"success": false, "message": SERVER_ERROR, "error": errors.summary()});
                body["errors"] = errors.fields();
                reply(StatusCode::UNPROCESSABLE_ENTITY, body)
            }
            Self::TooManyRequests(retry_after) => {
                let mut response = exception(StatusCode::TOO_MANY_REQUESTS, "Too Many Attempts.");
                response
                    .headers_mut()
                    .insert("retry-after", retry_after.into());
                response
            }
            Self::Contention(error) => {
                tracing::error!(%error, "database contention persisted");
                let mut response = exception(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Database busy, retry the request.",
                );
                response.headers_mut().insert("retry-after", 1.into());
                response
            }
            Self::Internal(error) => {
                tracing::error!(%error, "request failed");
                exception(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
            }
        }
    }
}

fn reply(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}
