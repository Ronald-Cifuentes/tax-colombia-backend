use axum::Extension;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian::catalog;
use dian::events::{EventRequest, ReceivedInvoice, render_event};
use dian::header::{Issuer, Moment};
use dian::unique_code::{Stamp, Stamped, stamp};
use dian_signature::{EnvelopedSignature, sign_document};
use dian_transmission::{GetXmlByDocumentKey, Operation, SendEventUpdateStatus};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::access::{self, Rotation};
use crate::administration;
use crate::api::{Body, Failure, Platform, reply_json};
use crate::colombian_time;
use crate::companies::{self, Software, Tenant};
use crate::dian_gateway::envelope_json;
use crate::documents::{self, text};
use crate::inquiries::{self, Inquiry};
use crate::plans::Quota;
use crate::portals;
use crate::purchases;
use crate::storage::Location;
use crate::validation;
use crate::xml;

mod delivery;
#[cfg(test)]
mod tests;

const COMMON_RULES: &str = "
ivaresponsable nullable|string
nombretipodocid nullable|string
tarifaica nullable|string
actividadeconomica nullable|string
establishment_name nullable|string
establishment_address nullable|string
establishment_phone nullable|numeric|digits_between:7,10
establishment_municipality nullable|exists:municipalities,id
establishment_email nullable|string|email
establishment_logo nullable|string
email_cc_list nullable|array
email_cc_list.*.email nullable|required_with:email_cc_list|string|email
sendmail nullable|boolean
sendmailtome nullable|boolean
event_id required|exists:events,id
issuer_party nullable|array
issuer_party.identification_number nullable|required_with:issuer_party|string
issuer_party.first_name nullable|required_with:issuer_party|string
issuer_party.last_name nullable|required_with:issuer_party|string
issuer_party.organization_department nullable|required_with:issuer_party|string
issuer_party.job_title nullable|required_with:issuer_party|string
type_rejection_id nullable|required_if:event_id,2|exists:type_rejections,id
resend_consecutive nullable|boolean
";

const TACIT_ACCEPTANCE: u64 = 5;
const ATTACHED_RULES: &str =
    "base64_attacheddocument required|string\nbase64_attacheddocument_name required|string";
const REFERENCE_RULES: &str =
    "document_reference required|array\ndocument_reference.cufe required|string";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/send-event", post(send_event))
        .route("/ubl2.1/send-event-data", post(send_event_data))
        .route(
            "/ubl2.1/query-events-prefix-number/{prefix}/{number}",
            post(by_prefix_number),
        )
        .route("/ubl2.1/query-events-uuid/{uuid}", post(by_uuid))
        .route(
            "/ubl2.1/query-events-cufe-dian/{cufe}/{environment}",
            post(public_catalog),
        )
        .route("/accept-reject-document", post(accept_reject))
}

#[must_use]
pub fn synthetic_attachment(invoice: &str) -> String {
    format!(
        "<AttachedDocument xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\"><cbc:Description><![CDATA[<ApplicationResponse></ApplicationResponse>]]></cbc:Description><cbc:Description><![CDATA[{}]]></cbc:Description></AttachedDocument>",
        invoice.replace("]]>", "]]]]><![CDATA[>")
    )
}

fn embedded(attached: &str, read: impl FnOnce(Node) -> String) -> String {
    purchases::embedded_invoice(attached)
        .and_then(|invoice| {
            Document::parse(&invoice)
                .ok()
                .map(|document| read(document.root_element()))
        })
        .unwrap_or_default()
}

