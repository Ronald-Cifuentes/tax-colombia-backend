use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian_signature::Credentials;
use dian_transmission::{
    DianResponse, GetNumberingRange, GetStatus, GetStatusEvent, GetStatusZip, GetXmlByDocumentKey,
    Operation,
};
use serde_json::{Value, json};

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{CertificateState, Software, Tenant, certificate_state};
use crate::dian_gateway::envelope_json;
use crate::documents::{self, Attachment, text};
use crate::plans::{self, Quota};
use crate::storage::Location;
use crate::validation::{self, Errors, Lookup, Rules};

#[cfg(test)]
mod tests;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/status/document/{track_id}", post(document_status))
        .route(
            "/ubl2.1/status/document/{track_id}/{folder}",
            post(document_status_into),
        )
        .route("/ubl2.1/status/zip/{track_id}", post(zip_status))
        .route(
            "/ubl2.1/status/zip/{track_id}/{folder}",
            post(zip_status_into),
        )
        .route("/ubl2.1/status/events-document/{track_id}", post(events))
        .route("/ubl2.1/xml/document/{track_id}", post(document_xml))
        .route(
            "/ubl2.1/xml/document/{track_id}/{folder}",
            post(document_xml_into),
        )
        .route("/ubl2.1/numbering-range", post(numbering_range))
}

pub struct Inquiry {
    pub credentials: Box<Credentials>,
    pub days_left: i64,
}

pub fn inquiry_of(state: CertificateState) -> Result<Inquiry, Response> {
    let refusal = |message: &str| {
        Err(
            Json(json!({"success": false, "message": message, "certificate_days_left": 0}))
                .into_response(),
        )
    };
    match state {
        CertificateState::Valid {
            credentials,
            days_left,
        } => Ok(Inquiry {
            credentials,
            days_left,
        }),
        CertificateState::Expired => refusal("El certificado digital ya se encuentra vencido..."),
        CertificateState::Missing | CertificateState::Unreadable(_) => {
            refusal("No se pudo obtener la fecha de expiración del certificado")
        }
    }
}

pub async fn prepared(
    platform: &Platform,
    tenant: &Tenant,
) -> Result<Result<Inquiry, Response>, Failure> {
    Ok(inquiry_of(
        certificate_state(platform, &tenant.company).await?,
    ))
}

pub struct Equipped {
    pub inquiry: Inquiry,
    pub software: Software,
}

