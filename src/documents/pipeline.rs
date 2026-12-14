use axum::Json;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{TimeDelta, Utc};
use dian::catalog;
use dian::extensions::Resolution;
use dian::header::{Issuer, Moment};
use dian::invoice::InvoiceRequest;
use dian::notes::NoteKind;
use dian::notes::{CreditNoteRequest, DebitNoteRequest};
use dian::rips::{RipsNote, RipsRequest, RipsTransaction, render_rips};
use dian::unique_code::{Stamp, Stamped, stamp};
use dian_signature::{Credentials, EnvelopedSignature, SoapSecurity, sign_document};
use dian_transmission::{Environment, Operation, SendBillSync, SendTestSetAsync};
use serde_json::{Value, json};

use super::batch;
use super::files::{self, Names};
use super::record::{self, Draft};
use super::{Family, Kind, Line, select_resolution, text};
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{NumberingRange, Software, Tenant, resolutions_of};
use crate::storage::Location;
use crate::validation::{self, Lookup, Rules};
use crate::{customers, plans};

pub enum Delivery {
    Sync,
    TestSet(String),
    Deferred,
    Batch(String),
}

pub const UNAVAILABLE: &str =
    "El servicio de la DIAN no está disponible en este momento. Por favor, inténtelo más tarde.";
const DOWN: &str =
    "El servicio DIAN no se encuentra disponible en el momento, reintente mas tarde...";

fn refused(message: &str) -> Response {
    Json(json!({"success": false, "message": message})).into_response()
}

pub struct Signed {
    pub unsigned: String,
    pub xml: String,
    pub stamped: Stamped,
    pub request: Value,
}

pub struct Context<'a> {
    pub kind: &'a Kind,
    pub line: Line,
    pub unsigned: String,
    pub tenant: &'a Tenant,
    pub software: &'a Software,
    pub range: &'a NumberingRange,
    pub environment: u64,
    pub credentials: &'a Credentials,
    pub date: String,
    pub time: String,
}

impl Context<'_> {
    fn software_id(&self) -> &str {
        match self.line {
            Line::Invoices => &self.software.identifier,
            Line::SupportDocuments => self
                .software
                .identifier_support_document
                .as_deref()
                .unwrap_or_default(),
            Line::EquivalentDocuments => &self.software.identifier_eqdocs,
        }
    }

    fn software_pin(&self) -> &str {
        match self.line {
            Line::Invoices => &self.software.pin,
            Line::SupportDocuments => self
                .software
                .pin_support_document
                .as_deref()
                .unwrap_or_default(),
            Line::EquivalentDocuments => &self.software.pin_eqdocs,
        }
    }

    pub fn engine_company(&self) -> dian::parties::Company {
        engine_company(self.tenant)
    }
    pub fn engine_resolution(&self) -> Resolution {
        let range = self.range;
        Resolution {
            type_document_id: id(range.type_document_id),
            prefix: range.prefix.clone(),
            resolution: range.resolution.clone(),
            technical_key: range.technical_key.clone(),
            from: u64::try_from(range.from).unwrap_or_default(),
            to: u64::try_from(range.to).unwrap_or_default(),
            date_from: range.date_from.map(|date| date.to_string()),
            date_to: range.date_to.map(|date| date.to_string()),
        }
    }

    pub fn sign(&self, data: &Value) -> Result<Signed, Failure> {
        let company = self.engine_company();
        let (environment, currency) =
            issuer_codes(self.environment, self.tenant.company.type_currency_id)?;
        let issuer = Issuer {
            company: &company,
            software_id: self.software_id(),
            environment,
            currency,
            catalog_url: catalog_url(self.environment),
        };
        let resolution = self.engine_resolution();
        let today = Moment {
            date: &self.date,
            time: &self.time,
        };
        let unsigned = match self.kind.family {
            Family::Invoice(operation) => dian::invoice::render_invoice(
                &decode::<InvoiceRequest>(data)?,
                operation,
                &issuer,
                &resolution,
                today,
            ),
            Family::CreditNote => dian::notes::render_credit_note(
                &decode::<CreditNoteRequest>(data)?,
                &issuer,
                &resolution,
                today,
            ),
            Family::DebitNote => dian::notes::render_debit_note(
                &decode::<DebitNoteRequest>(data)?,
                &issuer,
                &resolution,
                today,
            ),
        }
        .map_err(Failure::rejected)?;
        let technical_key = self.range.technical_key.as_deref();
        let stamped = stamp(
            &unsigned,
            &Stamp {
                software_id: self.software_id(),
                software_pin: self.software_pin(),
                technical_key,
            },
        )
        .map_err(Failure::internal)?;
        let signing_time = format!("{}T{}.000-05:00", self.date, self.time);
        let signature = EnvelopedSignature {
            credentials: self.credentials,
            extension_content_position: signature_slot(&stamped.xml),
            signing_time: &signing_time,
            claimed_role: "supplier",
        };
        let signed = sign_document(&stamped.xml, &signature).map_err(Failure::internal)?;
        Ok(Signed {
            unsigned,
            xml: signed,
            stamped,
            request: data.clone(),
        })
    }
}

