use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Software, Tenant, by_identification, detailed};
use crate::api::{Body, Failure, Platform, retried};
use crate::colombian_time;
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
type_environment_id nullable|exists:type_environments,id
payroll_type_environment_id nullable|exists:type_environments,id
eqdocs_type_environment_id nullable|exists:type_environments,id
support_document_type_environment_id nullable|exists:type_environments,id
event_type_environment_id nullable|exists:type_environments,id
factura_ventas nullable|exists:type_environments,id
nomina nullable|exists:type_environments,id
pos nullable|exists:type_environments,id
documentos_soporte nullable|exists:type_environments,id
eventos_radian nullable|exists:type_environments,id
";

const MESSAGES: [(&str, &str); 10] = [
    (
        "type_environment_id.exists",
        "El ambiente de factura de ventas seleccionado no es válido.",
    ),
    (
        "payroll_type_environment_id.exists",
        "El ambiente de nómina seleccionado no es válido.",
    ),
    (
        "eqdocs_type_environment_id.exists",
        "El ambiente de POS seleccionado no es válido.",
    ),
    (
        "support_document_type_environment_id.exists",
        "El ambiente de documentos soporte seleccionado no es válido.",
    ),
    (
        "event_type_environment_id.exists",
        "El ambiente de eventos RADIAN seleccionado no es válido.",
    ),
    (
        "factura_ventas.exists",
        "El ambiente de factura de ventas seleccionado no es válido.",
    ),
    (
        "nomina.exists",
        "El ambiente de nómina seleccionado no es válido.",
    ),
    (
        "pos.exists",
        "El ambiente de POS seleccionado no es válido.",
    ),
    (
        "documentos_soporte.exists",
        "El ambiente de documentos soporte seleccionado no es válido.",
    ),
    (
        "eventos_radian.exists",
        "El ambiente de eventos RADIAN seleccionado no es válido.",
    ),
];

const SWITCHES: [(&str, &str, &str, &str); 4] = [
    (
        "type_environment_id",
        "factura_ventas",
        "UPDATE companies SET type_environment_id = ? WHERE id = ?",
        "UPDATE software SET url = ? WHERE id = ?",
    ),
    (
        "payroll_type_environment_id",
        "nomina",
        "UPDATE companies SET payroll_type_environment_id = ? WHERE id = ?",
        "UPDATE software SET url_payroll = ? WHERE id = ?",
    ),
    (
        "support_document_type_environment_id",
        "documentos_soporte",
        "UPDATE companies SET support_document_type_environment_id = ? WHERE id = ?",
        "UPDATE software SET url_support_document = ? WHERE id = ?",
    ),
    (
        "event_type_environment_id",
        "eventos_radian",
        "UPDATE companies SET event_type_environment_id = ? WHERE id = ?",
        "UPDATE software SET url_event = ? WHERE id = ?",
    ),
];

pub async fn store(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse(RULES, &[]).with_messages(&MESSAGES),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let Some(software) = Software::of_company(&platform.database, tenant.company.id).await? else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"success": false, "message": "No se ha configurado el software para esta empresa. Configure el software primero."})),
        )
            .into_response());
    };
    retried(|| async {
        let mut transaction = platform.database.begin().await?;
        for (technical, friendly, company_update, software_update) in SWITCHES {
            let chosen = [technical, friendly].iter().find_map(|field| {
                data.get(*field)
                    .filter(|value| !value.is_null())
                    .and_then(environment)
            });
            if let Some(environment) = chosen {
                sqlx::query(company_update)
                    .bind(environment)
                    .bind(tenant.company.id)
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query(software_update)
                    .bind(platform.settings.dian.for_environment(environment))
                    .bind(software.id)
                    .execute(&mut *transaction)
                    .await?;
            }
        }
        sqlx::query("UPDATE companies SET updated_at = ? WHERE id = ?")
            .bind(colombian_time::now())
            .bind(tenant.company.id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;

        Ok(())
    })
    .await?;
    let nit = &tenant.company.identification_number;
    let found = by_identification(&platform.database, nit).await?;
    let refreshed = Failure::invariant(found, "switched company")?;
    Ok(Json(json!({
        "success": true,
        "message": "Ambiente actualizado con éxito",
        "company": detailed(&platform.database, &refreshed).await?,
    }))
    .into_response())
}

fn environment(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}
