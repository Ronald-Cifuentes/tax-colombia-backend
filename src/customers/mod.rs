use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use dian_transmission::GetAcquirer;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::access;
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{CertificateState, Tenant, by_identification, certificate_state};
use crate::dian_gateway::envelope_json;
use crate::documents::{self, Recipient, send_document_mail, text};
use crate::mail::{Letter, Smtp};
use crate::portals::recovery::{self, Party};
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
identification_number required|alpha_num|between:1,15
dv nullable|numeric|digits:1
name required|string
phone required|numeric|digits_between:7,10
address required|string
email required|string|email
sendnotification nullable|boolean
";

const FINAL_CONSUMER: &str = "222222222222";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/register-update-customer", put(register))
        .route("/customer/{document_type}/{nit}", get(acquirer))
        .route(
            "/change-customer-password/{identification_number}/{show_view}",
            post(retrieve_password),
        )
        .route("/send-email-customer", post(resend))
        .route("/send-email-customer/{show_view}", post(resend_with_view))
        .route("/ubl2.1/send-email", post(send_email))
}

struct Counterparty {
    identification_number: String,
    dv: Option<String>,
    name: Option<String>,
    phone: Option<String>,
    address: Option<String>,
    email: Option<String>,
}

impl Counterparty {
    fn of(data: &Value) -> Self {
        let field = |name: &str| data.get(name).and_then(text);
        Self {
            identification_number: field("identification_number").unwrap_or_default(),
            dv: field("dv"),
            name: field("name"),
            phone: field("phone"),
            address: field("address"),
            email: field("email"),
        }
    }
}

async fn upsert(
    platform: &Platform,
    tenant: &Tenant,
    counterparty: &Counterparty,
    notify: bool,
) -> Result<(), Failure> {
    let database = &platform.database;
    let company_id = tenant.company.id;
    sqlx::query("UPDATE customers SET companies_id = ? WHERE identification_number = ? AND companies_id IS NULL")
        .bind(company_id)
        .bind(&counterparty.identification_number)
        .execute(database)
        .await?;
    let now = colombian_time::now();
    let updated = sqlx::query(
        "UPDATE customers SET dv = ?, name = ?, phone = ?, address = ?, email = ?, updated_at = ? WHERE identification_number = ? AND companies_id = ?",
    )
    .bind(&counterparty.dv)
    .bind(&counterparty.name)
    .bind(&counterparty.phone)
    .bind(&counterparty.address)
    .bind(&counterparty.email)
    .bind(now)
    .bind(&counterparty.identification_number)
    .bind(company_id)
    .execute(database)
    .await?;
    if updated.rows_affected() > 0
        || exists(database, company_id, &counterparty.identification_number).await?
    {
        return Ok(());
    }
    let password = access::random_password(10);
    sqlx::query(
        "INSERT INTO customers (identification_number, dv, name, phone, address, email, password, companies_id, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&counterparty.identification_number)
    .bind(&counterparty.dv)
    .bind(&counterparty.name)
    .bind(&counterparty.phone)
    .bind(&counterparty.address)
    .bind(&counterparty.email)
    .bind(access::hash_password(&password))
    .bind(company_id)
    .bind(now)
    .bind(now)
    .execute(database)
    .await?;
    if let (true, false, Some(email)) = (
        notify,
        counterparty.identification_number == FINAL_CONSUMER,
        counterparty.email.as_deref(),
    ) {
        let html = format!(
            "<!doctype html><html lang=\"es\"><body><p>Señor(es),</p><p>{}</p><p>Le informamos que ha quedado registrado en nuestra plataforma de consulta de \
             documentos electronicos.</p><p>Password de Ingreso a la plataforma: {password}</p><p>Este es un sistema automático de aviso, por favor no responda \
             este mensaje al correo.</p></body></html>",
            documents::escape(counterparty.name.as_deref().unwrap_or_default())
        );
        let letter = Letter {
            to: email.to_owned(),
            subject: "Credenciales de Ingreso a la plataforma".to_owned(),
            html,
            attachments: Vec::new(),
        };
        if let Err(error) = platform
            .mail
            .send(
                &Smtp::resolve(None, &tenant.user, platform.mail.defaults()),
                letter,
            )
            .await
        {
            tracing::warn!(%error, "customer credentials email failed");
        }
    }
    Ok(())
}

async fn exists(
    database: &MySqlPool,
    company_id: u64,
    identification_number: &str,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM customers WHERE identification_number = ? AND companies_id = ?",
    )
    .bind(identification_number)
    .bind(company_id)
    .fetch_one(database)
    .await?;
    Ok(count > 0)
}

pub async fn register_counterparty(
    platform: &Platform,
    tenant: &Tenant,
    data: &Value,
    party: &Value,
) -> Result<(), Failure> {
    let counterparty = Counterparty::of(party);
    let flag = |field: &str| {
        matches!(data.get(field), Some(Value::Bool(true)))
            || data.get(field).and_then(text).as_deref() == Some("1")
    };
    let notify = if platform.settings.documents.send_customer_credentials {
        flag("sendmail")
    } else {
        flag("send_customer_credentials")
    };
    upsert(platform, tenant, &counterparty, notify).await
}