pub fn issuer_codes(
    environment: u64,
    currency: u64,
) -> Result<(&'static dian::catalog::Code, &'static dian::catalog::Code), Failure> {
    Ok((
        Failure::invariant(
            catalog::type_environments().get(id(environment)),
            "known environment",
        )?,
        Failure::invariant(
            catalog::type_currencies().get(id(currency)),
            "known currency",
        )?,
    ))
}

#[must_use]
pub fn catalog_url(environment: u64) -> &'static str {
    if environment == 1 {
        "https://catalogo-vpfe.dian.gov.co"
    } else {
        "https://catalogo-vpfe-hab.dian.gov.co"
    }
}

#[must_use]
pub fn engine_company(tenant: &Tenant) -> dian::parties::Company {
    let company = &tenant.company;
    dian::parties::Company {
        name: tenant.user.name.clone(),
        email: tenant.user.email.clone(),
        identification_number: company.identification_number.clone(),
        dv: company.dv.clone(),
        type_document_identification_id: id(company.type_document_identification_id),
        type_organization_id: id(company.type_organization_id),
        type_regime_id: id(company.type_regime_id),
        type_liability_id: id(company.type_liability_id),
        type_liability_ids: company
            .type_liability_ids
            .as_deref()
            .and_then(|ids| serde_json::from_str(ids).ok())
            .unwrap_or_default(),
        municipality_id: id(company.municipality_id),
        country_id: id(company.country_id),
        language_id: id(company.language_id),
        tax_id: id(company.tax_id),
        merchant_registration: company.merchant_registration.clone(),
        address: company.address.clone(),
        phone: company.phone.clone(),
    }
}

#[must_use]
pub fn signature_slot(xml: &str) -> usize {
    roxmltree::Document::parse(xml)
        .ok()
        .and_then(|document| {
            document
                .descendants()
                .filter(|node| node.tag_name().name() == "ExtensionContent")
                .position(|content| !content.children().any(|child| child.is_element()))
        })
        .unwrap_or(1)
}

fn decode<T: serde::de::DeserializeOwned>(data: &Value) -> Result<T, Failure> {
    serde_json::from_value(data.clone()).map_err(Failure::rejected)
}

