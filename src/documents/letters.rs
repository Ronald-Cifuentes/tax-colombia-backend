use std::io::{Cursor, Write as _};

use serde_json::Value;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::record::StoredDocument;
use crate::api::Platform;
use crate::companies::Tenant;
use crate::mail::{Letter, MailError, Smtp};
use crate::storage::Location;

pub struct Recipient<'a> {
    pub email: &'a str,
    pub name: &'a str,
    pub identification_number: &'a str,
    pub portal: bool,
}

#[must_use]
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

#[must_use]
pub fn thousands(value: f64) -> String {
    let fixed = format!("{:.2}", value.abs());
    let (integer, decimals) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let grouped: Vec<String> = integer
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect();
    format!(
        "{}{}.{decimals}",
        if value < 0.0 { "-" } else { "" },
        grouped.join(",")
    )
}

fn custom<'a>(request: &'a Value, field: &str) -> Option<&'a str> {
    request.get(field).and_then(Value::as_str)
}

#[must_use]
pub fn body(
    platform: &Platform,
    tenant: &Tenant,
    document: &StoredDocument,
    recipient: &Recipient,
    request: &Value,
) -> String {
    let consecutive = format!(
        "{}{}",
        document.prefix.as_deref().unwrap_or_default(),
        document.number
    );
    let company = &tenant.company;
    let header = custom(request, "html_header").map_or_else(
        || {
            format!(
                "<p>Señor(es), {} identificado con NIT {} </p><p style=\"margin-bottom: 5px !important; margin-top: 5px !important;\">Le informamos ha recibido un documento electronico de {}.</p><p></p>",
                escape(recipient.name),
                escape(recipient.identification_number),
                escape(&tenant.user.name)
            )
        },
        str::to_owned,
    );
    let table = custom(request, "html_body").map_or_else(
        || {
            format!(
                "<table style=\"width: 100%; text-align: center;\"><thead><tr><th>N&uacute;mero de documento</th><th>Fecha</th><th>Valor</th></tr></thead>\
                 <tbody><tr><td><p>{}</p></td><td><p>{}</p></td><td><p>{}</p></td></tr></tbody></table><p>Adjunto en este correo encontrará el \
                 <span style=\"color: red !important\">PDF</span> y <span style=\"color: #0880e8 !important\">XML</span> de su documento.</p><p></p>",
                escape(&consecutive),
                document.date_issue.format("%Y-%m-%d %H:%M:%S"),
                thousands(document.total)
            )
        },
        str::to_owned,
    );
    let portal = format!(
        "{}/customerlogin/{}/{}",
        platform.settings.public_url,
        escape(&company.identification_number),
        escape(recipient.identification_number)
    );
    let buttons = custom(request, "html_buttons")
        .map_or_else(|| if recipient.portal { format!("<div style=\"display: inline-grid;padding: 5px;\"><a href=\"{portal}\">Ver factura</a></div><p></p>") } else { String::new() }, str::to_owned);
    let catalog = super::pipeline::catalog_url(u64::from(document.ambient_id));
    let verify = format!(
        "<a href=\"{catalog}/document/searchqr?documentkey={}\">Verificar En La DIAN</a>",
        escape(document.cufe.as_deref().unwrap_or_default())
    );
    let footer = custom(request, "html_footer").map_or_else(
        || {
            if recipient.portal {
                "<p>Previamente ha recibido un correo con las credenciales de ingreso a la plataforma.</p><p></p><p>Este es un sistema automático de aviso, por favor no responda este mensaje al correo.</p>"
                    .to_owned()
            } else {
                String::new()
            }
        },
        str::to_owned,
    );
    format!(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"UTF-8\"><title>Notificacion de Comprobante Electronico Nro {}-{}</title></head><body>\
         <div style=\"border-radius: 5px; border: solid 1px gray; padding: 20px;\">{header}{table}{buttons}{verify}{footer}</div></body></html>",
        escape(document.prefix.as_deref().unwrap_or_default()),
        escape(&document.number)
    )
}

pub async fn package(
    platform: &Platform,
    nit: &str,
    attached: &str,
    pdf: &str,
) -> Result<Vec<u8>, MailError> {
    let read = |name: String| async move {
        platform
            .storage
            .read_optional(Location::public(nit, &name))
            .await
            .map_err(MailError::from)
    };
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for (name, bytes) in [
        (
            format!("{attached}.xml"),
            read(format!("{attached}.xml")).await?,
        ),
        (format!("{attached}.pdf"), read(pdf.to_owned()).await?),
    ] {
        if let Some(bytes) = bytes {
            archive.start_file(name, options)?;
            archive.write_all(&bytes)?;
        }
    }
    Ok(archive.finish()?.into_inner())
}

pub async fn send_document_mail(
    platform: &Platform,
    tenant: &Tenant,
    document: &StoredDocument,
    attached: &str,
    recipient: &Recipient<'_>,
    request: &Value,
) -> Result<(), MailError> {
    let smtp = Smtp::resolve(
        request.get("smtp_parameters"),
        &tenant.user,
        platform.mail.defaults(),
    );
    let company = &tenant.company;
    let type_code = dian::catalog::type_documents()
        .get(u32::try_from(document.type_document_id).unwrap_or_default())
        .map_or("", |kind| kind.code);
    let subject = format!(
        "{};{};{}{};{};{}",
        company.identification_number,
        tenant.user.name,
        document.prefix.as_deref().unwrap_or_default(),
        document.number,
        type_code,
        tenant.user.name
    );
    let archive = package(
        platform,
        &company.identification_number,
        attached,
        document.pdf.as_deref().unwrap_or_default(),
    )
    .await?;
    let letter = Letter {
        to: recipient.email.to_owned(),
        subject,
        html: body(platform, tenant, document, recipient, request),
        attachments: vec![(format!("{attached}.zip"), archive)],
    };
    platform.mail.send(&smtp, letter).await
}