async fn mark(
    database: &MySqlPool,
    tenant: &Tenant,
    event_id: u64,
    invoice: &ReceivedInvoice,
    code: &str,
    payload: &Value,
) -> Result<(), sqlx::Error> {
    let statement = match event_id {
        1 => {
            "UPDATE received_documents SET acu_recibo = 1, cude_acu_recibo = COALESCE(NULLIF(cude_acu_recibo, ''), ?), payload_acu_recibo = COALESCE(payload_acu_recibo, ?) WHERE customer = ? AND cufe = ?"
        }
        2 => {
            "UPDATE received_documents SET rechazo = 1, cude_rechazo = COALESCE(NULLIF(cude_rechazo, ''), ?), payload_rechazo = COALESCE(payload_rechazo, ?) WHERE customer = ? AND cufe = ?"
        }
        3 => {
            "UPDATE received_documents SET rec_bienes = 1, cude_rec_bienes = COALESCE(NULLIF(cude_rec_bienes, ''), ?), payload_rec_bienes = COALESCE(payload_rec_bienes, ?) WHERE customer = ? AND cufe = ?"
        }
        TACIT_ACCEPTANCE => {
            "UPDATE documents SET aceptacion = 1, cude_aceptacion = COALESCE(NULLIF(cude_aceptacion, ''), ?), payload_aceptacion = COALESCE(payload_aceptacion, ?) WHERE identification_number = ? AND cufe = ?"
        }
        4 => {
            "UPDATE received_documents SET aceptacion = 1, cude_aceptacion = COALESCE(NULLIF(cude_aceptacion, ''), ?), payload_aceptacion = COALESCE(payload_aceptacion, ?) WHERE customer = ? AND cufe = ?"
        }
        _ => return Ok(()),
    };
    sqlx::query(statement)
        .bind(code)
        .bind(payload.to_string())
        .bind(&tenant.company.identification_number)
        .bind(&invoice.uuid)
        .execute(database)
        .await?;
    Ok(())
}

struct Emission<'a> {
    platform: &'a Platform,
    tenant: &'a Tenant,
    inquiry: &'a Inquiry,
    software: &'a Software,
    environment: u64,
}

impl Emission<'_> {
    fn sealed(
        &self,
        request: &EventRequest,
        invoice: &ReceivedInvoice,
        today: Moment<'_>,
    ) -> Result<(Stamped, String), Failure> {
        let company = documents::engine_company(self.tenant);
        let (environment, currency) =
            documents::issuer_codes(self.environment, self.tenant.company.type_currency_id)?;
        let issuer = Issuer {
            company: &company,
            software_id: &self.software.identifier,
            environment,
            currency,
            catalog_url: documents::catalog_url(self.environment),
        };
        let unsigned = render_event(request, invoice, &issuer, today).map_err(Failure::rejected)?;
        let stamped = stamp(
            &unsigned,
            &Stamp {
                software_id: &self.software.identifier,
                software_pin: &self.software.pin,
                technical_key: None,
            },
        )
        .map_err(Failure::internal)?;
        let signing_time = format!("{}T{}.000-05:00", today.date, today.time);
        let signature = EnvelopedSignature {
            credentials: &self.inquiry.credentials,
            extension_content_position: documents::signature_slot(&stamped.xml),
            signing_time: &signing_time,
            claimed_role: "third party",
        };
        let signed = sign_document(&stamped.xml, &signature).map_err(Failure::internal)?;
        Ok((stamped, signed))
    }

    async fn packaged(
        &self,
        (code, key): (&str, &str),
        stamped: &Stamped,
        signed: &str,
        (printed, pdf): (&str, &[u8]),
    ) -> Result<(String, String), Failure> {
        let nit = &self.tenant.company.identification_number;
        let counter =
            documents::counter(&self.platform.database, self.tenant.company.id, 8).await?;
        let name = format!("ar{code}{}", documents::dian_name("", nit, counter));
        let package = dian_transmission::package(&format!("{name}.xml"), signed)
            .map_err(Failure::internal)?;
        let zipped = STANDARD.decode(&package).map_err(Failure::internal)?;
        for (file, bytes) in [
            (format!("EV-{key}.xml"), stamped.xml.as_bytes()),
            (format!("EVS-{key}.xml"), signed.as_bytes()),
            (format!("EVS-{key}.zip"), zipped.as_slice()),
            (printed.to_owned(), pdf),
        ] {
            let location =
                Failure::invariant(Location::public(nit, &file), "safe event file name")?;
            self.platform.storage.write(&location, bytes).await?;
        }
        Ok((name, package))
    }

    async fn emit(
        &self,
        data: &Value,
        invoice: &ReceivedInvoice,
        attached: &str,
    ) -> Result<Response, Failure> {
        let request: EventRequest =
            serde_json::from_value(data.clone()).map_err(Failure::rejected)?;
        let now = colombian_time::now();
        let (issue_date, issue_time) = (
            now.format("%Y-%m-%d").to_string(),
            now.format("%H:%M:%S").to_string(),
        );
        let today = Moment {
            date: &issue_date,
            time: &issue_time,
        };
        let (stamped, signed) = self.sealed(&request, invoice, today)?;
        let code = catalog::events()
            .get(request.event_id.0)
            .map_or("", |event| event.code);
        let nit = &self.tenant.company.identification_number;
        let prefix = embedded(attached, |root| {
            xml::first(root, "Prefix").unwrap_or_default().to_owned()
        });
        let key = format!("{code}-{nit}-{prefix}-{}", invoice.number);
        let printed = format!("EVS-{nit}{}{code}.pdf", invoice.number);
        let pdf = self.print(&request, invoice, &stamped, today).await?;
        let (name, package) = self
            .packaged(
                (code, &key),
                &stamped,
                &signed,
                (printed.as_str(), pdf.as_slice()),
            )
            .await?;
        let operation = SendEventUpdateStatus {
            content_file: &package,
        };
        let answer = match inquiries::ask(
            self.platform,
            self.tenant,
            self.inquiry,
            &operation,
            self.environment,
            Some(("EV", &key)),
        )
        .await?
        {
            Ok(answer) => answer,
            Err(refusal) => return Ok(refusal),
        };
        let reply = json!({
            "success": true,
            "message": format!("ApplicationResponse #{} generada con éxito", invoice.number),
            "ResponseDian": envelope_json(&answer),
            "cude": stamped.code,
            "certificate_days_left": self.inquiry.days_left,
        });
        let parsed = SendEventUpdateStatus::response(&answer).ok();
        let duplicate = parsed.as_ref().is_some_and(|response| {
            response
                .error_message
                .iter()
                .any(|message| message.contains("Documento procesado anteriormente"))
        });
        if parsed.as_ref().is_some_and(|response| response.is_valid) || duplicate {
            mark(
                &self.platform.database,
                self.tenant,
                u64::from(request.event_id.0),
                invoice,
                &stamped.code,
                &reply,
            )
            .await?;
            let announced = json!({"event_code": code, "cufe": invoice.uuid, "cude": stamped.code});
            self.platform
                .webhooks
                .notify(self.tenant.company.id, "event.registered", announced)
                .await?;
        }
        if let Some(accepted) = parsed.as_ref().filter(|response| response.is_valid)
            && documents::flag(data, "sendmail")
        {
            let sent = delivery::Sent {
                data,
                tacit: u64::from(request.event_id.0) == TACIT_ACCEPTANCE,
                received: attached,
                signed: &signed,
                code: &stamped.code,
                answer: accepted,
                name: &name,
                pdf: &printed,
            };
            if let Err(error) = self.mail(sent).await {
                tracing::warn!(?error, "event email failed");
            }
        }
        Ok(Json(reply).into_response())
    }
}

