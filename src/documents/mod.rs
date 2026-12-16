use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use dian::invoice::InvoiceOperation;
use serde_json::{Value, json};

use crate::api::{Body, Failure, Platform};
use crate::companies::{NumberingRange, Tenant};
use crate::plans::Quota;
use crate::validation;

mod batch;
mod delivery;
mod files;
mod letters;
mod pipeline;
mod printing;
mod record;

#[cfg(test)]
mod tests;

pub use delivery::{Attachment, attachment, recipients};
pub use files::attached_name;
pub use files::{counter, dian_name};
pub use letters::{Recipient, escape, package, send_document_mail};
pub use pipeline::{
    Delivery, UNAVAILABLE, catalog_url, engine_company, exchange, id, issue, issuer_codes,
    signature_slot,
};
pub use record::{StoredDocument, mailed as mark_mailed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Invoice(InvoiceOperation),
    CreditNote,
    DebitNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Invoices,
    SupportDocuments,
    EquivalentDocuments,
}

impl Line {
    #[must_use]
    pub fn quota(self) -> Quota {
        if self == Self::SupportDocuments {
            Quota::SupportDocuments
        } else {
            Quota::Invoices
        }
    }

    #[must_use]
    pub fn environment(self, company: &crate::companies::Company) -> u64 {
        company.environment_for(match self {
            Self::Invoices => 1,
            Self::SupportDocuments => 11,
            Self::EquivalentDocuments => 15,
        })
    }

    #[must_use]
    pub fn counterparty(self) -> &'static str {
        if self == Self::SupportDocuments {
            "seller"
        } else {
            "customer"
        }
    }
}

#[derive(Debug)]
pub struct Kind {
    pub path: &'static str,
    pub rules: &'static str,
    pub family: Family,
    pub unsigned: &'static str,
    pub code_key: &'static str,
    pub line: Line,
}

impl Kind {
    #[must_use]
    pub fn invoice_reply(&self) -> bool {
        matches!(self.family, Family::Invoice(_)) && self.line != Line::SupportDocuments
    }

    #[must_use]
    pub fn duplicate_key(&self) -> &'static str {
        if matches!(self.family, Family::CreditNote | Family::DebitNote)
            && self.line != Line::SupportDocuments
        {
            "cude"
        } else {
            "cufe"
        }
    }

    #[must_use]
    pub fn line_for(&self, data: &Value) -> Line {
        if flag(data, "is_eqdoc") {
            Line::EquivalentDocuments
        } else {
            self.line
        }
    }
}

const fn kind(
    path: &'static str,
    rules: &'static str,
    family: Family,
    code: (&'static str, &'static str),
    line: Line,
) -> Kind {
    Kind {
        path,
        rules,
        family,
        unsigned: code.0,
        code_key: code.1,
        line,
    }
}

const STANDARD: Family = Family::Invoice(InvoiceOperation::Standard);
const INVOICE: (&str, &str) = ("FE", "cufe");

pub const KINDS: [Kind; 11] = [
    kind(
        "invoice",
        include_str!("rules/invoice.rules"),
        STANDARD,
        INVOICE,
        Line::Invoices,
    ),
    kind(
        "invoice-export",
        include_str!("rules/invoice_export.rules"),
        STANDARD,
        INVOICE,
        Line::Invoices,
    ),
    kind(
        "invoice-contingency",
        include_str!("rules/invoice_contingency.rules"),
        STANDARD,
        ("FE", "cude"),
        Line::Invoices,
    ),
    kind(
        "invoice-aiu",
        include_str!("rules/invoice_aiu.rules"),
        Family::Invoice(InvoiceOperation::Aiu),
        INVOICE,
        Line::Invoices,
    ),
    kind(
        "invoice-mandate",
        include_str!("rules/invoice_mandate.rules"),
        Family::Invoice(InvoiceOperation::Mandate),
        INVOICE,
        Line::Invoices,
    ),
    kind(
        "invoice-transport",
        include_str!("rules/invoice_transport.rules"),
        Family::Invoice(InvoiceOperation::Transport),
        INVOICE,
        Line::Invoices,
    ),
    kind(
        "credit-note",
        include_str!("rules/credit_note.rules"),
        Family::CreditNote,
        ("NC", "cude"),
        Line::Invoices,
    ),
    kind(
        "debit-note",
        include_str!("rules/debit_note.rules"),
        Family::DebitNote,
        ("ND", "cude"),
        Line::Invoices,
    ),
    kind(
        "support-document",
        include_str!("rules/support_document.rules"),
        STANDARD,
        ("DS", "cuds"),
        Line::SupportDocuments,
    ),
    kind(
        "eqdoc",
        include_str!("rules/eqdoc.rules"),
        STANDARD,
        ("POS", "cude"),
        Line::EquivalentDocuments,
    ),
    kind(
        "sd-credit-note",
        include_str!("rules/sd_credit_note.rules"),
        Family::CreditNote,
        ("NDSN", "cuds"),
        Line::SupportDocuments,
    ),
];

