use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use dian_transmission::{GetStatus, Operation};
use roxmltree::{Document, Node};
use serde_json::{Value, json};

use crate::api::{Failure, Platform};
use crate::colombian_time;
use crate::companies::{Tenant, resolutions_of};
use crate::customers;
use crate::documents::{self, Attachment};
use crate::inquiries::{self, Inquiry};
use crate::storage::Location;

#[cfg(test)]
mod tests;

const FILE_LIMIT: usize = 2000;

pub fn routes() -> Router<Platform> {
    Router::new().route("/add-customers-documentos-xml/{nit}", post(organize))
}

fn child<'a, 'input>(node: Node<'a, 'input>, path: &[&str]) -> Option<Node<'a, 'input>> {
    path.iter().try_fold(node, |current, name| {
        current
            .children()
            .find(|candidate| candidate.tag_name().name() == *name)
    })
}

fn text_at(node: Node, path: &[&str]) -> String {
    child(node, path)
        .and_then(|found| found.text())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn amount_at(node: Node, path: &[&str]) -> f64 {
    text_at(node, path).parse().unwrap_or_default()
}

#[derive(Debug, PartialEq)]
pub struct Imported {
    pub type_document_id: u64,
    pub supplier: String,
    pub customer: Value,
    pub prefix: Option<String>,
    pub identifier: String,
    pub cufe: String,
    pub date_issue: String,
    pub ambient_id: String,
    pub subtotal: f64,
    pub tax: f64,
    pub discount: f64,
    pub total: f64,
}

#[must_use]
pub fn imported(xml: &str) -> Option<Imported> {
    let document = Document::parse(xml).ok()?;
    let root = document.root_element();
    let type_document_id = match root.tag_name().name() {
        "Invoice" => 1,
        "CreditNote" => 4,
        "DebitNote" => 5,
        _ => return None,
    };
    let party = child(root, &["AccountingCustomerParty", "Party"])?;
    let totals = if type_document_id == 5 {
        "RequestedMonetaryTotal"
    } else {
        "LegalMonetaryTotal"
    };
    let prefix = root
        .descendants()
        .find(|node| node.tag_name().name() == "Prefix")
        .and_then(|node| node.text())
        .map(str::to_owned);
    let time = text_at(root, &["IssueTime"]);
    Some(Imported {
        type_document_id,
        supplier: text_at(
            root,
            &[
                "AccountingSupplierParty",
                "Party",
                "PartyTaxScheme",
                "CompanyID",
            ],
        ),
        customer: json!({
            "identification_number": text_at(party, &["PartyTaxScheme", "CompanyID"]),
            "name": text_at(party, &["PartyName", "Name"]),
            "phone": text_at(party, &["Contact", "Telephone"]),
            "email": text_at(party, &["Contact", "ElectronicMail"]),
            "address": text_at(party, &["PartyTaxScheme", "RegistrationAddress", "AddressLine", "Line"]),
        }),
        prefix,
        identifier: text_at(root, &["ID"]),
        cufe: text_at(root, &["UUID"]),
        date_issue: format!(
            "{} {}",
            text_at(root, &["IssueDate"]),
            time.split('-').next().unwrap_or_default()
        ),
        ambient_id: text_at(root, &["ProfileExecutionID"]),
        subtotal: amount_at(root, &[totals, "LineExtensionAmount"]),
        tax: amount_at(root, &[totals, "TaxInclusiveAmount"])
            - amount_at(root, &[totals, "TaxExclusiveAmount"]),
        discount: amount_at(root, &[totals, "AllowanceTotalAmount"]),
        total: amount_at(root, &[totals, "PayableAmount"]),
    })
}

async fn registered(
    platform: &Platform,
    tenant: &Tenant,
    document: &Imported,
    file: &str,
    prefix: Option<&str>,
) -> Result<bool, Failure> {
    let known: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents WHERE identification_number = ? AND cufe = ? AND state_document_id = 1")
        .bind(&tenant.company.identification_number)
        .bind(&document.cufe)
        .fetch_one(&platform.database)
        .await?;
    if known > 0 {
        return Ok(false);
    }
    let number = document
        .identifier
        .strip_prefix(prefix.unwrap_or_default())
        .unwrap_or(&document.identifier);
    let signed = file.split('-').next().unwrap_or_default();
    let consecutive = format!("{}{number}", prefix.unwrap_or_default());
    let customer = document.customer["identification_number"]
        .as_str()
        .unwrap_or_default();
    let now = colombian_time::now();
    sqlx::query(
        "INSERT INTO documents (identification_number, state_document_id, type_document_id, customer, prefix, number, xml, cufe, client_id, client, \
         currency_id, date_issue, sale, total_discount, taxes, total_tax, subtotal, total, version_ubl_id, ambient_id, request_api, pdf, created_at, \
         updated_at) VALUES (?, 1, ?, ?, ?, ?, ?, ?, ?, ?, 35, ?, ?, ?, '[]', ?, ?, ?, 2, ?, '[]', ?, ?, ?)",
    )
    .bind(&tenant.company.identification_number)
    .bind(document.type_document_id)
    .bind(customer.chars().take(15).collect::<String>())
    .bind(prefix)
    .bind(number)
    .bind(format!("{signed}-{consecutive}.xml"))
    .bind(&document.cufe)
    .bind(customer.chars().take(25).collect::<String>())
    .bind(document.customer.to_string())
    .bind(&document.date_issue)
    .bind(document.total)
    .bind(document.discount)
    .bind(document.tax)
    .bind(document.subtotal)
    .bind(document.total)
    .bind(document.ambient_id.parse::<u64>().unwrap_or(2))
    .bind(format!("{signed}-{consecutive}.pdf"))
    .bind(now)
    .bind(now)
    .execute(&platform.database)
    .await?;
    Ok(true)
}

async fn attached(
    platform: &Platform,
    tenant: &Tenant,
    inquiry: &Inquiry,
    document: &Imported,
    xml: &str,
) -> Result<bool, Failure> {
    let nit = &tenant.company.identification_number;
    let name = format!("Attachment-{}.xml", document.identifier);
    if platform
        .storage
        .read_optional(Location::public(nit, &name))
        .await?
        .is_some()
    {
        return Ok(false);
    }
    let environment = tenant.company.type_environment_id;
    let Ok(answer) = inquiries::ask(
        platform,
        tenant,
        inquiry,
        &GetStatus {
            track_id: &document.cufe,
        },
        environment,
        None,
    )
    .await?
    else {
        return Ok(false);
    };
    let Some(response) = GetStatus::response(&answer)
        .ok()
        .filter(|response| response.is_valid)
    else {
        return Ok(false);
    };
    let attachment = Attachment {
        platform,
        tenant,
        credentials: &inquiry.credentials,
        environment,
        signed: xml,
        answer: &response,
        code: &document.cufe,
        receiver: &Value::Null,
        prefix: "",
    };
    let (_, signed) = documents::attachment(&attachment).await?;
    let location = Failure::invariant(Location::public(nit, &name), "safe attachment name")?;
    platform.storage.write(&location, signed.as_bytes()).await?;
    Ok(true)
}

async fn organize(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(nit): Path<String>,
) -> Result<Response, Failure> {
    if tenant.company.identification_number != nit {
        return Err(Failure::Forbidden(
            "Solo puede importar los documentos de la empresa asociada a su token.".to_owned(),
        ));
    }
    let inquiry = match inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let resolutions = resolutions_of(&platform.database, tenant.company.id).await?;
    let mut counts = [0_u64; 3];
    let folder = Failure::invariant(Location::public_folder(&nit), "safe company folder")?;
    for file in platform.storage.files(&folder, FILE_LIMIT).await? {
        let signed = ["FES-", "NCS-", "NDS-"]
            .iter()
            .any(|prefix| file.starts_with(prefix))
            && file.to_ascii_uppercase().ends_with(".XML");
        let stored = if signed {
            platform
                .storage
                .read_optional(Location::public(&nit, &file))
                .await?
        } else {
            None
        };
        let xml = stored
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let Some(document) = imported(&xml) else {
            continue;
        };
        let resolution_prefix = resolutions
            .iter()
            .find(|resolution| resolution.type_document_id == document.type_document_id)
            .and_then(|resolution| resolution.prefix.clone());
        let prefix = if document.type_document_id == 1 {
            document.prefix.clone()
        } else {
            resolution_prefix
        };
        customers::register_counterparty(
            &platform,
            &tenant,
            &json!({"sendmail": true}),
            &document.customer,
        )
        .await?;
        counts[0] += 1;
        counts[1] +=
            u64::from(registered(&platform, &tenant, &document, &file, prefix.as_deref()).await?);
        counts[2] += u64::from(attached(&platform, &tenant, &inquiry, &document, &xml).await?);
    }
    Ok(Json(json!({
        "success": true,
        "message": "Importación de clientes y documentos finalizada.",
        "customers": counts[0],
        "documents": counts[1],
        "attachments": counts[2],
    }))
    .into_response())
}
