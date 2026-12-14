use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::Datelike;
use dian::catalog;
use serde_json::{Value, json};

use super::{Letter, Smtp};
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::Tenant;
use crate::documents::{escape, id, text};
use crate::storage::Location;
use crate::validation::{self, Errors, Lookup, Rules};

const EXTERNAL_RULES: &str = "
email required|email
subject required|string|max:255
message nullable|string
document_base64 required|string
filename required|string|max:255
document_type required|string|in:pdf,xml,zip
";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/send-email/external", post(external))
        .route("/ubl2.1/send_mail", post(graphic_representation))
}

fn rejected(errors: &Errors) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(
            json!({"success": false, "message": "Error de validación", "errors": errors.fields()}),
        ),
    )
        .into_response()
}

async fn external(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    if let Err(errors) = validation::validate(
        &data,
        &Rules::parse(EXTERNAL_RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await
    {
        return Ok(rejected(&errors));
    }
    let field = |name: &str| data.get(name).and_then(text).unwrap_or_default();
    let Ok(document) = STANDARD.decode(field("document_base64")) else {
        return Ok(rejected(&Errors::single(
            "document_base64",
            "El campo document base64 no contiene datos base64 válidos.",
        )));
    };
    let message = Some(field("message"))
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| "Adjunto encontrará el documento solicitado.".to_owned());
    let letter = Letter {
        to: field("email"),
        subject: field("subject"),
        html: format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body><p>{}</p></body></html>",
            escape(&message)
        ),
        attachments: vec![(field("filename"), document)],
    };
    let smtp = Smtp::resolve(
        data.get("smtp_parameters"),
        &tenant.user,
        platform.mail.defaults(),
    );
    Ok(match platform.mail.send(&smtp, letter).await {
        Ok(()) => {
            Json(json!({"success": true, "message": "Correo enviado exitosamente"})).into_response()
        }
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                json!({"success": false, "message": format!("Error al enviar el correo: {error}")}),
            ),
        )
            .into_response(),
    })
}

#[derive(sqlx::FromRow)]
struct Represented {
    type_document_id: u64,
    prefix: Option<String>,
    number: String,
    xml: Option<String>,
    pdf: Option<String>,
    client: Option<String>,
}

async fn graphic_representation(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    let number = data.get("number").and_then(text).unwrap_or_default();
    let prefix = data.get("number_full").and_then(text).map(|full| {
        full.split_once('-')
            .map_or_else(String::new, |(prefix, _)| prefix.to_owned())
    });
    let nit = &tenant.company.identification_number;
    let document: Option<Represented> = sqlx::query_as(
        "SELECT type_document_id, prefix, number, xml, pdf, client FROM documents WHERE identification_number = ? AND number = ? AND (? IS NULL OR prefix = ?) ORDER BY id LIMIT 1",
    )
    .bind(nit)
    .bind(&number)
    .bind(&prefix)
    .bind(&prefix)
    .fetch_optional(&platform.database)
    .await?;
    let Some(document) = document else {
        return Ok(Json(
            json!({"success": false, "message": format!("No se encontró el documento {number}.")}),
        ));
    };
    let mut attachments = Vec::with_capacity(2);
    for (stored, extension) in [(&document.xml, "xml"), (&document.pdf, "pdf")] {
        let bytes = platform
            .storage
            .read_optional(
                stored
                    .as_deref()
                    .and_then(|name| Location::public(nit, name)),
            )
            .await?;
        if let Some(bytes) = bytes {
            attachments.push((format!("{}.{extension}", document.number), bytes));
        }
    }
    let company = &tenant.user.name;
    let kind = catalog::type_documents()
        .get(id(document.type_document_id))
        .map_or("", |kind| kind.name);
    let client: Value = document
        .client
        .as_deref()
        .and_then(|client| serde_json::from_str(client).ok())
        .unwrap_or_default();
    let consecutive = format!(
        "{}{}",
        document.prefix.as_deref().unwrap_or_default(),
        document.number
    );
    let html = format!(
        "<!DOCTYPE html><html lang=\"es\"><body><h1>{company}</h1><h2>{kind} {consecutive}</h2><p>Hola, {client_name} representación grafica de tu {kind} {consecutive}.</p>\
         <p>Gracias,<br>{company}</p><p>© {year} {company}. Todos los derechos reservados.</p></body></html>",
        company = escape(company),
        kind = escape(kind),
        consecutive = escape(&consecutive),
        client_name = escape(
            client
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
        year = colombian_time::today().year(),
    );
    let letter = Letter {
        to: data.get("email").and_then(text).unwrap_or_default(),
        subject: format!("{company} - {kind} {}", document.number),
        html,
        attachments,
    };
    Ok(Json(
        match platform
            .mail
            .send(&Smtp::defaults(platform.mail.defaults()), letter)
            .await
        {
            Ok(()) => json!({"success": true, "message": "Email enviado con éxito."}),
            Err(error) => json!({"success": false, "message": error.to_string()}),
        },
    ))
}