pub const CONTINGENCY: Kind = kind(
    "invoice-contingency-4",
    include_str!("rules/invoice_contingency_4.rules"),
    STANDARD,
    ("FE", "cude"),
    Line::Invoices,
);

const BATCHABLE: [&str; 7] = [
    "invoice",
    "invoice-aiu",
    "invoice-mandate",
    "invoice-export",
    "invoice-contingency",
    "credit-note",
    "debit-note",
];

pub fn routes() -> Router<Platform> {
    let mut router = Router::new();
    for kind in &KINDS {
        router = router
            .route(
                &format!("/ubl2.1/{}", kind.path),
                post(
                    move |State(platform): State<Platform>, tenant: Tenant, body: Body| {
                        pipeline::issue(platform, tenant, kind, body, Delivery::Sync)
                    },
                ),
            )
            .route(
                &format!("/ubl2.1/{}/{{test_set_id}}", kind.path),
                post(
                    move |State(platform): State<Platform>,
                          tenant: Tenant,
                          Path(test_set): Path<String>,
                          body: Body| {
                        pipeline::issue(platform, tenant, kind, body, Delivery::TestSet(test_set))
                    },
                ),
            );
    }
    for kind in KINDS.iter().filter(|kind| BATCHABLE.contains(&kind.path)) {
        router = router.route(
            &format!("/ubl2.1/add-to-batch/{}/{{batch}}", kind.path),
            post(
                move |State(platform): State<Platform>,
                      tenant: Tenant,
                      Path(batch): Path<String>,
                      body: Body| async move {
                    batch::location(tenant.company.id, &batch)?;
                    pipeline::issue(platform, tenant, kind, body, Delivery::Batch(batch)).await
                },
            ),
        );
    }
    router
        .route("/ubl2.1/send-batch/{batch}", post(batch::send))
        .route(
            "/ubl2.1/regeneratepdf",
            post(printing::regenerate_requested),
        )
        .route(
            "/ubl2.1/regeneratepdf/{prefix}/{number}/{cufe}",
            post(printing::regenerate_addressed),
        )
        .route(
            "/reload-pdf/{identification}/{file}/{cufe}",
            get(printing::reload),
        )
        .route("/ubl2.1/invoice/preeliminar-view", post(printing::preview))
        .route("/ubl2.1/join-pdfs", post(printing::join))
        .route(
            "/ubl2.1/invoice-contingency-4",
            post(
                |State(platform): State<Platform>, tenant: Tenant, body: Body| {
                    pipeline::issue(platform, tenant, &CONTINGENCY, body, Delivery::Deferred)
                },
            ),
        )
        .route(
            "/ubl2.1/invoice-contingency-4/send_pendings",
            post(delivery::pending_all),
        )
        .route(
            "/ubl2.1/invoice-contingency-4/send_pendings/{prefix}",
            post(delivery::pending_prefix),
        )
        .route(
            "/ubl2.1/invoice-contingency-4/send_pendings/{prefix}/{number}",
            post(delivery::pending_one),
        )
        .route(
            "/ubl2.1/invoice/current_number/{type_document_id}",
            get(record::current_number),
        )
        .route(
            "/ubl2.1/invoice/current_number/{type_document_id}/{prefix}",
            get(record::current_number_prefixed),
        )
        .route(
            "/ubl2.1/invoice/current_number/{type_document_id}/{prefix}/{ignore_state}",
            get(record::current_number_any_state),
        )
        .route(
            "/ubl2.1/invoice/state_document/{type_document_id}/{number}",
            get(record::mark_accepted),
        )
        .route("/ubl2.1/next-consecutive", post(next_consecutive))
}

