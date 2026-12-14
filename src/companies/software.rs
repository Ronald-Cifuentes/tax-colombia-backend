use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Tenant, moment};
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::validation::{self, Lookup, Rules};

const RULES: &str = "
id nullable|string
pin nullable|required_with:id|numeric|digits:5
url nullable|string|url
idpayroll nullable|string
pinpayroll nullable|required_with:idpayroll|numeric|digits:5
urlpayroll nullable|string|url
ideqdocs nullable|string
pineqdocs nullable|required_with:ideqdocs|numeric|digits:5
urleqdocs nullable|string|url
idsupportdocument nullable|string
pinsupportdocument nullable|required_with:idsupportdocument|numeric|digits:5
urlsupportdocument nullable|string|url
";

#[derive(Debug, Clone, FromRow)]
pub struct Software {
    pub id: u64,
    pub identifier: String,
    pub pin: String,
    pub identifier_payroll: String,
    pub pin_payroll: String,
    pub identifier_eqdocs: String,
    pub pin_eqdocs: String,
    pub url: String,
    pub url_payroll: String,
    pub url_eqdocs: String,
    pub url_support_document: Option<String>,
    pub identifier_support_document: Option<String>,
    pub pin_support_document: Option<String>,
    pub url_event: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl Software {
    pub async fn of_company(
        database: &MySqlPool,
        company_id: u64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, identifier, pin, identifier_payroll, pin_payroll, identifier_eqdocs, pin_eqdocs, url, url_payroll, url_eqdocs, \
             url_support_document, identifier_support_document, pin_support_document, url_event, created_at, updated_at FROM software \
             WHERE company_id = ? ORDER BY id LIMIT 1",
        )
        .bind(company_id)
        .fetch_optional(database)
        .await
    }

    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "identifier": self.identifier,
            "pin": self.pin,
            "identifier_payroll": self.identifier_payroll,
            "pin_payroll": self.pin_payroll,
            "identifier_eqdocs": self.identifier_eqdocs,
            "pin_eqdocs": self.pin_eqdocs,
            "url": self.url,
            "url_payroll": self.url_payroll,
            "url_eqdocs": self.url_eqdocs,
            "url_support_document": self.url_support_document,
            "identifier_support_document": self.identifier_support_document,
            "pin_support_document": self.pin_support_document,
            "url_event": self.url_event,
            "created_at": moment(self.created_at),
            "updated_at": moment(self.updated_at),
        })
    }
}

pub async fn store(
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
    let given = |field: &str| {
        data.get(field).and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_number().map(ToString::to_string))
        })
    };
    let either = |first: &str, second: &str| given(first).or_else(|| given(second));
    let habilitation = platform.settings.dian.habilitation.clone();
    let now = colombian_time::now();
    let current = Software::of_company(&platform.database, tenant.company.id).await?;
    match current {
        None => {
            sqlx::query(
                "INSERT INTO software (company_id, identifier, pin, url, url_payroll, identifier_payroll, pin_payroll, url_eqdocs, \
                 identifier_eqdocs, pin_eqdocs, url_support_document, identifier_support_document, pin_support_document, url_event, \
                 created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(tenant.company.id)
            .bind(given("id").unwrap_or_default())
            .bind(given("pin").unwrap_or_default())
            .bind(given("url").unwrap_or_else(|| habilitation.clone()))
            .bind(given("urlpayroll").unwrap_or_else(|| habilitation.clone()))
            .bind(given("idpayroll").unwrap_or_default())
            .bind(given("pinpayroll").unwrap_or_default())
            .bind(given("urleqdocs").unwrap_or_else(|| habilitation.clone()))
            .bind(given("ideqdocs").unwrap_or_default())
            .bind(given("pineqdocs").unwrap_or_default())
            .bind(given("urlsupportdocument").unwrap_or_else(|| habilitation.clone()))
            .bind(either("idsupportdocument", "identifier_support_document").unwrap_or_default())
            .bind(either("pinsupportdocument", "pin_support_document").unwrap_or_default())
            .bind(given("urlevent").unwrap_or_else(|| habilitation.clone()))
            .bind(now)
            .bind(now)
            .execute(&platform.database)
            .await?;
        }
        Some(software) => {
            sqlx::query(
                "UPDATE software SET identifier = ?, pin = ?, url = ?, url_payroll = ?, identifier_payroll = ?, pin_payroll = ?, url_eqdocs = ?, \
                 identifier_eqdocs = ?, pin_eqdocs = ?, url_support_document = ?, identifier_support_document = ?, pin_support_document = ?, \
                 url_event = ?, updated_at = ? WHERE id = ?",
            )
            .bind(given("id").unwrap_or(software.identifier))
            .bind(given("pin").unwrap_or(software.pin))
            .bind(given("url").unwrap_or_else(|| habilitation.clone()))
            .bind(given("urlpayroll").unwrap_or_else(|| habilitation.clone()))
            .bind(given("idpayroll").unwrap_or(software.identifier_payroll))
            .bind(given("pinpayroll").unwrap_or(software.pin_payroll))
            .bind(given("urleqdocs").unwrap_or(software.url_eqdocs))
            .bind(given("ideqdocs").unwrap_or(software.identifier_eqdocs))
            .bind(given("pineqdocs").unwrap_or(software.pin_eqdocs))
            .bind(given("urlsupportdocument").or(software.url_support_document))
            .bind(either("idsupportdocument", "identifier_support_document").or(software.identifier_support_document))
            .bind(either("pinsupportdocument", "pin_support_document").or(software.pin_support_document))
            .bind(given("urlevent").or(software.url_event))
            .bind(now)
            .bind(software.id)
            .execute(&platform.database)
            .await?;
        }
    }
    let software = Software::of_company(&platform.database, tenant.company.id).await?;
    Ok(Json(json!({
        "success": true,
        "message": "Software creado/actualizado con éxito",
        "software": software.map(|software| software.json()),
    })))
}