async fn register(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse(RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let notify = matches!(data.get("sendnotification"), Some(Value::Bool(true)));
    upsert(&platform, &tenant, &Counterparty::of(&data), notify).await?;
    Ok(Json(
        json!({"success": true, "message": "Cliente creado/actualizado con exito."}),
    ))
}

async fn acquirer(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((document_type, nit)): Path<(String, String)>,
) -> Result<Response, Failure> {
    let CertificateState::Valid { credentials, .. } =
        certificate_state(&platform, &tenant.company).await?
    else {
        return Ok((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"success": false, "message": "Error processing Dian response", "error": "certificate"}))).into_response());
    };
    let operation = GetAcquirer {
        identification_type: &document_type,
        identification_number: &nit,
    };
    let (_, answer) = documents::exchange(
        &platform,
        &operation,
        &credentials,
        tenant.company.type_environment_id,
    )
    .await?;
    let Ok(answer) = answer else {
        return Ok(
            Json(json!({"success": false, "message": documents::UNAVAILABLE})).into_response(),
        );
    };
    let envelope = envelope_json(&answer);
    if let Some(fault) = envelope["Envelope"]["Body"].get("Fault") {
        let reason = fault["Reason"]["Text"]["_value"]
            .as_str()
            .or_else(|| fault["Reason"]["Text"].as_str())
            .unwrap_or("Unknown error");
        let code = fault["Code"]["Value"].as_str().unwrap_or("Unknown code");
        return Ok((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                json!({"success": false, "message": format!("Dian Error: {reason}"), "code": code}),
            ),
        )
            .into_response());
    }
    let result = &envelope["Envelope"]["Body"]["GetAcquirerResponse"]["GetAcquirerResult"];
    let status = result["StatusCode"].clone();
    let message = result["Message"].clone();
    Ok(Json(if status == json!("404") {
        json!({"success": false, "message": message, "status": status})
    } else {
        json!({"success": true, "message": message, "ResponseDian": envelope["Envelope"]["Body"], "status": status})
    })
    .into_response())
}

async fn retrieve_password(
    State(platform): State<Platform>,
    Path((identification_number, _show_view)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    let (success, message) =
        recovery::request(&platform, Party::Customer, &identification_number).await?;
    Ok(Json(json!({"success": success, "message": message})))
}

async fn deliver(
    platform: &Platform,
    tenant: &Tenant,
    data: &Value,
    to_owner: bool,
) -> Result<Json<Value>, Failure> {
    let prefix = data.get("prefix").and_then(text);
    let number = data.get("number").and_then(text).unwrap_or_default();
    let Some(document) = documents::find_accepted(
        &platform.database,
        &tenant.company.identification_number,
        prefix.as_deref(),
        &number,
    )
    .await?
    else {
        return Ok(Json(json!({
            "message": format!("Documento {}-{number} no existe en la base de datos.", prefix.unwrap_or_default()),
            "success": false,
        })));
    };
    let attached =
        documents::attached_of(platform, &tenant.company.identification_number, &document).await?;
    let customer: Option<(Option<String>, Option<String>)> = sqlx::query_as("SELECT name, email FROM customers WHERE identification_number = ? AND companies_id = ? LIMIT 1")
        .bind(&document.customer)
        .bind(tenant.company.id)
        .fetch_optional(&platform.database)
        .await?;
    let (name, email) = customer.unwrap_or_default();
    let primary = if to_owner {
        email.clone()
    } else {
        data.get("alternate_email").and_then(text).or(email.clone())
    };
    let mut recipients: Vec<String> =
        if data.get("only_send_to_cc_list") == Some(&Value::Bool(true)) {
            Vec::new()
        } else {
            primary.into_iter().collect()
        };
    recipients.extend(
        data.get("email_cc_list")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                entry
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| entry.as_str())
                    .map(str::to_owned)
            }),
    );
    if to_owner {
        recipients.push(tenant.user.email.clone());
    }
    for email in recipients.iter().take(20) {
        let recipient = Recipient {
            email,
            name: name.as_deref().unwrap_or_default(),
            identification_number: &document.customer,
            portal: true,
        };
        send_document_mail(platform, tenant, &document, &attached, &recipient, data)
            .await
            .map_err(Failure::internal)?;
    }
    documents::mark_mailed(&platform.database, document.id).await?;
    Ok(Json(
        json!({"message": "Envio realizado con éxito", "success": true}),
    ))
}

async fn send_email(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    validation::validate(
        &data,
        &Rules::parse(
            "prefix nullable|string\nnumber required\nalternate_email nullable|email",
            &[],
        ),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    deliver(&platform, &tenant, &data, false).await
}

async fn public_resend(platform: Platform, data: Value) -> Result<Json<Value>, Failure> {
    let nit = data
        .get("company_idnumber")
        .and_then(text)
        .unwrap_or_default();
    let Some(tenant) = by_identification(&platform.database, &nit).await? else {
        return Ok(Json(
            json!({"message": "Esta compañia no existe en la base de datos.", "success": false}),
        ));
    };
    deliver(&platform, &tenant, &data, true).await
}

async fn resend(
    State(platform): State<Platform>,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    public_resend(platform, data).await
}

async fn resend_with_view(
    State(platform): State<Platform>,
    Path(_show_view): Path<String>,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    public_resend(platform, data).await
}