pub fn select_resolution<'a>(
    resolutions: &'a [NumberingRange],
    type_document_id: u64,
    data: &Value,
) -> Option<&'a NumberingRange> {
    let typed: Vec<&NumberingRange> = resolutions
        .iter()
        .filter(|resolution| resolution.type_document_id == type_document_id)
        .collect();
    if typed.len() < 2 {
        return typed.first().copied();
    }
    let number = data.get("resolution_number").and_then(text);
    let numbered: Vec<&NumberingRange> = typed
        .into_iter()
        .filter(|resolution| resolution.resolution == number)
        .collect();
    if numbered.len() < 2 {
        return numbered.first().copied();
    }
    let prefix = data.get("prefix").and_then(text);
    numbered
        .into_iter()
        .find(|resolution| resolution.prefix == prefix)
}

#[must_use]
pub fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

#[must_use]
pub fn flag(data: &Value, field: &str) -> bool {
    match data.get(field) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(text)) => !matches!(text.as_str(), "" | "0"),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
    }
}

pub async fn next_consecutive(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    let rules = "type_document_id required|in:1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26\nprefix required|string";
    validation::check(&platform.database, &data, rules).await?;
    let type_document_id = data
        .get("type_document_id")
        .and_then(text)
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or_default();
    let prefix = data.get("prefix").and_then(text);
    let resolutions =
        crate::companies::resolutions_of(&platform.database, tenant.company.id).await?;
    let Some(resolution) = resolutions.iter().find(|resolution| {
        resolution.type_document_id == type_document_id && resolution.prefix == prefix
    }) else {
        return Ok(Json(
            json!({"success": false, "message": "Attempt to read property \"prefix\" on null"}),
        ));
    };
    let last = record::last_number(
        &platform.database,
        &tenant.company.identification_number,
        type_document_id,
        resolution.prefix.as_deref(),
        true,
    )
    .await?;
    Ok(Json(json!({
        "success": true,
        "type_document_id": type_document_id,
        "prefix": resolution.prefix,
        "number": last.map_or(resolution.from, |number| number + 1),
    })))
}

pub async fn find_accepted(
    database: &sqlx::MySqlPool,
    nit: &str,
    prefix: Option<&str>,
    number: &str,
) -> Result<Option<StoredDocument>, sqlx::Error> {
    record::find(database, nit, prefix, number, 1).await
}

pub async fn attached_of(
    platform: &Platform,
    nit: &str,
    document: &StoredDocument,
) -> Result<String, Failure> {
    let stored = document
        .pdf
        .as_deref()
        .and_then(|pdf| pdf.strip_suffix(".pdf"))
        .and_then(|stem| stem.split_once('-'));
    let response = platform
        .storage
        .read_optional(stored.and_then(|(signed, consecutive)| {
            crate::storage::Location::public(
                nit,
                &format!(
                    "Rpta{}-{consecutive}.xml",
                    signed.strip_suffix('S').unwrap_or(signed)
                ),
            )
        }))
        .await?;
    let file_name = response
        .and_then(|bytes| {
            roxmltree::Document::parse(&String::from_utf8_lossy(&bytes))
                .ok()
                .and_then(|xml| {
                    xml.descendants()
                        .find(|node| node.tag_name().name() == "XmlFileName")
                        .and_then(|node| node.text())
                        .map(str::to_owned)
                })
        })
        .unwrap_or_default();
    Ok(files::attached_name(&file_name))
}
