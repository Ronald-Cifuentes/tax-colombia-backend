use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::Tenant;
use crate::api::{Body, Failure, Platform};
use crate::storage::Location;
use crate::validation::{self, Lookup, Rules};

pub const TEMPLATES: std::ops::RangeInclusive<u32> = 1..=8;

pub async fn list(State(platform): State<Platform>, _: Tenant) -> Json<Value> {
    let base = &platform.settings.public_url;
    let templates: Vec<Value> = TEMPLATES
        .map(|number| json!({"id": number.to_string(), "name": format!("template{number}.blade.php"), "image_url": format!("{base}/pdf/template{number}.png")}))
        .collect();
    Json(json!({"templates": templates}))
}

pub async fn select(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse("id required|string", &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let Some(number) = data["id"]
        .as_str()
        .and_then(|id| id.parse::<u32>().ok())
        .filter(|number| TEMPLATES.contains(number))
    else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "La plantilla no existe."})),
        )
            .into_response());
    };
    sqlx::query("UPDATE companies SET graphic_representation_template = ? WHERE id = ?")
        .bind(number)
        .bind(tenant.company.id)
        .execute(&platform.database)
        .await?;
    Ok(
        Json(json!({"success": true, "message": "Plantilla actualizada correctamente."}))
            .into_response(),
    )
}

fn image(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"GIF8")
}

pub async fn logo(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse("logo required|string", &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let decoded = STANDARD
        .decode(data["logo"].as_str().unwrap_or_default())
        .ok()
        .filter(|bytes| image(bytes));
    let Some(bytes) = decoded else {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"message": "The given data was invalid.", "errors": {"logo": "The base64 encoding is not valid."}})),
        )
            .into_response());
    };
    let company = &tenant.company;
    let name = format!(
        "{}{}.jpg",
        company.identification_number,
        company.dv.as_deref().unwrap_or_default()
    );
    let logo = Location::public(&company.identification_number, &name);
    let location = Failure::invariant(logo, "safe logo file name")?;
    platform.storage.write(&location, &bytes).await?;
    Ok(Json(json!({"success": true, "message": "Logo almacenado con éxito"})).into_response())
}
