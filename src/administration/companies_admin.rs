use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde_json::{Map, Value, json};

use super::{Administrator, Refusal, managed, user_json};
use crate::api::{Body, Platform};
use crate::companies::{self, Software};
use crate::mail::Smtp;
use crate::records;
use crate::validation::{self, Lookup, Rules};

const COMPANY_RULES: &str = "
identification_number required|numeric|digits_between:1,15
dv required|numeric|digits:1
type_document_identification_id required|exists:type_document_identifications,id
type_regime_id required|exists:type_regimes,id
type_liability_id required|exists:type_liabilities,id
municipality_id required|exists:municipalities,id
merchant_registration required|string
phone required|string|max:20
address required|string
";

const MAIL_RULES: &str = "
mail_host required|string
mail_port required|integer
mail_username required|string
mail_password nullable|string
mail_encryption required|in:tls,ssl
mail_from_address required|email
mail_from_name required|string
";

fn catalog_query(name: &str) -> Option<&'static str> {
    Some(match name {
        "type_document_identifications" => {
            "SELECT * FROM type_document_identifications ORDER BY id"
        }
        "type_organizations" => "SELECT * FROM type_organizations ORDER BY id",
        "type_regimes" => "SELECT * FROM type_regimes ORDER BY id",
        "type_liabilities" => "SELECT * FROM type_liabilities ORDER BY id",
        "type_documents" => "SELECT * FROM type_documents ORDER BY id",
        "departments" => {
            "SELECT id, name, code, country_id FROM departments WHERE country_id = 46 ORDER BY id"
        }
        "municipalities" => {
            "SELECT m.id, m.name, m.code, m.department_id FROM municipalities m JOIN departments d ON d.id = m.department_id WHERE d.country_id = 46 ORDER BY m.id"
        }
        _ => return None,
    })
}

pub async fn catalogs(
    State(platform): State<Platform>,
    _: Administrator,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    let mut answer = Map::new();
    for name in query
        .get("names")
        .map(String::as_str)
        .unwrap_or_default()
        .split(',')
    {
        if let Some(sql) = catalog_query(name.trim()) {
            let rows = sqlx::query(sql).fetch_all(&platform.database).await?;
            answer.insert(
                name.trim().to_owned(),
                rows.iter().map(records::json).collect(),
            );
        }
    }
    Ok(Json(Value::Object(answer)))
}

pub async fn taxes(
    State(platform): State<Platform>,
    _: Administrator,
) -> Result<Json<Value>, Refusal> {
    let rows = sqlx::query("SELECT id, name, description, code FROM taxes ORDER BY id")
        .fetch_all(&platform.database)
        .await?;
    Ok(Json(rows.iter().map(records::json).collect()))
}

pub async fn list(
    State(platform): State<Platform>,
    administrator: Administrator,
) -> Result<Json<Value>, Refusal> {
    let rows = sqlx::query(
        "SELECT c.id, c.identification_number, c.dv, c.type_document_identification_id, c.type_regime_id, c.type_liability_id, c.municipality_id, \
         c.merchant_registration, c.address, c.phone, u.name, u.email, u.api_token, \
         (SELECT COUNT(*) FROM documents d WHERE d.identification_number = c.identification_number) AS total_documents, \
         (SELECT t.name FROM certificates t WHERE t.company_id = c.id ORDER BY t.id DESC LIMIT 1) AS certificate_name, \
         (SELECT DATE_FORMAT(t.expiration_date, '%Y-%m-%d') FROM certificates t WHERE t.company_id = c.id ORDER BY t.id DESC LIMIT 1) AS certificate_expiration \
         FROM companies c JOIN users u ON u.id = c.user_id WHERE ? OR c.user_id = ? ORDER BY c.id LIMIT 1000",
    )
    .bind(administrator.is_platform_admin())
    .bind(administrator.user.id)
    .fetch_all(&platform.database)
    .await?;
    let companies: Vec<Value> = rows
        .iter()
        .map(records::json)
        .map(|row| {
            let stored = row["api_token"].as_str().unwrap_or_default().to_owned();
            let token = platform.vault.reveal_token(&stored).unwrap_or(stored);
            let certificate = row["certificate_name"].is_string().then(|| json!({"name": row["certificate_name"], "expiration_date": row["certificate_expiration"]}));
            json!({
                "id": row["id"], "identification_number": row["identification_number"], "dv": row["dv"], "total_documents": row["total_documents"],
                "user": {"name": row["name"], "email": row["email"], "api_token": token},
                "type_document_identification_id": row["type_document_identification_id"], "type_regime_id": row["type_regime_id"],
                "type_liability_id": row["type_liability_id"], "municipality_id": row["municipality_id"], "merchant_registration": row["merchant_registration"],
                "address": row["address"], "phone": row["phone"], "certificate": certificate,
            })
        })
        .collect();
    Ok(Json(
        json!({"can_create_companies": administrator.is_platform_admin(), "companies": companies}),
    ))
}

pub async fn records(
    State(platform): State<Platform>,
    administrator: Administrator,
) -> Result<Json<Value>, Refusal> {
    let rows = sqlx::query(
        "SELECT u.id AS `key`, c.identification_number, u.name, u.email, DATE_FORMAT(u.created_at, '%Y-%m-%d') AS created_at, u.api_token \
         FROM users u LEFT JOIN companies c ON c.user_id = u.id WHERE ? OR u.id = ? ORDER BY u.id LIMIT 1000",
    )
    .bind(administrator.is_platform_admin())
    .bind(administrator.user.id)
    .fetch_all(&platform.database)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut fields = records::object(row);
            let stored = fields
                .remove("api_token")
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            fields.insert(
                "token".to_owned(),
                json!(platform.vault.reveal_token(&stored).unwrap_or(stored)),
            );
            Value::Object(fields)
        })
        .collect();
    Ok(Json(json!({"data": data})))
}

