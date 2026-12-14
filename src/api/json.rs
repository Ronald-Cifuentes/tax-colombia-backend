use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Request};
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

use super::Failure;
use crate::validation::normalized;

const REPLY_LIMIT: usize = 64 * 1024 * 1024;

pub struct Body(pub Value);

impl<S: Send + Sync> FromRequest<S> for Body {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        let content_type = request
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let parsed = if content_type.starts_with("multipart/form-data") {
            let mut multipart = Multipart::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?;
            let mut fields = Map::new();
            while let Some(field) = multipart
                .next_field()
                .await
                .map_err(IntoResponse::into_response)?
            {
                let name = field.name().unwrap_or_default().to_owned();
                if field.file_name().is_none() {
                    fields.insert(
                        name,
                        Value::String(field.text().await.map_err(IntoResponse::into_response)?),
                    );
                }
            }
            Value::Object(fields)
        } else {
            let bytes = Bytes::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?;
            if content_type.starts_with("application/x-www-form-urlencoded") {
                Value::Object(
                    form_urlencoded::parse(&bytes)
                        .map(|(name, value)| (name.into_owned(), Value::String(value.into_owned())))
                        .collect(),
                )
            } else {
                serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| Value::Object(Map::new()))
            }
        };
        Ok(Self(normalized(parsed, "")))
    }
}

pub async fn reply_json(response: Response) -> Result<Value, Failure> {
    let bytes = axum::body::to_bytes(response.into_body(), REPLY_LIMIT)
        .await
        .map_err(Failure::internal)?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
