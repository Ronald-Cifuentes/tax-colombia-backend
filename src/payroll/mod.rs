use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian::catalog;
use dian::unique_code::Stamped;
use dian_payroll::adjustment::{AdjustmentRequest, render_adjustment};
use dian_payroll::employer::Issuer;
use dian_payroll::payroll::{PayrollRequest, render_payroll};
use dian_signature::{EnvelopedSignature, sign_document};
use dian_transmission::{Operation, SendNominaSync, SendTestSetAsync};
use serde_json::{Value, json};

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::{Software, Tenant};
use crate::dian_gateway::envelope_json;
use crate::documents::{self, signature_slot};
use crate::inquiries::{self, Equipped, Inquiry};
use crate::plans::Quota;
use crate::storage::Location;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route(
            "/ubl2.1/payroll",
            post(
                |State(platform): State<Platform>, tenant: Tenant, body: Body| {
                    issue(platform, tenant, Kind::Individual, body, None)
                },
            ),
        )
        .route(
            "/ubl2.1/payroll/{test_set_id}",
            post(
                |State(platform): State<Platform>,
                 tenant: Tenant,
                 Path(test_set): Path<String>,
                 body: Body| {
                    issue(platform, tenant, Kind::Individual, body, Some(test_set))
                },
            ),
        )
        .route(
            "/ubl2.1/payroll-adjust-note",
            post(
                |State(platform): State<Platform>, tenant: Tenant, body: Body| {
                    issue(platform, tenant, Kind::Adjustment, body, None)
                },
            ),
        )
        .route(
            "/ubl2.1/payroll-adjust-note/{test_set_id}",
            post(
                |State(platform): State<Platform>,
                 tenant: Tenant,
                 Path(test_set): Path<String>,
                 body: Body| {
                    issue(platform, tenant, Kind::Adjustment, body, Some(test_set))
                },
            ),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Individual,
    Adjustment,
}

impl Kind {
    #[must_use]
    pub fn type_document_id(self) -> u64 {
        if self == Self::Individual { 9 } else { 10 }
    }

    #[must_use]
    pub fn unsigned(self) -> &'static str {
        if self == Self::Individual { "NI" } else { "NA" }
    }
}

fn render(kind: Kind, data: &Value, issuer: &Issuer, time: &str) -> Result<Stamped, Failure> {
    match kind {
        Kind::Individual => render_payroll(
            &serde_json::from_value::<PayrollRequest>(data.clone()).map_err(Failure::rejected)?,
            issuer,
            time,
        ),
        Kind::Adjustment => render_adjustment(
            &serde_json::from_value::<AdjustmentRequest>(data.clone())
                .map_err(Failure::rejected)?,
            issuer,
            time,
        ),
    }
    .map_err(Failure::rejected)
}

struct Payroll<'a> {
    platform: &'a Platform,
    tenant: &'a Tenant,
    kind: Kind,
    data: &'a Value,
    inquiry: &'a Inquiry,
}

struct Sealed {
    stamped: Stamped,
    signed: String,
    package: String,
    signed_name: String,
    consecutive: String,
}

