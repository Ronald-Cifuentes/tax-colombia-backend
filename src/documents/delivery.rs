use axum::Json;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian::attached_document::{Container, render_attached_document};
use dian::header::{Issuer, Moment};
use dian::parties::Customer;
use dian_signature::{Credentials, EnvelopedSignature, sign_document};
use dian_transmission::{DianResponse, Operation, SendBillSync};
use serde_json::{Value, json};

use super::files::{Names, attached_name, read_public, write_public};
use super::letters::{Recipient, send_document_mail};
use super::pipeline::{Files, Issued, engine_company, exchange, issuer_codes};
use super::printing::{self, Printing};
use super::record::{self, changed};
use super::text;
use crate::api::{Failure, Platform};
use crate::companies::Tenant;
use crate::dian_gateway::envelope_json;
use crate::whatsapp;

pub async fn print(issued: &Issued<'_>, names: &Names) -> Result<String, Failure> {
    let context = issued.context;
    let printing = Printing {
        tenant: context.tenant,
        range: context.range,
        family: context.kind.family,
        request: issued.signed.request.clone(),
        stamped: issued.signed.stamped.clone(),
        date: context.date.clone(),
        time: context.time.clone(),
    };
    let rendered = printing::render(issued.platform, printing).await?;
    write_public(
        issued.platform,
        &context.tenant.company.identification_number,
        &names.pdf,
        &rendered,
    )
    .await?;
    Ok(names.pdf.clone())
}

pub struct Attachment<'a> {
    pub platform: &'a Platform,
    pub tenant: &'a Tenant,
    pub credentials: &'a Credentials,
    pub environment: u64,
    pub signed: &'a str,
    pub answer: &'a DianResponse,
    pub code: &'a str,
    pub receiver: &'a Value,
    pub prefix: &'a str,
}

pub async fn attachment(attachment: &Attachment<'_>) -> Result<(String, String), Failure> {
    let engine_company = engine_company(attachment.tenant);
    let currency_id = attachment.tenant.company.type_currency_id;
    let (environment, currency) = issuer_codes(attachment.environment, currency_id)?;
    let issuer = Issuer {
        company: &engine_company,
        software_id: "",
        environment,
        currency,
        catalog_url: "",
    };
    let response = STANDARD
        .decode(
            attachment
                .answer
                .xml_base64_bytes
                .as_deref()
                .unwrap_or_default(),
        )
        .map_err(Failure::internal)?;
    let response = String::from_utf8_lossy(&response).into_owned();
    let receiver = serde_json::from_value::<Customer>(attachment.receiver.clone())
        .ok()
        .map(|customer| customer.party());
    let now = crate::colombian_time::now();
    let (date, time) = (
        now.format("%Y-%m-%d").to_string(),
        now.format("%H:%M:%S").to_string(),
    );
    let container = Container {
        document: attachment.signed,
        application_response: &response,
        code: attachment.code,
    };
    let unsigned = render_attached_document(
        &container,
        &issuer,
        receiver.as_ref(),
        Moment {
            date: &date,
            time: &time,
        },
    )
    .map_err(Failure::internal)?;
    let signing_time = format!("{date}T{time}.000-05:00");
    let signature = EnvelopedSignature {
        credentials: attachment.credentials,
        extension_content_position: super::pipeline::signature_slot(&unsigned),
        signing_time: &signing_time,
        claimed_role: "supplier",
    };
    let signed = sign_document(&unsigned, &signature).map_err(Failure::internal)?;
    let name = format!(
        "{}{}",
        attachment.prefix,
        attached_name(
            attachment
                .answer
                .xml_file_name
                .as_deref()
                .unwrap_or_default()
        )
    );
    write_public(
        attachment.platform,
        &attachment.tenant.company.identification_number,
        &format!("{name}.xml"),
        signed.as_bytes(),
    )
    .await?;
    Ok((name, signed))
}

async fn attach(
    issued: &Issued<'_>,
    answer: &DianResponse,
    code: &str,
) -> Result<(String, String), Failure> {
    let context = issued.context;
    let receiver = &issued.signed.request[context.line.counterparty()];
    attachment(&Attachment {
        platform: issued.platform,
        tenant: context.tenant,
        credentials: context.credentials,
        environment: context.environment,
        signed: &issued.signed.xml,
        answer,
        code,
        receiver,
        prefix: issued
            .signed
            .request
            .get("atacheddocument_name_prefix")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    })
    .await
}

async fn annexes(issued: &Issued<'_>, attached: &str) -> Result<(), Failure> {
    let nit = &issued.context.tenant.company.identification_number;
    for (index, annex) in issued
        .signed
        .request
        .get("annexes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let extension = annex
            .get("extension")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let content = annex
            .get("document")
            .and_then(Value::as_str)
            .and_then(|document| STANDARD.decode(document).ok());
        if let (Some(content), true) = (
            content,
            extension.chars().all(char::is_alphanumeric) && !extension.is_empty(),
        ) {
            write_public(
                issued.platform,
                nit,
                &format!("anx-{}-{attached}.{extension}", index + 1),
                &content,
            )
            .await?;
        }
    }
    Ok(())
}

