use axum::extract::{FromRequest, Multipart, Request};
use axum::response::{IntoResponse, Response};

pub struct Upload(pub Option<(String, Vec<u8>)>);

impl<S: Send + Sync> FromRequest<S> for Upload {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        let mut multipart = Multipart::from_request(request, state)
            .await
            .map_err(IntoResponse::into_response)?;
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(IntoResponse::into_response)?
        {
            let Some(name) = field.file_name().map(str::to_owned) else {
                continue;
            };
            let bytes = field.bytes().await.map_err(IntoResponse::into_response)?;
            return Ok(Self(Some((name, bytes.to_vec()))));
        }
        Ok(Self(None))
    }
}