pub async fn equipped(
    platform: &Platform,
    tenant: &Tenant,
    quota: Option<Quota>,
    unconfigured: &str,
) -> Result<Result<Equipped, Response>, Failure> {
    let refusal = match quota {
        Some(quota) => plans::refusal(&platform.database, &tenant.company, quota).await?,
        None => None,
    };
    if let Some(message) = refusal {
        return Ok(Err(
            Json(json!({"success": false, "message": message})).into_response()
        ));
    }
    let inquiry = match prepared(platform, tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let Some(software) = Software::of_company(&platform.database, tenant.company.id).await? else {
        return Ok(Err(Json(
            json!({"success": false, "message": unconfigured}),
        )
        .into_response()));
    };
    Ok(Ok(Equipped { inquiry, software }))
}

pub async fn ask<O: Operation>(
    platform: &Platform,
    tenant: &Tenant,
    inquiry: &Inquiry,
    operation: &O,
    environment: u64,
    transcript: Option<(&str, &str)>,
) -> Result<Result<String, Response>, Failure> {
    let (request, answer) =
        documents::exchange(platform, operation, &inquiry.credentials, environment).await?;
    answered(platform, tenant, &request, answer, transcript).await
}

async fn answered(
    platform: &Platform,
    tenant: &Tenant,
    request: &str,
    answer: Result<String, String>,
    transcript: Option<(&str, &str)>,
) -> Result<Result<String, Response>, Failure> {
    let Ok(answer) = answer else {
        return Ok(Err(Json(
            json!({"success": false, "message": documents::UNAVAILABLE}),
        )
        .into_response()));
    };
    if let Some((label, key)) = transcript {
        for (name, content) in [
            (format!("Req{label}-{key}.xml"), request),
            (format!("Rpta{label}-{key}.xml"), answer.as_str()),
        ] {
            let location = Location::public(&tenant.company.identification_number, &name)
                .ok_or_else(|| {
                    Failure::from(Errors::single("track_id", "El identificador no es válido."))
                })?;
            platform
                .storage
                .write(&location, content.as_bytes())
                .await?;
        }
    }
    if envelope_json(&answer).get("Envelope").is_none() {
        return Ok(Err(Json(json!({"success": false, "message": "El servicio DIAN no se encuentra disponible en el momento, reintente mas tarde..."})).into_response()));
    }
    Ok(Ok(answer))
}

async fn regenerate(
    platform: &Platform,
    tenant: &Tenant,
    inquiry: &Inquiry,
    response: &DianResponse,
    prefix: &str,
    environment: u64,
) -> Result<(String, String), Failure> {
    let code = response.xml_document_key.clone().unwrap_or_default();
    let file_name = response.xml_file_name.clone().unwrap_or_default();
    let signed = platform
        .storage
        .read_optional(Location::signed(
            tenant.company.id,
            &format!("{file_name}.xml"),
        ))
        .await?;
    let Some(signed) = signed else {
        return Ok((String::new(), String::new()));
    };
    let stored: Option<(u64, u32, String, u64, Option<String>, String)> = sqlx::query_as(
        "SELECT id, state_document_id, client, type_document_id, prefix, number FROM documents WHERE identification_number = ? AND cufe = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(&tenant.company.identification_number)
    .bind(&code)
    .fetch_optional(&platform.database)
    .await?;
    let receiver: Value = stored
        .as_ref()
        .and_then(|(.., client, _, _, _)| serde_json::from_str(client).ok())
        .unwrap_or(Value::Null);
    if let Some((id, 0, _, type_document_id, document_prefix, number)) = &stored {
        sqlx::query("UPDATE documents SET state_document_id = 1, updated_at = ? WHERE id = ?")
            .bind(colombian_time::now())
            .bind(id)
            .execute(&platform.database)
            .await?;
        let event = json!({"type_document_id": type_document_id, "prefix": document_prefix, "number": number, "cufe": code, "state_document_id": 1, "previous_state_document_id": 0});
        platform
            .webhooks
            .notify(tenant.company.id, crate::webhooks::STATE_CHANGED, event)
            .await?;
    }
    let text = String::from_utf8_lossy(&signed).into_owned();
    documents::attachment(&Attachment {
        platform,
        tenant,
        credentials: &inquiry.credentials,
        environment,
        signed: &text,
        answer: response,
        code: &code,
        receiver: &receiver,
        prefix,
    })
    .await
}

async fn status(
    platform: Platform,
    tenant: Tenant,
    track_id: String,
    data: Value,
) -> Result<Response, Failure> {
    let inquiry = match prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let flagged = |name: &str| data.get(name) == Some(&Value::Bool(true));
    let company = &tenant.company;
    let environment = company.environment_for(if flagged("is_payroll") {
        9
    } else if flagged("is_eqdoc") {
        15
    } else {
        1
    });
    let answer = match ask(
        &platform,
        &tenant,
        &inquiry,
        &GetStatus {
            track_id: &track_id,
        },
        environment,
        Some(("ZIP", &track_id)),
    )
    .await?
    {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    let prefix = data
        .get("atacheddocument_name_prefix")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (code, attached) = match GetStatus::response(&answer) {
        Ok(response) if response.is_valid && !flagged("is_payroll") => (
            response.xml_document_key.clone().unwrap_or_default(),
            regenerate(&platform, &tenant, &inquiry, &response, prefix, environment)
                .await?
                .1,
        ),
        Ok(response) if response.is_valid => (
            response.xml_document_key.clone().unwrap_or_default(),
            String::new(),
        ),
        _ => (String::new(), String::new()),
    };
    Ok(Json(json!({
        "message": "Consulta generada con éxito",
        "ResponseDian": envelope_json(&answer),
        "reqzip": stored_base64(&platform, &tenant, &format!("ReqZIP-{track_id}.xml")).await?,
        "rptazip": STANDARD.encode(&answer),
        "attacheddocument": STANDARD.encode(attached),
        "cufecude": code,
        "certificate_days_left": inquiry.days_left,
    }))
    .into_response())
}

pub async fn stored_base64(
    platform: &Platform,
    tenant: &Tenant,
    name: &str,
) -> Result<String, Failure> {
    let bytes = platform
        .storage
        .read_optional(Location::public(
            &tenant.company.identification_number,
            name,
        ))
        .await?;
    Ok(bytes
        .map(|bytes| STANDARD.encode(bytes))
        .unwrap_or_default())
}

async fn document_status(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(track_id): Path<String>,
    Body(data): Body,
) -> Result<Response, Failure> {
    status(platform, tenant, track_id, data).await
}

async fn document_status_into(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((track_id, _folder)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Response, Failure> {
    status(platform, tenant, track_id, data).await
}

pub async fn zip(
    platform: Platform,
    tenant: Tenant,
    track_id: String,
    data: Value,
) -> Result<Response, Failure> {
    let inquiry = match prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let answer = match ask(
        &platform,
        &tenant,
        &inquiry,
        &GetStatusZip {
            track_id: &track_id,
        },
        tenant.company.type_environment_id,
        Some(("ZIP", &track_id)),
    )
    .await?
    {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    let prefix = data
        .get("atacheddocument_name_prefix")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut attached = String::new();
    let mut code = String::new();
    for response in GetStatusZip::response(&answer)
        .unwrap_or_default()
        .iter()
        .filter(|response| response.is_valid)
    {
        code = response.xml_document_key.clone().unwrap_or_default();
        attached = regenerate(
            &platform,
            &tenant,
            &inquiry,
            response,
            prefix,
            tenant.company.type_environment_id,
        )
        .await?
        .1;
    }
    Ok(Json(json!({
        "message": "Consulta generada con éxito",
        "ResponseDian": envelope_json(&answer),
        "reqzip": stored_base64(&platform, &tenant, &format!("ReqZIP-{track_id}.xml")).await?,
        "rptazip": STANDARD.encode(&answer),
        "attacheddocument": STANDARD.encode(attached),
        "cufecude": code,
        "certificate_days_left": inquiry.days_left,
    }))
    .into_response())
}

async fn zip_status(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(track_id): Path<String>,
    Body(data): Body,
) -> Result<Response, Failure> {
    zip(platform, tenant, track_id, data).await
}

async fn zip_status_into(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((track_id, _folder)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Response, Failure> {
    zip(platform, tenant, track_id, data).await
}

async fn events(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(track_id): Path<String>,
) -> Result<Response, Failure> {
    let inquiry = match prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let environment = tenant.company.environment_for(8);
    Ok(match ask(&platform, &tenant, &inquiry, &GetStatusEvent { track_id: &track_id }, environment, None).await? {
        Ok(answer) => Json(json!({"success": true, "message": "Consulta generada con éxito", "ResponseDian": envelope_json(&answer), "certificate_days_left": inquiry.days_left})).into_response(),
        Err(refusal) => refusal,
    })
}

pub async fn xml_by_key(
    platform: &Platform,
    tenant: &Tenant,
    track_id: &str,
    data: &Value,
) -> Result<Result<(String, Inquiry), Response>, Failure> {
    let inquiry = match prepared(platform, tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let company = &tenant.company;
    let environment =
        company.environment_for(if data.get("is_event") == Some(&Value::Bool(true)) {
            8
        } else if data.get("is_payroll") == Some(&Value::Bool(true)) {
            9
        } else {
            1
        });
    Ok(ask(
        platform,
        tenant,
        &inquiry,
        &GetXmlByDocumentKey { track_id },
        environment,
        None,
    )
    .await?
    .map(|answer| (answer, inquiry)))
}

async fn xml(
    platform: Platform,
    tenant: Tenant,
    track_id: String,
    data: Value,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse(
            "is_payroll nullable|boolean\nis_event nullable|boolean",
            &[],
        ),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let (answer, inquiry) = match xml_by_key(&platform, &tenant, &track_id, &data).await? {
        Ok(found) => found,
        Err(refusal) => return Ok(refusal),
    };
    let envelope = envelope_json(&answer);
    let result =
        &envelope["Envelope"]["Body"]["GetXmlByDocumentKeyResponse"]["GetXmlByDocumentKeyResult"];
    Ok(Json(if result["Code"] == json!("100") {
        json!({"success": true, "message": "Consulta generada con éxito", "ResponseDian": envelope, "certificate_days_left": inquiry.days_left})
    } else {
        json!({"success": false, "message": "Consulta generada con éxito", "ResponseDian": result["Message"], "certificate_days_left": inquiry.days_left})
    })
    .into_response())
}

async fn document_xml(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(track_id): Path<String>,
    Body(data): Body,
) -> Result<Response, Failure> {
    xml(platform, tenant, track_id, data).await
}

async fn document_xml_into(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((track_id, _folder)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Response, Failure> {
    xml(platform, tenant, track_id, data).await
}

async fn numbering_range(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse("IDSoftware required|string\nGuardarEn nullable|string", &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let inquiry = match prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let nit = tenant.company.identification_number.clone();
    let software = data.get("IDSoftware").and_then(text).unwrap_or_default();
    let operation = GetNumberingRange {
        account_code: &nit,
        account_code_t: &nit,
        software_code: &software,
    };
    Ok(match ask(&platform, &tenant, &inquiry, &operation, tenant.company.type_environment_id, None).await? {
        Ok(answer) => Json(json!({"message": "Consulta generada con éxito", "ResponseDian": envelope_json(&answer), "certificate_days_left": inquiry.days_left})).into_response(),
        Err(refusal) => refusal,
    })
}
