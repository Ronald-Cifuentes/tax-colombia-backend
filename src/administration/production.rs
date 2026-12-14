use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use dian_transmission::GetNumberingRange;
use serde_json::{Value, json};

use super::{Administrator, Refusal, managed};
use crate::api::{Body, Failure, Platform, reply_json};
use crate::companies::{Software, Tenant};
use crate::dian_gateway::envelope_json;
use crate::documents::text;
use crate::documents::{self, Delivery};
use crate::inquiries;

fn family_field<'a>(family: &str, fields: &[(&'a str, &'a str)]) -> Result<&'a str, Refusal> {
    fields
        .iter()
        .find(|(name, _)| *name == family)
        .map(|(_, field)| *field)
        .ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "Tipo de documento no soportado."))
}

async fn relayed(response: Response) -> Result<Json<Value>, Refusal> {
    let status = response.status();
    let body = reply_json(response).await?;
    if status.is_success() {
        Ok(Json(json!({"message": body["message"]})))
    } else {
        Err(
            crate::api::Failure::Invalid(crate::validation::Errors::single(
                "id",
                body["message"].as_str().unwrap_or("Datos inválidos."),
            ))
            .into(),
        )
    }
}

pub async fn software(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((nit, family)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let (identifier, pin) = match family.as_str() {
        "invoice" => ("id", "pin"),
        _ => (
            family_field(&family, &[("support", "idsupportdocument")])?,
            "pinsupportdocument",
        ),
    };
    let request =
        json!({identifier: data.get("id").and_then(text), pin: data.get("pin").and_then(text)});
    let response = crate::companies::software::store(State(platform), tenant, Body(request))
        .await
        .into_response();
    relayed(response).await
}

pub async fn environment(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path((nit, family)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let field = family_field(
        &family,
        &[
            ("invoice", "type_environment_id"),
            ("support", "support_document_type_environment_id"),
            ("event", "event_type_environment_id"),
        ],
    )?;
    let request = json!({field: data.get("environment_id").and_then(text)});
    let response = crate::companies::environments::store(State(platform), tenant, Body(request))
        .await
        .into_response();
    relayed(response).await
}

fn failed(message: &str) -> Json<Value> {
    Json(json!({"error": message}))
}

fn test_invoice(number: u64) -> Value {
    let now = crate::colombian_time::now();
    let (date, time) = (
        now.format("%Y-%m-%d").to_string(),
        now.format("%H:%M:%S").to_string(),
    );
    let line = |code: &str, description: &str| {
        json!({
            "unit_measure_id": 70, "invoiced_quantity": "1", "line_extension_amount": "1000.00", "free_of_charge_indicator": false,
            "description": description, "code": code, "type_item_identification_id": 4, "price_amount": "1000.00", "base_quantity": "1",
            "tax_totals": [{"tax_id": 1, "tax_amount": "190.00", "taxable_amount": "1000.00", "percent": "19.00"}]
        })
    };
    json!({
        "number": number, "type_document_id": 1, "date": date, "time": time, "resolution_number": 18_760_000_001_u64, "prefix": "SETP",
        "customer": {"identification_number": "900428042", "name": "TAMPAC TECNOLOGÍA EN AUTOMATIZACIÓN SAS"},
        "payment_form": {"payment_form_id": 1, "payment_method_id": 30, "payment_due_date": date, "duration_measure": "30"},
        "legal_monetary_totals": {"line_extension_amount": "2000.00", "tax_exclusive_amount": "2000.00", "tax_inclusive_amount": "2380.00", "payable_amount": "2380.00"},
        "tax_totals": [{"tax_id": 1, "tax_amount": "380.00", "percent": "19", "taxable_amount": "2000.00"}],
        "invoice_lines": [line("PRUEBA1", "Producto de prueba 1"), line("PRUEBA2", "Producto de prueba 2")]
    })
}

async fn send_test_set(
    platform: Platform,
    tenant: Tenant,
    test_set: String,
) -> Result<Json<Value>, Refusal> {
    if test_set.is_empty() {
        return Ok(failed("Debe ingresar el TestSetId entregado por la DIAN."));
    }
    let request = Body(json!({"type_document_id": 1, "prefix": "SETP"}));
    let next =
        documents::next_consecutive(State(platform.clone()), tenant.clone(), request).await?;
    let number = next.0["number"].as_u64().unwrap_or(990_000_001);
    let kind = documents::KINDS.iter().find(|kind| kind.path == "invoice");
    let invoice = Failure::invariant(kind, "invoice kind")?;
    let response = documents::issue(
        platform,
        tenant,
        invoice,
        Body(test_invoice(number)),
        Delivery::TestSet(test_set),
    )
    .await?;
    let result = reply_json(response).await?;
    let zipkey = &result["ResponseDian"]["Envelope"]["Body"]["SendTestSetAsyncResponse"]["SendTestSetAsyncResult"]
        ["ZipKey"];
    Ok(match zipkey.as_str().filter(|zipkey| !zipkey.is_empty()) {
        Some(zipkey) => Json(json!({"success": true, "zipkey": zipkey})),
        None => failed(result["message"].as_str().unwrap_or("No se obtuvo ZipKey.")),
    })
}

fn joined(value: &Value) -> String {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join("<br>"),
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn zip_outcome(data: &Value) -> Json<Value> {
    let response = &data["ResponseDian"]["Envelope"]["Body"]["GetStatusZipResponse"]["GetStatusZipResult"]
        ["DianResponse"];
    if response["IsValid"] != "false" {
        return Json(json!({"success": true, "zipkey_status": data}));
    }
    let description = response["StatusDescription"]
        .as_str()
        .unwrap_or("Error desconocido");
    if description.to_lowercase().contains("proceso de validación") {
        return failed(
            "El documento está en proceso de validación en la DIAN. Por favor, espera unos minutos y vuelve a consultar el ZipKey.",
        );
    }
    let message = [
        description.to_owned(),
        joined(&response["StatusMessage"]),
        joined(&response["ErrorMessage"]["string"]),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("<br>");
    failed(&message)
}

async fn check_zip(
    platform: Platform,
    tenant: Tenant,
    zipkey: String,
) -> Result<Json<Value>, Refusal> {
    if zipkey.is_empty() {
        return Ok(failed("No se recibió ZipKey."));
    }
    let request =
        json!({"sendmail": false, "sendmailtome": false, "is_payroll": false, "is_eqdoc": false});
    let response = inquiries::zip(platform, tenant, zipkey, request).await?;
    Ok(zip_outcome(&reply_json(response).await?))
}

async fn promote(platform: Platform, tenant: Tenant, kind: &str) -> Result<Json<Value>, Refusal> {
    let Ok(field) = family_field(
        kind,
        &[
            ("invoice", "type_environment_id"),
            ("support", "support_document_type_environment_id"),
            ("event", "event_type_environment_id"),
        ],
    ) else {
        return Ok(failed(
            "Tipo de documento no válido para el cambio de ambiente.",
        ));
    };
    let response =
        crate::companies::environments::store(State(platform), tenant, Body(json!({field: 1})))
            .await
            .into_response();
    Ok(Json(
        json!({"success": true, "env_result": reply_json(response).await?}),
    ))
}

pub async fn process(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let kind = data
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("invoice");
    if matches!(kind, "pos" | "payroll") {
        return Ok(failed(
            "Nomina y Documentos equivalentes no estan disponibles en la version Community.",
        ));
    }
    let field = |name: &str| {
        data.get(name)
            .and_then(text)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    match field("step").as_str() {
        "1" | "" => Box::pin(send_test_set(platform, tenant, field("test_set_id"))).await,
        "2" => check_zip(platform, tenant, field("zipkey")).await,
        "3" => promote(platform, tenant, kind).await,
        _ => Ok(failed("Petición inválida.")),
    }
}

pub async fn numbering_ranges(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
    Body(data): Body,
) -> Result<Response, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let software = Software::of_company(&platform.database, tenant.company.id).await?;
    let support = data.get("type").and_then(serde_json::Value::as_str) == Some("support");
    let identifier = software
        .map(|software| {
            if support {
                software.identifier_support_document.unwrap_or_default()
            } else {
                software.identifier
            }
        })
        .unwrap_or_default();
    let inquiry = match inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let nit = &tenant.company.identification_number;
    let operation = GetNumberingRange {
        account_code: nit,
        account_code_t: nit,
        software_code: &identifier,
    };
    Ok(
        match inquiries::ask(
            &platform,
            &tenant,
            &inquiry,
            &operation,
            tenant.company.type_environment_id,
            None,
        )
        .await?
        {
            Ok(answer) => Json(json!({"ResponseDian": envelope_json(&answer)})).into_response(),
            Err(refusal) => refusal,
        },
    )
}