async fn mail(issued: &Issued<'_>, document_id: u64, attached: &str) -> Result<bool, Failure> {
    let data = &issued.signed.request;
    let wanted = matches!(data.get("sendmail"), Some(Value::Bool(true)))
        || data.get("sendmail").and_then(text).as_deref() == Some("1");
    let context = issued.context;
    let counterparty = &data[context.line.counterparty()];
    let nit = counterparty
        .get("identification_number")
        .and_then(text)
        .unwrap_or_default();
    let point_of_sale = data.get("email_pos_customer").and_then(Value::as_str);
    if !wanted || (nit == "222222222222" && point_of_sale.is_none()) {
        return Ok(false);
    }
    let document = record::by_id(&issued.platform.database, document_id).await?;
    let name = counterparty.get("name").and_then(text).unwrap_or_default();
    let primary = point_of_sale
        .map(str::to_owned)
        .or_else(|| counterparty.get("email").and_then(text))
        .unwrap_or_default();
    let mut recipients = vec![(primary, true)];
    if matches!(data.get("sendmailtome"), Some(Value::Bool(true))) {
        recipients.push((context.tenant.user.email.clone(), false));
    }
    recipients.extend(
        data.get("email_cc_list")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("email").and_then(Value::as_str))
            .map(|email| (email.to_owned(), false)),
    );
    let mut delivered = true;
    for (email, portal) in recipients {
        let recipient = Recipient {
            email: &email,
            name: &name,
            identification_number: &nit,
            portal,
        };
        if let Err(error) = send_document_mail(
            issued.platform,
            context.tenant,
            &document,
            attached,
            &recipient,
            data,
        )
        .await
        {
            tracing::warn!(%error, "document email failed");
            delivered = false;
        }
    }
    if delivered {
        record::mailed(&issued.platform.database, document_id).await?;
    }
    Ok(delivered)
}

async fn whatsapp(issued: &Issued<'_>, names: &Names, accepted: bool) -> Result<Value, Failure> {
    let data = &issued.signed.request;
    if !accepted || !matches!(data.get("send_whatsapp"), Some(Value::Bool(true))) {
        return Ok(Value::Null);
    }
    let company = &issued.context.tenant.company;
    let pdf = read_public(issued.platform, &company.identification_number, &names.pdf)
        .await?
        .map(|bytes| STANDARD.encode(bytes))
        .unwrap_or_default();
    let number = data["customer"]
        .get("phone")
        .and_then(text)
        .unwrap_or_else(|| issued.number.to_owned());
    let consecutive = issued
        .context
        .range
        .consecutive(issued.number.parse().unwrap_or_default());
    let response = whatsapp::send_pdf_message(
        issued.platform,
        issued.context.tenant,
        &number,
        &format!("Factura #{consecutive}"),
        &pdf,
        &format!("factura_{consecutive}.pdf"),
    )
    .await?;
    crate::api::reply_json(response).await
}