async fn prepare(
    platform: &Platform,
    tenant: &Tenant,
    data: &Value,
    extra: &str,
) -> Result<Result<(Inquiry, Software, u64), Response>, Failure> {
    validation::check(&platform.database, data, &format!("{COMMON_RULES}{extra}")).await?;
    let unconfigured = "La empresa no tiene configurado el software de facturación.";
    Ok(
        inquiries::equipped(platform, tenant, Some(Quota::Radian), unconfigured)
            .await?
            .map(|equipped| {
                (
                    equipped.inquiry,
                    equipped.software,
                    tenant.company.environment_for(8),
                )
            }),
    )
}

async fn send_event(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let (inquiry, software, environment) =
        match prepare(&platform, &tenant, &data, ATTACHED_RULES).await? {
            Ok(prepared) => prepared,
            Err(refusal) => return Ok(refusal),
        };
    let decoded = data
        .get("base64_attacheddocument")
        .and_then(Value::as_str)
        .and_then(|encoded| STANDARD.decode(encoded).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let Some(attached) = decoded.filter(|xml| Document::parse(xml).is_ok()) else {
        return Ok(Json(json!({"success": false, "message": "El archivo no se pudo cargar, revise los problemas asociados"})).into_response());
    };
    let Ok(invoice) = ReceivedInvoice::from_attached_document(&attached) else {
        return Ok(Json(
            json!({"success": false, "message": "El archivo no es un AttachedDocument XML"}),
        )
        .into_response());
    };
    let name = data
        .get("base64_attacheddocument_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    register_received(&platform, &tenant, &attached, Some(name)).await?;
    Emission {
        platform: &platform,
        tenant: &tenant,
        inquiry: &inquiry,
        software: &software,
        environment,
    }
    .emit(&data, &invoice, &attached)
    .await
}

async fn register_received(
    platform: &Platform,
    tenant: &Tenant,
    attached: &str,
    name: Option<&str>,
) -> Result<(), Failure> {
    let nit = &tenant.company.identification_number;
    let received = purchases::embedded_invoice(attached)
        .as_deref()
        .and_then(purchases::purchase)
        .filter(|purchase| purchase.customer == *nit);
    let Some(purchase) = received else {
        return Ok(());
    };
    let location = name.and_then(|name| Location::received(nit, name));
    if let Some(location) = &location {
        platform
            .storage
            .write(location, attached.as_bytes())
            .await?;
    }
    purchases::remember(
        platform,
        &purchase,
        location.as_ref().map(Location::file_name),
    )
    .await
}

async fn send_event_data(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let (inquiry, software, environment) =
        match prepare(&platform, &tenant, &data, REFERENCE_RULES).await? {
            Ok(prepared) => prepared,
            Err(refusal) => return Ok(refusal),
        };
    let cufe = data["document_reference"]
        .get("cufe")
        .and_then(text)
        .unwrap_or_default();
    let answer = match inquiries::ask(
        &platform,
        &tenant,
        &inquiry,
        &GetXmlByDocumentKey { track_id: &cufe },
        environment,
        None,
    )
    .await?
    {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    let xml = GetXmlByDocumentKey::response(&answer)
        .ok()
        .and_then(|response| response.xml_bytes_base64)
        .and_then(|encoded| STANDARD.decode(encoded.trim()).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .and_then(|xml| purchases::embedded_invoice(&xml));
    let Some(invoice_xml) = xml else {
        return Ok(Json(json!({"success": false, "message": "El CUFE ingresado no corresponde al XML de un documento Invoice."})).into_response());
    };
    let attached = synthetic_attachment(&invoice_xml);
    let Ok(invoice) = ReceivedInvoice::from_attached_document(&attached) else {
        return Ok(Json(json!({"success": false, "message": "El CUFE ingresado no corresponde al XML de un documento Invoice."})).into_response());
    };
    register_received(&platform, &tenant, &attached, None).await?;
    Emission {
        platform: &platform,
        tenant: &tenant,
        inquiry: &inquiry,
        software: &software,
        environment,
    }
    .emit(&data, &invoice, &attached)
    .await
}

#[must_use]
pub fn event_outcome(reply: &Value) -> Value {
    if reply["success"] != json!(true) {
        return json!({"success": false, "message": reply["message"]});
    }
    let result = &reply["ResponseDian"]["Envelope"]["Body"]["SendEventUpdateStatusResponse"]["SendEventUpdateStatusResult"];
    if result["IsValid"] != json!("false") {
        return json!({"success": true, "message": result["StatusMessage"]});
    }
    let mut detail = result["StatusMessage"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let errors = match &result["ErrorMessage"]["string"] {
        Value::Array(messages) => messages.iter().filter_map(Value::as_str).collect(),
        Value::String(message) => vec![message.as_str()],
        _ => Vec::new(),
    };
    for error in errors {
        detail.push_str(" | ");
        detail.push_str(error);
    }
    json!({"success": false, "message": reply["message"], "detail": detail})
}

struct Reference {
    cufe: Option<String>,
    attached: Option<(String, Vec<u8>)>,
}

struct Wanted<'a> {
    company: &'a str,
    customer: &'a str,
    prefix: Option<&'a str>,
    number: &'a str,
}

async fn located(
    platform: &Platform,
    statement: &'static str,
    wanted: &Wanted<'_>,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(statement)
        .bind(wanted.company)
        .bind(wanted.customer)
        .bind(wanted.prefix)
        .bind(wanted.prefix)
        .bind(wanted.number)
        .fetch_optional(&platform.database)
        .await
}

async fn referenced(
    platform: &Platform,
    cufe: Option<String>,
    name: String,
    location: Option<Location>,
) -> Result<Option<Reference>, Failure> {
    let attached = platform
        .storage
        .read_optional(location)
        .await?
        .map(|bytes| (name, bytes));
    Ok(Some(Reference { cufe, attached }))
}

async fn issued_reference(
    platform: &Platform,
    wanted: &Wanted<'_>,
) -> Result<Option<Reference>, Failure> {
    let statement = "SELECT cufe, prefix FROM documents WHERE identification_number = ? AND customer = ? AND (? IS NULL OR prefix = ?) AND number = ? \
         AND state_document_id = 1 ORDER BY id LIMIT 1";
    let Some((cufe, stored_prefix)) = located(platform, statement, wanted).await? else {
        return Ok(None);
    };
    let file = format!(
        "Attachment-{}{}.xml",
        stored_prefix.unwrap_or_default(),
        wanted.number
    );
    let name = crate::downloads::resolve(platform, wanted.company, &file).await?;
    let location = Location::public(wanted.company, &name);
    referenced(platform, cufe, name, location).await
}

async fn received_reference(
    platform: &Platform,
    wanted: &Wanted<'_>,
) -> Result<Option<Reference>, Failure> {
    let statement = "SELECT cufe, xml FROM received_documents WHERE identification_number = ? AND customer = ? AND (? IS NULL OR prefix = ?) \
         AND number = ? ORDER BY id LIMIT 1";
    let Some((cufe, xml)) = located(platform, statement, wanted).await? else {
        return Ok(None);
    };
    let name = xml
        .filter(|name| name != "no-attached-document")
        .unwrap_or_default();
    let location = Location::received(wanted.customer, &name);
    referenced(platform, cufe, name, location).await
}

async fn actor(
    platform: &Platform,
    headers: &HeaderMap,
    rotation: &Rotation,
    acting: &str,
) -> Result<Tenant, Failure> {
    if headers.contains_key(AUTHORIZATION) {
        return access::tenant_from_headers(platform, headers, rotation).await;
    }
    if !headers.contains_key("x-requested-with") {
        return Err(Failure::Forbidden(
            "Las solicitudes con sesión deben enviar X-Requested-With.".to_owned(),
        ));
    }
    let tenant = companies::by_identification(&platform.database, acting)
        .await?
        .ok_or(Failure::Unauthenticated)?;
    let party = [portals::SELLER, portals::CUSTOMER]
        .into_iter()
        .any(|cookie| portals::holder(platform, headers, cookie).as_deref() == Some(acting));
    if party || portals::holder(platform, headers, portals::OWNER).is_some() {
        return Ok(tenant);
    }
    let administrator = administration::signed_in(platform, headers)
        .await?
        .ok_or(Failure::Unauthenticated)?;
    administrator
        .authorize(&tenant.company)
        .map_err(|_| Failure::Unauthenticated)?;
    Ok(tenant)
}

async fn accept_reject(
    State(platform): State<Platform>,
    Extension(rotation): Extension<Rotation>,
    headers: HeaderMap,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    let field = |name: &str| {
        data.get(name)
            .and_then(text)
            .filter(|value| !value.is_empty())
    };
    let event = field("eventcode").unwrap_or_default();
    let company = field("company_idnumber").unwrap_or_default();
    let customer = field("customer_idnumber").unwrap_or_default();
    let prefix = field("prefix");
    let number = field("docnumber").unwrap_or_default();
    let tacit = event == TACIT_ACCEPTANCE.to_string();
    let tenant = actor(
        &platform,
        &headers,
        &rotation,
        if tacit { &company } else { &customer },
    )
    .await?;
    if tenant.company.identification_number != *if tacit { &company } else { &customer } {
        return Err(Failure::Forbidden(
            "Solo puede registrar eventos como la empresa asociada a su token.".to_owned(),
        ));
    }
    let wanted = Wanted {
        company: &company,
        customer: &customer,
        prefix: prefix.as_deref(),
        number: &number,
    };
    let reference = if tacit {
        issued_reference(&platform, &wanted).await?
    } else {
        received_reference(&platform, &wanted).await?
    };
    let Some(reference) = reference else {
        return Err(Failure::NotFound("Documento no encontrado...".to_owned()));
    };
    let mut send = json!({"event_id": event});
    if event == "2" {
        send["type_rejection_id"] = data.get("rejection_id").cloned().unwrap_or(Value::Null);
    }
    let response = if let Some((name, bytes)) = reference.attached {
        send["base64_attacheddocument_name"] = json!(name);
        send["base64_attacheddocument"] = json!(STANDARD.encode(bytes));
        send_event(State(platform), tenant, Body(send)).await?
    } else {
        let Some(cufe) = field("cufe").or(reference.cufe) else {
            return Ok(Json(
                json!({"success": false, "message": "No se encontró el archivo XML adjunto ni el CUFE del documento para enviar el evento."}),
            ));
        };
        send["document_reference"] = json!({"cufe": cufe});
        send_event_data(State(platform), tenant, Body(send)).await?
    };
    Ok(Json(event_outcome(&reply_json(response).await?)))
}

fn summary(
    aceptacion: bool,
    send_email_success: bool,
    send_email_date_time: Option<chrono::NaiveDateTime>,
) -> Value {
    let mailed_at =
        send_email_date_time.map(|moment| moment.format("%Y-%m-%d %H:%M:%S").to_string());
    if aceptacion {
        json!({
            "success": true,
            "Acuse de recibo de Factura Electrónica de Venta": false,
            "Recibo del bien y/o prestación del servicio": false,
            "Aceptación expresa": true,
            "Reclamo de la Factura Electrónica de Venta": false,
            "send_email_success": send_email_success,
            "send_email_date_time": mailed_at,
        })
    } else {
        json!({"success": true, "Aceptación Tácita": true, "send_email_success": send_email_success, "send_email_date_time": mailed_at})
    }
}

async fn by_prefix_number(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((prefix, number)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    let found: Option<(bool, bool, Option<chrono::NaiveDateTime>)> = sqlx::query_as(
        "SELECT aceptacion, send_email_success, send_email_date_time FROM documents WHERE identification_number = ? AND prefix = ? AND number = ? \
         AND state_document_id = 1 ORDER BY id LIMIT 1",
    )
    .bind(&tenant.company.identification_number)
    .bind(&prefix)
    .bind(&number)
    .fetch_optional(&platform.database)
    .await?;
    Ok(Json(found.map_or_else(|| json!({"success": false, "message": "El documento no fue encontrado en la base de datos..."}), |(aceptacion, mailed, at)| summary(aceptacion, mailed, at))))
}

async fn by_uuid(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, Failure> {
    let found: Option<(bool, bool, Option<chrono::NaiveDateTime>)> =
        sqlx::query_as("SELECT aceptacion, send_email_success, send_email_date_time FROM documents WHERE identification_number = ? AND cufe = ? ORDER BY id LIMIT 1")
            .bind(&tenant.company.identification_number)
            .bind(&uuid)
            .fetch_optional(&platform.database)
            .await?;
    Ok(Json(found.map_or_else(|| json!({"success": false, "message": "El documento no fue encontrado en la base de datos..."}), |(aceptacion, mailed, at)| summary(aceptacion, mailed, at))))
}

#[must_use]
pub fn catalog_events(html: &str) -> Value {
    let cells = crate::scraping::cells(html);
    let mut found = serde_json::Map::new();
    for code in ["030", "031", "032", "033", "034"] {
        let key = format!("Evento_{code}");
        let entries: Vec<Value> = cells
            .iter()
            .position(|cell| cell == code)
            .map(|index| {
                let at = |offset: usize| cells.get(index + offset).cloned().unwrap_or_default();
                vec![json!({"success": "true", &key: at(0), "Descripción": at(1), "Fecha": at(2), "Nit_Emisor": at(3), "Emisor": at(4), "Nit_Receptor": at(5), "Receptor": at(6)})]
            })
            .unwrap_or_default();
        found.insert(key, Value::Array(entries));
    }
    if found
        .values()
        .all(|entries| entries.as_array().is_some_and(Vec::is_empty))
    {
        return json!({"success": "false", "message": "Sin eventos!"});
    }
    Value::Object(found)
}

async fn public_catalog(
    State(platform): State<Platform>,
    _: Tenant,
    Path((cufe, environment)): Path<(String, String)>,
) -> Result<Json<Value>, Failure> {
    let base = if environment.trim() == "1" {
        &platform.settings.dian.catalog_production
    } else {
        &platform.settings.dian.catalog_habilitation
    };
    let safe: String = cufe.chars().filter(char::is_ascii_alphanumeric).collect();
    let html = platform
        .dian
        .fetch(&format!("{base}/document/ShowDocumentToPublic/{safe}"))
        .await
        .unwrap_or_default();
    Ok(Json(catalog_events(&html)))
}
