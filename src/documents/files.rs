use chrono::Datelike;
use sqlx::MySqlPool;

use crate::api::{Failure, Platform};
use crate::colombian_time;
use crate::storage::Location;

pub struct Names {
    pub unsigned: String,
    pub signed: String,
    pub package: String,
    pub request: String,
    pub response: String,
    pub pdf: String,
}

#[must_use]
pub fn document_files(unsigned_prefix: &str, consecutive: &str) -> Names {
    Names {
        unsigned: format!("{unsigned_prefix}-{consecutive}.xml"),
        signed: format!("{unsigned_prefix}S-{consecutive}.xml"),
        package: format!("{unsigned_prefix}S-{consecutive}.zip"),
        request: format!("Req{unsigned_prefix}-{consecutive}.xml"),
        response: format!("Rpta{unsigned_prefix}-{consecutive}.xml"),
        pdf: format!("{unsigned_prefix}S-{consecutive}.pdf"),
    }
}

pub async fn read_public(
    platform: &Platform,
    nit: &str,
    name: &str,
) -> Result<Option<Vec<u8>>, Failure> {
    Ok(platform
        .storage
        .read_optional(Location::public(nit, name))
        .await?)
}

pub async fn write_public(
    platform: &Platform,
    nit: &str,
    name: &str,
    bytes: &[u8],
) -> Result<(), Failure> {
    let location = Failure::invariant(Location::public(nit, name), "safe public file name")?;
    Ok(platform.storage.write(&location, bytes).await?)
}

#[must_use]
pub fn attached_name(xml_file_name: &str) -> String {
    ["fv", "ncq", "nd", "ni", "dse", "ads", "nc", "ar"]
        .iter()
        .fold(xml_file_name.to_owned(), |name, prefix| {
            name.replace(prefix, "ad")
        })
}

pub async fn counter(
    database: &MySqlPool,
    company_id: u64,
    type_document_id: u64,
) -> Result<u64, sqlx::Error> {
    let now = colombian_time::now();
    let year = now.year();
    sqlx::query("INSERT IGNORE INTO sends (company_id, type_document_id, `year`, next_consecutive, created_at, updated_at) VALUES (?, ?, ?, 1, ?, ?)")
        .bind(company_id)
        .bind(type_document_id)
        .bind(year)
        .bind(now)
        .bind(now)
        .execute(database)
        .await?;
    Ok(sqlx::query(
        "UPDATE sends SET next_consecutive = LAST_INSERT_ID(next_consecutive) + 1, updated_at = ? WHERE company_id = ? AND type_document_id = ? AND `year` = ?",
    )
    .bind(now)
    .bind(company_id)
    .bind(type_document_id)
    .bind(year)
    .execute(database)
    .await?
    .last_insert_id())
}

#[must_use]
pub fn dian_name(prefix: &str, nit: &str, counter: u64) -> String {
    let year = colombian_time::now().year() % 100;
    format!("{prefix}{nit:0>10}000{year:02}{counter:0>8}")
}