pub async fn conclude(
    issued: &Issued<'_>,
    names: &Names,
    document_id: u64,
    answer: &str,
) -> Result<Response, Failure> {
    let platform = issued.platform;
    let response_dian = envelope_json(answer);
    if response_dian.get("Envelope").is_none() {
        return Ok(Issued::down());
    }
    let consecutive = issued
        .context
        .range
        .consecutive(issued.number.parse().unwrap_or_default());
    let parsed = SendBillSync::response(answer);
    let test_set = response_dian["Envelope"]["Body"]
        .get("SendTestSetAsyncResponse")
        .is_some();
    let accepted = parsed.as_ref().is_ok_and(|response| response.is_valid);
    let (attached, attached_xml) = match &parsed {
        Ok(response) if response.is_valid => {
            let code = response
                .xml_document_key
                .clone()
                .unwrap_or_else(|| issued.signed.stamped.code.clone());
            record::settle(&platform.database, document_id, 1, &code, &response_dian).await?;
            let state = json!({
                "type_document_id": issued.context.range.type_document_id, "prefix": issued.context.range.prefix, "number": issued.number,
                "cufe": code, "state_document_id": 1, "previous_state_document_id": 0,
            });
            changed(&platform.webhooks, issued.context.tenant.company.id, &state).await?;
            attach(issued, response, &code).await?
        }
        _ => {
            record::settle(
                &platform.database,
                document_id,
                0,
                &issued.signed.stamped.code,
                &response_dian,
            )
            .await?;
            (
                if test_set {
                    format!("Attachment-{consecutive}")
                } else {
                    String::new()
                },
                String::new(),
            )
        }
    };
    annexes(issued, &attached).await?;
    print(issued, names).await?;
    let mailed = if accepted {
        mail(issued, document_id, &attached).await?
    } else {
        false
    };
    let whatsapp = whatsapp(
        issued,
        names,
        accepted
            && parsed
                .as_ref()
                .is_ok_and(|response| response.status_code.as_deref() == Some("00")),
    )
    .await?;
    let nit = &issued.context.tenant.company.identification_number;
    let encoded = |bytes: Option<Vec<u8>>| {
        bytes
            .map(|bytes| STANDARD.encode(bytes))
            .unwrap_or_default()
    };
    let files = Files {
        package: encoded(read_public(platform, nit, &names.package).await?),
        request: encoded(read_public(platform, nit, &names.request).await?),
        response: STANDARD.encode(answer),
        attached: STANDARD.encode(attached_xml),
        mailed: mailed
            || (accepted && issued.signed.request.get("sendmail") == Some(&Value::Bool(true))),
        whatsapp,
    };
    let message = if parsed.is_ok() || test_set {
        format!("AttachedDocument #{consecutive} generada con éxito")
    } else {
        format!("Problema con el documento : AttachedDocument #{consecutive}")
    };
    let reply = issued.reply(
        parsed.is_ok() || test_set,
        &message,
        names,
        &attached,
        &response_dian,
        &files,
    );
    if platform.settings.documents.save_response {
        record::keep_response(&platform.database, document_id, &reply).await?;
    }
    Ok(Json(reply).into_response())
}

async fn pending(
    platform: Platform,
    tenant: Tenant,
    prefix: Option<String>,
    number: Option<String>,
) -> Result<Response, Failure> {
    let company = &tenant.company;
    if !company.state {
        return Ok(
            Json(json!({"success": false, "message": crate::plans::COMPANY_INACTIVE}))
                .into_response(),
        );
    }
    let inquiry = match crate::inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let documents: Vec<(u64, Option<String>, String)> = sqlx::query_as(
        "SELECT id, prefix, number FROM documents WHERE type_document_id = 12 AND state_document_id = 2 AND identification_number = ? \
         AND (? IS NULL OR prefix = ?) AND (? IS NULL OR number = ?) ORDER BY id LIMIT 100",
    )
    .bind(&company.identification_number)
    .bind(&prefix)
    .bind(&prefix)
    .bind(&number)
    .bind(&number)
    .fetch_all(&platform.database)
    .await?;
    let mut answers = Vec::with_capacity(documents.len());
    for (document_id, document_prefix, document_number) in documents {
        let consecutive = format!(
            "{}{document_number}",
            document_prefix.as_deref().unwrap_or_default()
        );
        let names = super::files::document_files("FE", &consecutive);
        let package = read_public(&platform, &company.identification_number, &names.package)
            .await?
            .map(|bytes| STANDARD.encode(bytes))
            .unwrap_or_default();
        let file_name = format!("{consecutive}.xml");
        let (request, answer) = exchange(
            &platform,
            &SendBillSync {
                file_name: &file_name,
                content_file: &package,
            },
            &inquiry.credentials,
            company.type_environment_id,
        )
        .await?;
        write_public(
            &platform,
            &company.identification_number,
            &names.request,
            request.as_bytes(),
        )
        .await?;
        let Ok(answer) = answer else {
            return Ok(
                Json(json!({"success": false, "message": super::pipeline::UNAVAILABLE}))
                    .into_response(),
            );
        };
        write_public(
            &platform,
            &company.identification_number,
            &names.response,
            answer.as_bytes(),
        )
        .await?;
        let response_dian = envelope_json(&answer);
        if let Ok(parsed) = SendBillSync::response(&answer) {
            let state = if parsed.is_valid { 1 } else { 2 };
            let code = parsed.xml_document_key.clone().unwrap_or_default();
            record::settle(
                &platform.database,
                document_id,
                state,
                &code,
                &response_dian,
            )
            .await?;
        }
        answers.push(json!({"document": consecutive, "ResponseDian": response_dian}));
    }
    Ok(Json(json!({"success": true, "message": "Envio de facturas de contingencia pendientes realizado", "responses": answers})).into_response())
}

pub async fn pending_all(
    State(platform): State<Platform>,
    tenant: Tenant,
) -> Result<Response, Failure> {
    pending(platform, tenant, None, None).await
}

pub async fn pending_prefix(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(prefix): Path<String>,
) -> Result<Response, Failure> {
    pending(platform, tenant, Some(prefix), None).await
}

pub async fn pending_one(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((prefix, number)): Path<(String, String)>,
) -> Result<Response, Failure> {
    pending(platform, tenant, Some(prefix), Some(number)).await
}