#[must_use]
pub fn id(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[must_use]
pub fn soap_times() -> (String, String) {
    let created = Utc::now();
    let format =
        |moment: chrono::DateTime<Utc>| moment.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    (format(created), format(created + TimeDelta::seconds(60)))
}

pub async fn exchange<O: Operation>(
    platform: &Platform,
    operation: &O,
    credentials: &Credentials,
    environment: u64,
) -> Result<(String, Result<String, String>), Failure> {
    let (created, expires) = soap_times();
    let target = if environment == 1 {
        Environment::Production
    } else {
        Environment::Habilitation
    };
    let envelope = operation
        .request(
            target,
            &SoapSecurity {
                credentials,
                created: &created,
                expires: &expires,
            },
        )
        .map_err(Failure::internal)?;
    let answer = platform
        .dian
        .post(
            platform.settings.dian.for_environment(environment),
            O::NAME,
            envelope.clone(),
        )
        .await
        .map_err(|error| error.to_string());
    Ok((envelope, answer))
}

pub fn rules(
    kind: &Kind,
    resolutions: &[NumberingRange],
    range: Option<&NumberingRange>,
    type_document_id: u64,
) -> Rules {
    let mut configured: Vec<String> = resolutions
        .iter()
        .map(|resolution| resolution.type_document_id.to_string())
        .collect();
    configured.dedup();
    let typed = resolutions
        .iter()
        .filter(|resolution| resolution.type_document_id == type_document_id)
        .count();
    let from = range
        .map(|range| range.from.to_string())
        .unwrap_or_default();
    let to = range.map(|range| range.to.to_string()).unwrap_or_default();
    let date_from = range
        .and_then(|range| range.date_from)
        .map(|date| date.to_string());
    let date_to = range
        .and_then(|range| range.date_to)
        .map(|date| date.to_string());
    Rules::parse(
        kind.rules,
        &[
            ("configured", Some(&configured.join(","))),
            ("resolution_number", (typed >= 2).then_some("required")),
            ("from", Some(&from)),
            ("to", Some(&to)),
            ("date_from", date_from.as_deref()),
            ("date_to", date_to.as_deref()),
        ],
    )
}

pub async fn issue(
    platform: Platform,
    tenant: Tenant,
    kind: &'static Kind,
    Body(data): Body,
    delivery: Delivery,
) -> Result<Response, Failure> {
    let company = &tenant.company;
    let line = kind.line_for(&data);
    if !matches!(delivery, Delivery::TestSet(_))
        && let Some(message) = plans::refusal(&platform.database, company, line.quota()).await?
    {
        return Ok(refused(message));
    }
    let inquiry = match crate::inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let Some(software) = Software::of_company(&platform.database, company.id).await? else {
        return Ok(refused(
            "La empresa no tiene configurado el software de facturación.",
        ));
    };
    let resolutions = resolutions_of(&platform.database, company.id).await?;
    let type_document_id = data
        .get("type_document_id")
        .and_then(text)
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or_default();
    let range = select_resolution(&resolutions, type_document_id, &data);
    validation::validate(
        &data,
        &rules(kind, &resolutions, range, type_document_id),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let range = Failure::invariant(range, "validated numbering range")?;
    let number = data.get("number").and_then(text).unwrap_or_default();
    if platform.settings.documents.validate_before_sending
        && let Some(previous) = record::duplicate(
            &platform.database,
            &company.identification_number,
            type_document_id,
            range.prefix.as_deref(),
            &number,
        )
        .await?
    {
        let mut reply = json!({"success": false, "message": "Este documento ya fue enviado anteriormente, se registra en la base de datos.", "customer": previous.customer, "sale": previous.total});
        reply[kind.duplicate_key()] = json!(previous.cufe);
        return Ok(Json(reply).into_response());
    }
    let now = colombian_time::now();
    let unsigned = if line == Line::EquivalentDocuments {
        catalog::type_documents()
            .get(id(type_document_id))
            .map_or(kind.unsigned.to_owned(), |document| {
                document.prefix.to_uppercase()
            })
    } else {
        kind.unsigned.to_owned()
    };
    let context = Context {
        kind,
        line,
        unsigned,
        tenant: &tenant,
        software: &software,
        range,
        environment: line.environment(company),
        credentials: &inquiry.credentials,
        date: now.format("%Y-%m-%d").to_string(),
        time: now.format("%H:%M:%S").to_string(),
    };
    let signed = context.sign(&data)?;
    customers::register_counterparty(&platform, &tenant, &data, &data[line.counterparty()]).await?;
    let issued = Issued {
        context: &context,
        signed: &signed,
        number: &number,
        certificate_days_left: inquiry.days_left,
        platform: &platform,
    };
    issued.deliver(delivery).await
}

pub struct Issued<'a> {
    pub context: &'a Context<'a>,
    pub signed: &'a Signed,
    pub number: &'a str,
    pub certificate_days_left: i64,
    pub platform: &'a Platform,
}

impl Issued<'_> {
    fn rips(&self) -> Option<String> {
        let request =
            serde_json::from_value::<RipsRequest>(self.signed.request.get("rips")?.clone()).ok()?;
        let consecutive = self.consecutive();
        let kind = match self.context.kind.family {
            Family::CreditNote => Some(NoteKind::Credit),
            Family::DebitNote => Some(NoteKind::Debit),
            Family::Invoice(_) => None,
        };
        let referenced = self.signed.request["billing_reference"]["number"]
            .as_str()
            .unwrap_or_default();
        let invoice = if kind.is_some() {
            referenced
        } else {
            consecutive.as_str()
        };
        let transaction = RipsTransaction {
            obligated: &self.context.tenant.company.identification_number,
            invoice,
            note: kind.map(|kind| RipsNote {
                kind,
                number: &consecutive,
            }),
        };
        Some(render_rips(&transaction, &request))
    }

    fn consecutive(&self) -> String {
        self.context
            .range
            .consecutive(self.number.parse().unwrap_or_default())
    }

    async fn deliver(&self, delivery: Delivery) -> Result<Response, Failure> {
        let context = self.context;
        let company = &context.tenant.company;
        let consecutive = self.consecutive();
        let names = files::document_files(&context.unsigned, &consecutive);
        let type_prefix = catalog::type_documents()
            .get(id(context.range.type_document_id))
            .map_or("fv", |kind| kind.prefix);
        let xml_name = files::dian_name(
            type_prefix,
            &company.identification_number,
            files::counter(
                &self.platform.database,
                company.id,
                context.range.type_document_id,
            )
            .await?,
        );
        let test_set = match delivery {
            Delivery::Batch(batch) => {
                return self.batched(&batch, &names, &consecutive, &xml_name).await;
            }
            Delivery::Deferred => {
                let (_, document_id) = self.packaged(&names, &consecutive, &xml_name, 2).await?;
                return self.deferred(&names, document_id).await;
            }
            Delivery::Sync => None,
            Delivery::TestSet(test_set) => Some(test_set),
        };
        let (package, document_id) = self.packaged(&names, &consecutive, &xml_name, 0).await?;
        let file_name = format!("{consecutive}.xml");
        let (request, answer) = match test_set {
            None => {
                exchange(
                    self.platform,
                    &SendBillSync {
                        file_name: &file_name,
                        content_file: &package,
                    },
                    context.credentials,
                    context.environment,
                )
                .await?
            }
            Some(test_set) => {
                exchange(
                    self.platform,
                    &SendTestSetAsync {
                        file_name: &file_name,
                        content_file: &package,
                        test_set_id: &test_set,
                    },
                    context.credentials,
                    context.environment,
                )
                .await?
            }
        };
        let nit = company.identification_number.as_str();
        files::write_public(self.platform, nit, &names.request, request.as_bytes()).await?;
        let Ok(answer) = answer else {
            return Ok(refused(UNAVAILABLE));
        };
        files::write_public(self.platform, nit, &names.response, answer.as_bytes()).await?;
        super::delivery::conclude(self, &names, document_id, &answer).await
    }

    async fn packaged(
        &self,
        names: &Names,
        consecutive: &str,
        xml_name: &str,
        state: u32,
    ) -> Result<(String, u64), Failure> {
        let company = &self.context.tenant.company;
        let zip_name = format!(
            "{}-{:x}.zip",
            files::dian_name(
                "z",
                &company.identification_number,
                files::counter(&self.platform.database, company.id, 6).await?
            ),
            Utc::now().timestamp_micros()
        );
        let package = dian_transmission::package(&format!("{xml_name}.xml"), &self.signed.xml)
            .map_err(Failure::internal)?;
        let zipped = STANDARD.decode(&package).map_err(Failure::internal)?;
        let nit = company.identification_number.as_str();
        files::write_public(
            self.platform,
            nit,
            &names.unsigned,
            self.signed.unsigned.as_bytes(),
        )
        .await?;
        files::write_public(
            self.platform,
            nit,
            &names.signed,
            self.signed.xml.as_bytes(),
        )
        .await?;
        files::write_public(self.platform, nit, &names.package, &zipped).await?;
        if let Some(rips) = self.rips() {
            files::write_public(
                self.platform,
                nit,
                &format!("RIPS-{consecutive}.json"),
                rips.as_bytes(),
            )
            .await?;
        }
        let internal = [
            (
                Location::signed(company.id, &format!("{xml_name}.xml")),
                self.signed.xml.as_bytes(),
            ),
            (Location::packaged(company.id, &zip_name), zipped.as_slice()),
        ];
        for (location, bytes) in internal {
            let location = Failure::invariant(location, "safe internal file name")?;
            self.platform.storage.write(&location, bytes).await?;
        }
        Ok((package, self.record(consecutive, names, state).await?))
    }

    async fn record(&self, consecutive: &str, names: &Names, state: u32) -> Result<u64, Failure> {
        let context = self.context;
        let data = &self.signed.request;
        let counterparty = &data[context.line.counterparty()];
        let totals = if matches!(context.kind.family, Family::DebitNote) {
            &data["requested_monetary_totals"]
        } else {
            &data["legal_monetary_totals"]
        };
        let mut stored_request = data.clone();
        if let Some(smtp) = stored_request
            .get_mut("smtp_parameters")
            .and_then(Value::as_object_mut)
        {
            smtp.insert("password".to_owned(), json!("********"));
        }
        let draft = Draft {
            nit: &context.tenant.company.identification_number,
            type_document_id: context.range.type_document_id,
            customer: &counterparty
                .get("identification_number")
                .and_then(text)
                .unwrap_or_default(),
            prefix: context.range.prefix.as_deref(),
            number: self.number,
            consecutive,
            signed_prefix: names.signed.split('-').next().unwrap_or_default(),
            client: counterparty,
            taxes: &data["tax_totals"],
            totals,
            ambient: context.environment,
            request: &stored_request,
        };
        Ok(record::insert(&self.platform.database, &draft, state).await?)
    }

    async fn batched(
        &self,
        batch: &str,
        names: &Names,
        consecutive: &str,
        xml_name: &str,
    ) -> Result<Response, Failure> {
        let context = self.context;
        let company = &context.tenant.company;
        let nit = company.identification_number.as_str();
        let location = batch::location(company.id, batch)?;
        let archive = batch::locked(&self.platform.database, company.id, batch, async {
            let stored = self.platform.storage.read(&location).await?;
            let archive = batch::append(stored, &format!("{xml_name}.xml"), &self.signed.xml)?;
            self.platform.storage.write(&location, &archive).await?;
            Ok(archive)
        })
        .await?;
        files::write_public(
            self.platform,
            nit,
            &names.unsigned,
            self.signed.unsigned.as_bytes(),
        )
        .await?;
        files::write_public(
            self.platform,
            nit,
            &names.signed,
            self.signed.xml.as_bytes(),
        )
        .await?;
        files::write_public(self.platform, nit, &names.package, &archive).await?;
        let signed_name = format!("{xml_name}.xml");
        let signed = Location::signed(company.id, &signed_name);
        let signed_location = Failure::invariant(signed, "safe internal file name")?;
        self.platform
            .storage
            .write(&signed_location, self.signed.xml.as_bytes())
            .await?;
        self.record(consecutive, names, 0).await?;
        let pdf = super::delivery::print(self, names).await?;
        let name = catalog::type_documents()
            .get(id(context.range.type_document_id))
            .map_or("", |document| document.name);
        let mut reply = json!({
            "message": format!("{name} #{consecutive} generada y agregada con éxito al batch {batch}.zip"),
            "invoicexml": STANDARD.encode(&self.signed.xml),
            "zipinvoicexml": STANDARD.encode(&archive),
            "unsignedinvoicexml": STANDARD.encode(&self.signed.unsigned),
            "urlinvoicexml": names.signed,
            "urlinvoicepdf": pdf,
        });
        reply[context.kind.code_key] = json!(self.signed.stamped.code);
        if context.kind.code_key == "cufe" {
            reply["QRStr"] = json!(self.signed.stamped.qr);
        }
        Ok(Json(reply).into_response())
    }

    async fn deferred(&self, names: &Names, document_id: u64) -> Result<Response, Failure> {
        let pdf = super::delivery::print(self, names).await?;
        Ok(Json(json!({
            "success": true,
            "message": format!("Factura de contingencia #{} almacenada, pendiente de envio a la DIAN", self.consecutive()),
            "document_id": document_id,
            "cufe": self.signed.stamped.code,
            "QRStr": self.signed.stamped.qr,
            "urlinvoicexml": names.signed,
            "urlinvoicepdf": pdf,
            "certificate_days_left": self.certificate_days_left,
        }))
        .into_response())
    }

    pub fn reply(
        &self,
        success: bool,
        message: &str,
        names: &Names,
        attached: &str,
        response_dian: &Value,
        files: &Files,
    ) -> Value {
        let context = self.context;
        let resolution_days_left = context.range.date_to.map_or(Value::Null, |end| {
            json!(colombian_time::days_between(colombian_time::today(), end))
        });
        let mut reply = json!({
            "message": message,
            "send_email_success": files.mailed,
            "send_email_date_time": files.mailed,
            "urlinvoicexml": names.signed,
            "urlinvoicepdf": names.pdf,
            "urlinvoiceattached": format!("{attached}.xml"),
            "QRStr": self.signed.stamped.qr,
            "certificate_days_left": self.certificate_days_left,
            "ResponseDian": response_dian,
            "invoicexml": STANDARD.encode(&self.signed.xml),
            "zipinvoicexml": files.package,
            "unsignedinvoicexml": STANDARD.encode(&self.signed.unsigned),
            "reqfe": files.request,
            "rptafe": files.response,
            "attacheddocument": files.attached,
        });
        reply[context.kind.code_key] = json!(self.signed.stamped.code);
        if let Some(rips) = self.rips() {
            reply["rips"] = serde_json::from_str(&rips).unwrap_or_default();
        }
        if context.kind.invoice_reply() || context.line == Line::SupportDocuments {
            reply["resolution_days_left"] = resolution_days_left;
        }
        if context.kind.invoice_reply() {
            reply["success"] = json!(success);
            reply["whatsapp_response"] = files.whatsapp.clone();
        }
        reply
    }

    pub fn down() -> Response {
        refused(DOWN)
    }
}

pub struct Files {
    pub package: String,
    pub request: String,
    pub response: String,
    pub attached: String,
    pub mailed: bool,
    pub whatsapp: Value,
}