impl Payroll<'_> {
    fn environment(&self) -> u64 {
        self.tenant
            .company
            .environment_for(self.kind.type_document_id())
    }

    async fn sealed(&self, software: &Software) -> Result<Sealed, Failure> {
        let company = documents::engine_company(self.tenant);
        let environment_id = self.environment();
        let (environment, currency) =
            documents::issuer_codes(environment_id, self.tenant.company.type_currency_id)?;
        let catalog_url = documents::catalog_url(environment_id);
        let issuer = Issuer {
            company: &company,
            software_id: &software.identifier_payroll,
            software_pin: &software.pin_payroll,
            environment,
            currency,
            catalog_url,
        };
        let now = colombian_time::now();
        let stamped = render(
            self.kind,
            self.data,
            &issuer,
            &now.format("%H:%M:%S").to_string(),
        )?;
        let signing_time = now.format("%Y-%m-%dT%H:%M:%S%.3f-05:00").to_string();
        let signature = EnvelopedSignature {
            credentials: &self.inquiry.credentials,
            extension_content_position: signature_slot(&stamped.xml),
            signing_time: &signing_time,
            claimed_role: "supplier",
        };
        let signed = sign_document(&stamped.xml, &signature).map_err(Failure::internal)?;
        let field = |name: &str| documents::text(&self.data[name]).unwrap_or_default();
        let consecutive = format!("{}{}", field("prefix"), field("consecutive"));
        let counter = documents::counter(
            &self.platform.database,
            self.tenant.company.id,
            self.kind.type_document_id(),
        )
        .await?;
        let prefix = catalog::type_documents()
            .get(documents::id(self.kind.type_document_id()))
            .map_or("ni", |document| document.prefix);
        let xml_name =
            documents::dian_name(prefix, &self.tenant.company.identification_number, counter);
        let package = dian_transmission::package(&format!("{xml_name}.xml"), &signed)
            .map_err(Failure::internal)?;
        let unsigned = self.kind.unsigned();
        let signed_name = format!("{unsigned}S-{consecutive}.xml");
        let files = [
            (
                format!("{unsigned}-{consecutive}.xml"),
                stamped.xml.as_bytes().to_vec(),
            ),
            (signed_name.clone(), signed.as_bytes().to_vec()),
            (
                format!("{unsigned}S-{consecutive}.zip"),
                STANDARD.decode(&package).map_err(Failure::internal)?,
            ),
        ];
        for (name, bytes) in &files {
            let public = Location::public(&self.tenant.company.identification_number, name);
            let location = Failure::invariant(public, "safe payroll file name")?;
            self.platform.storage.write(&location, bytes).await?;
        }
        Ok(Sealed {
            stamped,
            signed,
            package,
            signed_name,
            consecutive,
        })
    }

    async fn recorded(&self, sealed: &Sealed, answer: &str) -> Result<(), Failure> {
        let accepted = SendNominaSync::response(answer).is_ok_and(|response| response.is_valid);
        let worker =
            documents::text(&self.data["worker"]["identification_number"]).unwrap_or_default();
        let now = colombian_time::now();
        sqlx::query(
            "INSERT INTO documents (identification_number, state_document_id, type_document_id, customer, prefix, number, xml, cufe, client_id, client, \
             currency_id, date_issue, sale, total_discount, total_tax, subtotal, total, version_ubl_id, ambient_id, request_api, response_dian, created_at, \
             updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 35, ?, 0, 0, 0, 0, 0, 2, ?, ?, ?, ?, ?)",
        )
        .bind(&self.tenant.company.identification_number)
        .bind(u32::from(accepted))
        .bind(self.kind.type_document_id())
        .bind(worker.chars().take(15).collect::<String>())
        .bind(documents::text(&self.data["prefix"]))
        .bind(documents::text(&self.data["consecutive"]).unwrap_or_default())
        .bind(&sealed.signed_name)
        .bind(&sealed.stamped.code)
        .bind(worker.chars().take(25).collect::<String>())
        .bind(self.data["worker"].to_string())
        .bind(now)
        .bind(self.environment())
        .bind(self.data.to_string())
        .bind(envelope_json(answer).to_string())
        .bind(now)
        .bind(now)
        .execute(&self.platform.database)
        .await?;
        if accepted {
            let event = json!({"type_document_id": self.kind.type_document_id(), "number": sealed.consecutive, "cufe": sealed.stamped.code, "state_document_id": 1, "previous_state_document_id": 0});
            self.platform
                .webhooks
                .notify(
                    self.tenant.company.id,
                    crate::webhooks::STATE_CHANGED,
                    event,
                )
                .await?;
        }
        Ok(())
    }
}

async fn issue(
    platform: Platform,
    tenant: Tenant,
    kind: Kind,
    Body(data): Body,
    test_set: Option<String>,
) -> Result<Response, Failure> {
    let quota = test_set.is_none().then_some(Quota::Payroll);
    let unconfigured = "La empresa no tiene configurado el software de nómina.";
    let Equipped { inquiry, software } =
        match inquiries::equipped(&platform, &tenant, quota, unconfigured).await? {
            Ok(prepared) => prepared,
            Err(refusal) => return Ok(refusal),
        };
    let payroll = Payroll {
        platform: &platform,
        tenant: &tenant,
        kind,
        data: &data,
        inquiry: &inquiry,
    };
    let sealed = payroll.sealed(&software).await?;
    let file_name = format!("{}.xml", sealed.consecutive);
    let environment = payroll.environment();
    let answer = match &test_set {
        Some(test_set) => {
            let operation = SendTestSetAsync {
                file_name: &file_name,
                content_file: &sealed.package,
                test_set_id: test_set,
            };
            inquiries::ask(&platform, &tenant, &inquiry, &operation, environment, None).await?
        }
        None => {
            inquiries::ask(
                &platform,
                &tenant,
                &inquiry,
                &SendNominaSync {
                    content_file: &sealed.package,
                },
                environment,
                None,
            )
            .await?
        }
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    payroll.recorded(&sealed, &answer).await?;
    let title = if kind == Kind::Individual {
        "Nomina Individual"
    } else {
        "Nomina Individual de Ajuste"
    };
    Ok(Json(json!({
        "success": true,
        "message": format!("{title} #{} generada con éxito", sealed.consecutive),
        "ResponseDian": envelope_json(&answer),
        "payrollxml": STANDARD.encode(&sealed.signed),
        "zippayrollxml": sealed.package,
        "unsignedpayrollxml": STANDARD.encode(&sealed.stamped.xml),
        "urlpayrollxml": sealed.signed_name,
        "cune": sealed.stamped.code,
        "QRStr": sealed.stamped.qr,
        "certificate_days_left": inquiry.days_left,
    }))
    .into_response())
}