pub async fn profile(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Refusal> {
    let tenant = managed(&platform, &administrator, &nit).await?;
    let software = Software::of_company(&platform.database, tenant.company.id).await?;
    let company = &tenant.company;
    let family = |environment: u64, url: Option<&str>, identity: Option<(&str, &str)>| json!({"environment_id": environment, "software_url": url, "software": identity.map(|(identifier, pin)| json!({"identifier": identifier, "pin": pin}))});
    let user = user_json(&platform, &tenant.user);
    let support = software.as_ref().and_then(|software| {
        software
            .identifier_support_document
            .as_deref()
            .zip(software.pin_support_document.as_deref())
    });
    Ok(Json(json!({
        "id": company.id, "identification_number": company.identification_number, "dv": company.dv, "name": user["name"], "email": user["email"],
        "api_token": user["api_token"],
        "environments": {
            "invoice": family(company.type_environment_id, software.as_ref().map(|software| software.url.as_str()), software.as_ref().map(|software| (software.identifier.as_str(), software.pin.as_str()))),
            "support": family(company.environment_for(11), software.as_ref().and_then(|software| software.url_support_document.as_deref()), support),
            "event": family(company.environment_for(8), software.as_ref().and_then(|software| software.url_event.as_deref()), None),
        }
    })))
}

async fn company_by_id(
    platform: &Platform,
    administrator: &Administrator,
    reference: &str,
) -> Result<companies::Tenant, Refusal> {
    let nit: Option<String> =
        sqlx::query_scalar("SELECT identification_number FROM companies WHERE id = ?")
            .bind(reference.parse::<u64>().unwrap_or_default())
            .fetch_optional(&platform.database)
            .await?;
    managed(platform, administrator, &nit.unwrap_or_default()).await
}

pub async fn update(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(reference): Path<String>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = company_by_id(&platform, &administrator, &reference).await?;
    validation::validate(
        &data,
        &Rules::parse(COMPANY_RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let field = |name: &str| crate::documents::text(&data[name]).unwrap_or_default();
    sqlx::query(
        "UPDATE companies SET identification_number = ?, dv = ?, type_document_identification_id = ?, type_regime_id = ?, type_liability_id = ?, \
         municipality_id = ?, merchant_registration = ?, phone = ?, address = ?, updated_at = ? WHERE id = ?",
    )
    .bind(field("identification_number"))
    .bind(field("dv"))
    .bind(field("type_document_identification_id"))
    .bind(field("type_regime_id"))
    .bind(field("type_liability_id"))
    .bind(field("municipality_id"))
    .bind(field("merchant_registration"))
    .bind(field("phone"))
    .bind(field("address"))
    .bind(crate::colombian_time::now())
    .bind(tenant.company.id)
    .execute(&platform.database)
    .await?;
    Ok(Json(
        json!({"success": true, "message": "Empresa actualizada exitosamente"}),
    ))
}

pub async fn mail_settings(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(reference): Path<String>,
) -> Result<Json<Value>, Refusal> {
    let tenant = company_by_id(&platform, &administrator, &reference).await?;
    let user = &tenant.user;
    Ok(Json(json!({
        "company": {"name": user.name, "email": user.email, "identification_number": tenant.company.identification_number, "dv": tenant.company.dv},
        "settings": {
            "mail_host": user.mail_host, "mail_port": user.mail_port.as_deref().and_then(|port| port.parse::<u16>().ok()), "mail_username": user.mail_username,
            "mail_encryption": user.mail_encryption, "mail_from_address": user.mail_from_address, "mail_from_name": user.mail_from_name,
            "has_custom_config": Smtp::of_user(user).is_some(),
        }
    })))
}

pub async fn store_mail_settings(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(reference): Path<String>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let tenant = company_by_id(&platform, &administrator, &reference).await?;
    let keeps_password = Smtp::of_user(&tenant.user).is_some();
    let rules = if keeps_password {
        MAIL_RULES.to_owned()
    } else {
        MAIL_RULES.replace(
            "mail_password nullable|string",
            "mail_password required|string",
        )
    };
    validation::validate(
        &data,
        &Rules::parse(&rules, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let field = |name: &str| crate::documents::text(&data[name]);
    sqlx::query(
        "UPDATE users SET mail_host = ?, mail_port = ?, mail_username = ?, mail_password = COALESCE(?, mail_password), mail_encryption = ?, \
         mail_from_address = ?, mail_from_name = ?, updated_at = ? WHERE id = ?",
    )
    .bind(field("mail_host"))
    .bind(field("mail_port"))
    .bind(field("mail_username"))
    .bind(field("mail_password"))
    .bind(field("mail_encryption"))
    .bind(field("mail_from_address"))
    .bind(field("mail_from_name"))
    .bind(crate::colombian_time::now())
    .bind(tenant.user.id)
    .execute(&platform.database)
    .await?;
    Ok(Json(
        json!({"message": "Configuración de correo actualizada correctamente."}),
    ))
}
