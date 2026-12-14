use std::io::{Cursor, Write};

use axum::Json;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian_transmission::SendBillAsync;
use serde_json::json;
use sqlx::MySqlPool;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::access;
use crate::api::{Failure, Platform};
use crate::companies::Tenant;
use crate::inquiries;
use crate::storage::Location;
use crate::validation::Errors;

pub const LIMIT: usize = 50;

pub fn location(company_id: u64, batch: &str) -> Result<Location, Failure> {
    Location::packaged(company_id, &format!("{batch}.zip"))
        .ok_or_else(|| Errors::single("batch", "El nombre del batch no es válido.").into())
}

pub fn append(existing: Option<Vec<u8>>, name: &str, xml: &str) -> Result<Vec<u8>, Failure> {
    let mut archive = match existing {
        Some(bytes) => {
            if ZipArchive::new(Cursor::new(bytes.as_slice()))
                .map_err(Failure::internal)?
                .len()
                >= LIMIT
            {
                return Err(Errors::single(
                    "batch",
                    format!("El batch no puede contener más de {LIMIT} documentos."),
                )
                .into());
            }
            ZipWriter::new_append(Cursor::new(bytes)).map_err(Failure::internal)?
        }
        None => ZipWriter::new(Cursor::new(Vec::new())),
    };
    archive
        .start_file(name, SimpleFileOptions::default())
        .and_then(|()| archive.write_all(xml.as_bytes()).map_err(ZipError::Io))
        .and_then(|()| archive.finish())
        .map(Cursor::into_inner)
        .map_err(Failure::internal)
}

pub async fn locked<T, F>(
    database: &MySqlPool,
    company_id: u64,
    batch: &str,
    work: F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let name = format!("dian_batch_{company_id}_{}", &access::digest(batch)[..32]);
    let mut connection = database.acquire().await?;
    sqlx::query_scalar::<_, i64>("SELECT IF(GET_LOCK(?, 30) = 1, 1, NULL)")
        .bind(&name)
        .fetch_one(&mut *connection)
        .await?;
    let outcome = work.await;
    sqlx::query("SELECT RELEASE_LOCK(?)")
        .bind(&name)
        .execute(&mut *connection)
        .await?;
    outcome
}

pub async fn send(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path(batch): Path<String>,
) -> Result<Response, Failure> {
    let company = &tenant.company;
    let location = location(company.id, &batch)?;
    let inquiry = match inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let Some(archive) = platform.storage.read(&location).await? else {
        return Err(Failure::NotFound(format!(
            "El batch {batch}.zip no existe."
        )));
    };
    let content = STANDARD.encode(&archive);
    let operation = SendBillAsync {
        file_name: &format!("{batch}.zip"),
        content_file: &content,
    };
    let answer = match inquiries::ask(
        &platform,
        &tenant,
        &inquiry,
        &operation,
        company.type_environment_id,
        Some(("BATCH", &batch)),
    )
    .await?
    {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    Ok(Json(json!({
        "message": format!("Batch {batch}.zip enviado con éxito"),
        "ResponseDian": crate::dian_gateway::envelope_json(&answer),
        "zipinvoicexml": content,
        "reqfe": inquiries::stored_base64(&platform, &tenant, &format!("ReqBATCH-{batch}.xml")).await?,
        "rptafe": STANDARD.encode(&answer),
    }))
    .into_response())
}
