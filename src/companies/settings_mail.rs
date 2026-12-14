use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use super::Tenant;
use crate::api::Platform;
use crate::mail::Smtp;

pub async fn show(State(platform): State<Platform>, tenant: Tenant) -> Json<Value> {
    let custom = Smtp::of_user(&tenant.user);
    let message = if custom.is_some() {
        "Configuración de envíos de e-mail personalizada para la empresa."
    } else {
        "No tiene configuración personalizada para esta empresa. Se está usando la configuración general."
    };
    let smtp = custom.unwrap_or_else(|| Smtp::defaults(&platform.settings.mail));
    Json(json!({
        "message": message,
        "success": true,
        "MAIL_DRIVER": "smtp",
        "MAIL_HOST": smtp.host,
        "MAIL_PORT": smtp.port,
        "MAIL_USERNAME": smtp.username,
        "MAIL_PASSWORD": "********",
        "MAIL_ENCRYPTION": smtp.encryption,
        "MAIL_FROM_ADDRESS": smtp.from_address,
        "MAIL_FROM_NAME": smtp.from_name,
    }))
}
