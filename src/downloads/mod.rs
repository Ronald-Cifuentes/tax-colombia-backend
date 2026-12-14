use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::api::{Body, Failure, Platform};
use crate::companies::Tenant;
use crate::documents::attached_name;
use crate::storage::Location;

#[cfg(test)]
mod tests;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/invoice/xml/{file}", get(root_xml))
        .route("/invoice/pdf/{file}", get(root_pdf))
        .route("/invoice/{identification}/{file}", get(attachment))
        .route("/receivedfile/{identification}/{file}", get(received))
        .route("/download-file", post(download_file))
        .route("/view/{identification}/{file}", get(view))
        .route("/download/{identification}/{file}", get(public_download))
        .route(
            "/download/{identification}/{file}/{mode}",
            get(public_download_as),
        )
        .route(
            "/ubl2.1/download/{identification}/{file}",
            get(own_download),
        )
        .route(
            "/ubl2.1/download/{identification}/{file}/{mode}",
            get(own_download_as),
        )
}

#[must_use]
pub fn media_type(file: &str) -> &'static str {
    match file
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => "application/pdf",
        Some("xml") => "application/xml",
        Some("zip") => "application/zip",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

fn file_response(bytes: Vec<u8>, file: &str, disposition: &str) -> Response {
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(media_type(file)),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("{disposition}; filename=\"{file}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

fn missing(message: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"success": false, "message": "Error interno del servidor", "error": message})),
    )
        .into_response()
}

async fn root_file(platform: &Platform, file: &str, message: &str) -> Result<Response, Failure> {
    let bytes = platform
        .storage
        .read_optional(Location::root_file(file))
        .await?;
    Ok(bytes.map_or_else(
        || missing(message),
        |bytes| file_response(bytes, file, "inline"),
    ))
}

async fn root_xml(
    State(platform): State<Platform>,
    Path(file): Path<String>,
) -> Result<Response, Failure> {
    root_file(&platform, &file, "XML no encontrado").await
}

async fn root_pdf(
    State(platform): State<Platform>,
    Path(file): Path<String>,
) -> Result<Response, Failure> {
    root_file(&platform, &file, "PDF no encontrado").await
}

async fn read(
    platform: &Platform,
    identification: &str,
    file: &str,
) -> Result<Option<Vec<u8>>, Failure> {
    Ok(platform
        .storage
        .read_optional(Location::public(identification, file))
        .await?)
}

fn public(platform: &Platform) -> Result<(), Failure> {
    if platform.settings.public_download {
        Ok(())
    } else {
        Err(Failure::Disabled)
    }
}

async fn attachment(
    State(platform): State<Platform>,
    Path((identification, file)): Path<(String, String)>,
) -> Result<Response, Failure> {
    public(&platform)?;
    Ok(read(&platform, &identification, &file).await?.map_or_else(
        || missing("Archivo no encontrado"),
        |bytes| file_response(bytes, &file, "attachment"),
    ))
}

async fn received(
    State(platform): State<Platform>,
    Path((identification, file)): Path<(String, String)>,
) -> Result<Response, Failure> {
    public(&platform)?;
    let stored = match read(&platform, &identification, &file).await? {
        Some(bytes) => Some(bytes),
        None => {
            platform
                .storage
                .read_optional(Location::received(&identification, &file))
                .await?
        }
    };
    Ok(stored.map_or_else(
        || missing("Archivo no encontrado"),
        |bytes| file_response(bytes, &file, "attachment"),
    ))
}

async fn download_file(
    State(platform): State<Platform>,
    Body(data): Body,
) -> Result<Response, Failure> {
    public(&platform)?;
    let field = |name: &str| {
        data.get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let mode = data
        .get("type_response")
        .and_then(Value::as_str)
        .filter(|mode| *mode == "BASE64");
    download(&platform, &field("identification"), &field("file"), mode).await
}

async fn view(
    State(platform): State<Platform>,
    Path((identification, file)): Path<(String, String)>,
) -> Result<Response, Failure> {
    public(&platform)?;
    Ok(read(&platform, &identification, &file).await?.map_or_else(
        || missing("Archivo no encontrado"),
        |bytes| file_response(bytes, &file, "inline"),
    ))
}

pub async fn resolve(
    platform: &Platform,
    identification: &str,
    file: &str,
) -> Result<String, Failure> {
    let alias = ["Attachment-", "ZipAttachm-"]
        .iter()
        .find(|alias| file.starts_with(**alias));
    let Some(alias) = alias else {
        return Ok(file.to_owned());
    };
    let consecutive = file[alias.len()..].split('.').next().unwrap_or_default();
    let extension = if *alias == "ZipAttachm-" {
        "zip"
    } else {
        "xml"
    };
    for prefix in ["FE", "NC", "ND", "NI", "NA"] {
        if let Some(response) = read(
            platform,
            identification,
            &format!("Rpta{prefix}-{consecutive}.xml"),
        )
        .await?
        {
            let text = String::from_utf8_lossy(&response).into_owned();
            let name = roxmltree::Document::parse(&text)
                .ok()
                .and_then(|document| {
                    document
                        .descendants()
                        .find(|node| node.tag_name().name() == "XmlFileName")
                        .and_then(|node| node.text())
                        .map(attached_name)
                })
                .unwrap_or_default();
            return Ok(format!("{name}.{extension}"));
        }
    }
    Ok(format!(".{extension}"))
}

async fn download(
    platform: &Platform,
    identification: &str,
    file: &str,
    mode: Option<&str>,
) -> Result<Response, Failure> {
    let resolved = resolve(platform, identification, file).await?;
    let Some(bytes) = read(platform, identification, &resolved).await? else {
        return Ok(Json(
            json!({"success": false, "message": format!("No se encontro el archivo: {resolved}")}),
        )
        .into_response());
    };
    Ok(match mode {
        Some("BASE64") => Json(json!({"success": true, "message": format!("Archivo: {resolved} se encontro."), "filebase64": STANDARD.encode(bytes)})).into_response(),
        Some("INLINE") => file_response(bytes, &resolved, "inline"),
        _ => file_response(bytes, &resolved, "attachment"),
    })
}

async fn public_download(
    State(platform): State<Platform>,
    Path((identification, file)): Path<(String, String)>,
) -> Result<Response, Failure> {
    public(&platform)?;
    download(&platform, &identification, &file, None).await
}

async fn public_download_as(
    State(platform): State<Platform>,
    Path((identification, file, mode)): Path<(String, String, String)>,
) -> Result<Response, Failure> {
    public(&platform)?;
    download(&platform, &identification, &file, Some(&mode)).await
}

fn own(tenant: &Tenant, identification: &str) -> Result<(), Failure> {
    if tenant.company.identification_number == identification {
        Ok(())
    } else {
        Err(Failure::Forbidden(
            "Solo puede descargar archivos de la empresa asociada a su token.".to_owned(),
        ))
    }
}

async fn own_download(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((identification, file)): Path<(String, String)>,
) -> Result<Response, Failure> {
    own(&tenant, &identification)?;
    download(&platform, &identification, &file, None).await
}

async fn own_download_as(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((identification, file, mode)): Path<(String, String, String)>,
) -> Result<Response, Failure> {
    own(&tenant, &identification)?;
    download(&platform, &identification, &file, Some(&mode)).await
}
