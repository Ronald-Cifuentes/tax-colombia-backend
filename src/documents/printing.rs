use axum::Json;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::NaiveDateTime;
use dian::header::Moment;
use dian::invoice::InvoiceOperation;
use dian::unique_code::Stamped;
use dian_pdf::requests::{Context as PrintContext, RepresentationRequest};
use dian_pdf::templates::Template;
use dian_transmission::{GetStatus, Operation};
use serde_json::{Value, json};
use sqlx::FromRow;

use super::files::{read_public, write_public};
use super::pipeline::{engine_company, rules};
use super::{Family, KINDS, select_resolution, text};
use crate::api::{Body, Failure, Platform};
use crate::companies::{NumberingRange, Tenant, resolutions_of};
use crate::inquiries;
use crate::validation::{self, Lookup};

pub struct Printing<'a> {
    pub tenant: &'a Tenant,
    pub range: &'a NumberingRange,
    pub family: Family,
    pub request: Value,
    pub stamped: Stamped,
    pub date: String,
    pub time: String,
}

pub async fn render(platform: &Platform, printing: Printing<'_>) -> Result<Vec<u8>, Failure> {
    let company = &printing.tenant.company;
    let engine_company = engine_company(printing.tenant);
    let range = printing.range;
    let shown =
        |date: Option<chrono::NaiveDate>| date.map(|date| date.to_string()).unwrap_or_default();
    let resolution = dian_pdf::printable_document::Resolution {
        number: range.resolution.clone().unwrap_or_default(),
        date: shown(range.resolution_date),
        prefix: range.prefix.clone().unwrap_or_default(),
        from: range.from.to_string(),
        to: range.to.to_string(),
        valid_from: shown(range.date_from),
        valid_to: shown(range.date_to),
    };
    let template = Template::select(
        u8::try_from(company.graphic_representation_template).ok(),
        None,
        false,
    );
    let logo = read_public(
        platform,
        &company.identification_number,
        &format!(
            "{}{}.jpg",
            company.identification_number,
            company.dv.as_deref().unwrap_or_default()
        ),
    )
    .await?;
    let undeclared = printing.request.get("deliveryterms").is_some()
        && printing.request["k_supplement"].get("FctConvCop").is_none();
    let rate = if undeclared {
        crate::exchange_rates::current_dollar(platform).await
    } else {
        None
    };
    let Printing {
        family,
        request,
        stamped,
        date,
        time,
        ..
    } = printing;
    tokio::task::spawn_blocking(move || {
        let representation: RepresentationRequest =
            serde_json::from_value(request.clone()).unwrap_or_default();
        let print = PrintContext {
            company: &engine_company,
            resolution: &resolution,
            stamped: &stamped,
            today: Moment {
                date: &date,
                time: &time,
            },
            template,
            representation: &representation,
        };
        let mut document = match family {
            Family::Invoice(_) => dian_pdf::requests::invoice(
                &serde_json::from_value(request).map_err(Failure::rejected)?,
                &print,
            ),
            Family::CreditNote => dian_pdf::requests::credit_note(
                &serde_json::from_value(request).map_err(Failure::rejected)?,
                &print,
            ),
            Family::DebitNote => dian_pdf::requests::debit_note(
                &serde_json::from_value(request).map_err(Failure::rejected)?,
                &print,
            ),
        };
        document.logo = logo;
        let trm = rate
            .as_deref()
            .and_then(|rate| rate.parse::<dian::ubl::Amount>().ok());
        if let (Some(export), Some(trm)) = (document.export.as_mut(), trm) {
            export.exchange_rate = trm;
        }
        dian_pdf::render(&document).map_err(Failure::internal)
    })
    .await
    .map_err(Failure::internal)?
}

const UNCONFIGURED: &str = "La resolución no está configurada.";

#[derive(FromRow)]
struct Printed {
    id: u64,
    type_document_id: u64,
    prefix: Option<String>,
    number: String,
    cufe: Option<String>,
    xml: Option<String>,
    pdf: String,
    request_api: Option<String>,
    date_issue: NaiveDateTime,
}

#[must_use]
pub fn family_of(type_document_id: u64) -> Family {
    match type_document_id {
        4 | 13 | 26 => Family::CreditNote,
        5 | 25 => Family::DebitNote,
        _ => Family::Invoice(InvoiceOperation::Standard),
    }
}

#[must_use]
pub fn authorized_number(message: &str) -> String {
    [
        "La Factura electrónica ",
        ", ha sido autorizada.",
        "de exportación ",
        "de contingencia ",
        "La Nota de crédito electrónica ",
        "La Nota de débito electrónica ",
        "La Documento Soporte Electrónico ",
        "La Nomina Individual ",
        "-",
        "La Nomima Individual De Ajustes ",
    ]
    .iter()
    .fold(message.to_owned(), |text, phrase| text.replace(phrase, ""))
}

#[must_use]
pub fn signed_details(xml: &str) -> (String, Option<(String, String)>) {
    let Ok(document) = roxmltree::Document::parse(xml) else {
        return (String::new(), None);
    };
    let find = |name: &str| {
        document
            .descendants()
            .find(|node| node.tag_name().name() == name)
            .and_then(|node| node.text())
            .map(str::to_owned)
    };
    let moment =
        find("IssueDate").zip(find("IssueTime").map(|time| time.chars().take(8).collect()));
    (find("QRCode").unwrap_or_default(), moment)
}

async fn reprint(
    platform: &Platform,
    tenant: &Tenant,
    document: &Printed,
    request: Value,
    code: &str,
) -> Result<Vec<u8>, Failure> {
    let resolutions = resolutions_of(&platform.database, tenant.company.id).await?;
    let range = select_resolution(&resolutions, document.type_document_id, &request)
        .ok_or(Failure::NotFound(UNCONFIGURED.to_owned()))?;
    let signed = platform
        .storage
        .read_optional(document.xml.as_deref().and_then(|name| {
            crate::storage::Location::public(&tenant.company.identification_number, name)
        }))
        .await?;
    let (qr, moment) = signed
        .map(|bytes| signed_details(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();
    let (date, time) = moment.unwrap_or_else(|| {
        (
            document.date_issue.format("%Y-%m-%d").to_string(),
            document.date_issue.format("%H:%M:%S").to_string(),
        )
    });
    let printing = Printing {
        tenant,
        range,
        family: family_of(document.type_document_id),
        request,
        stamped: Stamped {
            xml: String::new(),
            code: code.to_owned(),
            qr,
        },
        date,
        time,
    };
    let bytes = render(platform, printing).await?;
    write_public(
        platform,
        &tenant.company.identification_number,
        &document.pdf,
        &bytes,
    )
    .await?;
    Ok(bytes)
}

fn refusal(message: impl Into<String>) -> Response {
    Json(json!({"success": false, "message": message.into()})).into_response()
}

async fn regenerate(
    platform: Platform,
    tenant: Tenant,
    cufe: String,
    prefix: Option<String>,
    number: String,
    request: Option<Value>,
) -> Result<Response, Failure> {
    let nit = tenant.company.identification_number.clone();
    let by_code: Option<Printed> = sqlx::query_as(
        "SELECT id, type_document_id, prefix, number, cufe, xml, pdf, request_api, date_issue FROM documents WHERE identification_number = ? AND cufe = ? \
         AND state_document_id = 1 AND pdf IS NOT NULL ORDER BY id LIMIT 1",
    )
        .bind(&nit)
        .bind(&cufe)
        .fetch_optional(&platform.database)
        .await?;
    let document = match by_code {
        Some(document) => Some(document),
        None => {
            sqlx::query_as(
                "SELECT id, type_document_id, prefix, number, cufe, xml, pdf, request_api, date_issue FROM documents WHERE identification_number = ? \
                 AND prefix <=> ? AND number = ? AND state_document_id = 1 AND pdf IS NOT NULL ORDER BY id LIMIT 1",
            )
                .bind(&nit)
                .bind(&prefix)
                .bind(&number)
                .fetch_optional(&platform.database)
                .await?
        }
    };
    let Some(document) = document else {
        return Ok(refusal("Documento no encontrado..."));
    };
    if cufe.is_empty() {
        return Ok(refusal(
            "Debe enviar la propiedad CUFE en el JSON request...",
        ));
    }
    let inquiry = match inquiries::prepared(&platform, &tenant).await? {
        Ok(inquiry) => inquiry,
        Err(refusal) => return Ok(refusal),
    };
    let answer = match inquiries::ask(
        &platform,
        &tenant,
        &inquiry,
        &GetStatus { track_id: &cufe },
        tenant.company.type_environment_id,
        Some(("ZIP", &cufe)),
    )
    .await?
    {
        Ok(answer) => answer,
        Err(refusal) => return Ok(refusal),
    };
    let Some(status) = GetStatus::response(&answer)
        .ok()
        .filter(|status| status.is_valid)
    else {
        return Ok(refusal(
            "El CUFE en el request no esta validado en la DIAN, TrackId no existe en los registros de la DIAN...",
        ));
    };
    let authorized = authorized_number(status.status_message.as_deref().unwrap_or_default());
    let stored_prefix = document.prefix.clone().unwrap_or_default();
    if authorized != format!("{stored_prefix}{}", document.number) {
        return Ok(refusal(format!(
            "El CUFE en el request esta validado en la DIAN para el documento {authorized}, pero no corresponde al prefijo {stored_prefix} y numero {} del documento en la base de datos...",
            document.number
        )));
    }
    let requested_prefix = prefix.unwrap_or_default();
    if authorized != format!("{requested_prefix}{number}") {
        return Ok(refusal(format!(
            "El CUFE en el request esta validado en la DIAN para el documento {authorized}, pero no corresponde al prefijo {requested_prefix} y numero {number} enviados en el JSON request..."
        )));
    }
    if document.cufe != status.xml_document_key {
        sqlx::query("UPDATE documents SET cufe = ? WHERE id = ?")
            .bind(&cufe)
            .bind(document.id)
            .execute(&platform.database)
            .await?;
    }
    let request = request.unwrap_or_else(|| {
        document
            .request_api
            .as_deref()
            .and_then(|stored| serde_json::from_str(stored).ok())
            .unwrap_or_default()
    });
    let bytes = reprint(&platform, &tenant, &document, request, &cufe).await?;
    Ok(Json(json!({"success": true, "message": format!("Archivo: {} se encontro.", document.pdf), "filebase64": STANDARD.encode(bytes)})).into_response())
}

async fn invoice_rules(
    platform: &Platform,
    tenant: &Tenant,
    data: &Value,
) -> Result<Vec<NumberingRange>, Failure> {
    let resolutions = resolutions_of(&platform.database, tenant.company.id).await?;
    let type_document_id = data
        .get("type_document_id")
        .and_then(text)
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or_default();
    let range = select_resolution(&resolutions, type_document_id, data);
    validation::validate(
        data,
        &rules(&KINDS[0], &resolutions, range, type_document_id),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    Ok(resolutions)
}

pub async fn regenerate_requested(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    invoice_rules(&platform, &tenant, &data).await?;
    let cufe = data.get("cufe").and_then(text).unwrap_or_default();
    let prefix = data.get("prefix").and_then(text);
    let number = data.get("number").and_then(text).unwrap_or_default();
    regenerate(platform, tenant, cufe, prefix, number, Some(data)).await
}

pub async fn regenerate_addressed(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((prefix, number, cufe)): Path<(String, String, String)>,
) -> Result<Response, Failure> {
    regenerate(platform, tenant, cufe, Some(prefix), number, None).await
}

pub async fn reload(
    State(platform): State<Platform>,
    tenant: Tenant,
    Path((identification, file, cufe)): Path<(String, String, String)>,
) -> Result<Response, Failure> {
    if file.split('.').nth(1) != Some("pdf") {
        return Ok(refusal("Tipo de archivo no válido"));
    }
    if identification != tenant.company.identification_number {
        return Err(Failure::Forbidden(
            "Solo puede regenerar documentos de la empresa asociada a su token.".to_owned(),
        ));
    }
    let document: Option<Printed> = sqlx::query_as("SELECT id, type_document_id, prefix, number, cufe, xml, pdf, request_api, date_issue FROM documents WHERE identification_number = ? AND pdf = ? ORDER BY id LIMIT 1")
        .bind(&identification)
        .bind(&file)
        .fetch_optional(&platform.database)
        .await?;
    let Some(document) = document else {
        return Ok(refusal("Documento no encontrado..."));
    };
    let request: Value = document
        .request_api
        .as_deref()
        .and_then(|stored| serde_json::from_str(stored).ok())
        .unwrap_or_default();
    let requested_type = request
        .get("type_document_id")
        .and_then(text)
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or_default();
    if !(1..=3).contains(&requested_type) {
        return Ok(refusal("Tipo de documento no válido"));
    }
    reprint(&platform, &tenant, &document, request, &cufe).await?;
    Ok(Json(json!({"success": true, "message": "PDF regenerado correctamente"})).into_response())
}

pub async fn preview(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let resolutions = invoice_rules(&platform, &tenant, &data).await?;
    let selected = select_resolution(&resolutions, 1, &data);
    let range = Failure::invariant(selected, "validated numbering range")?;
    let consecutive = range.consecutive(
        data.get("number")
            .and_then(text)
            .and_then(|number| number.parse().ok())
            .unwrap_or_default(),
    );
    let now = crate::colombian_time::now();
    let printing = Printing {
        tenant: &tenant,
        range,
        family: Family::Invoice(InvoiceOperation::Standard),
        request: data,
        stamped: Stamped {
            xml: String::new(),
            code: String::new(),
            qr: String::new(),
        },
        date: now.format("%Y-%m-%d").to_string(),
        time: now.format("%H:%M:%S").to_string(),
    };
    let bytes = render(&platform, printing).await?;
    let name = format!("FES-{consecutive}.pdf");
    let nit = &tenant.company.identification_number;
    if read_public(&platform, nit, &name).await?.is_none() {
        write_public(&platform, nit, &name, &bytes).await?;
    }
    Ok(Json(json!({
        "success": true,
        "message": format!("Vista preeliminar #{consecutive} generada con éxito"),
        "urlinvoicepdf": name,
        "base64invoicepdf": STANDARD.encode(bytes),
    }))
    .into_response())
}

const JOINED_LIMIT: usize = 100;
const JOIN_RULES: &str = "
pdfs nullable|array
pdfs.*.type_document_id required|in:1,2,3,4,5,9,10,11,12
pdfs.*.prefix required|string
pdfs.*.number required|integer
name_joined_pdfs required|string
";

fn inherited(
    document: &lopdf::Document,
    page: lopdf::ObjectId,
    key: &[u8],
) -> Option<lopdf::Object> {
    std::iter::successors(document.get_dictionary(page).ok(), |node| {
        node.get(b"Parent")
            .and_then(lopdf::Object::as_reference)
            .ok()
            .and_then(|parent| document.get_dictionary(parent).ok())
    })
    .take(32)
    .find_map(|node| node.get(key).ok().cloned())
}

fn flattened(source: &[u8], first_id: u32) -> Result<lopdf::Document, lopdf::Error> {
    let mut document = lopdf::Document::load_mem(source)?;
    for page in document.get_pages().into_values() {
        let mut dictionary = document.get_dictionary(page)?.clone();
        for key in ["MediaBox", "CropBox", "Resources", "Rotate"] {
            if let Some(value) = inherited(&document, page, key.as_bytes()) {
                dictionary.set(key, value);
            }
        }
        document
            .objects
            .insert(page, lopdf::Object::Dictionary(dictionary));
    }
    document.renumber_objects_with(first_id);
    Ok(document)
}

fn distributed(
    document: lopdf::Document,
    merged: &mut lopdf::Document,
    pages: &mut std::collections::BTreeMap<lopdf::ObjectId, lopdf::Object>,
) {
    let page_ids: Vec<lopdf::ObjectId> = document.get_pages().into_values().collect();
    for (id, object) in document.objects {
        if page_ids.contains(&id) {
            pages.insert(id, object);
        } else if !matches!(
            object.type_name().unwrap_or_default(),
            b"Catalog" | b"Pages" | b"Outlines" | b"Outline"
        ) {
            merged.objects.insert(id, object);
        }
    }
}

pub fn merge(sources: &[Vec<u8>]) -> Result<Vec<u8>, lopdf::Error> {
    let mut merged = lopdf::Document::with_version("1.5");
    let mut pages = std::collections::BTreeMap::new();
    let mut next_id = 1;
    for source in sources {
        let document = flattened(source, next_id)?;
        next_id = document.max_id + 1;
        distributed(document, &mut merged, &mut pages);
    }
    let root = (next_id, 0);
    let catalog = (next_id + 1, 0);
    let kids: Vec<lopdf::Object> = pages
        .keys()
        .copied()
        .map(lopdf::Object::Reference)
        .collect();
    for (id, object) in pages {
        let mut dictionary = object.as_dict()?.clone();
        dictionary.set("Parent", root);
        merged
            .objects
            .insert(id, lopdf::Object::Dictionary(dictionary));
    }
    let mut tree = lopdf::Dictionary::new();
    tree.set("Type", lopdf::Object::Name(b"Pages".to_vec()));
    tree.set("Count", i64::try_from(kids.len()).unwrap_or(i64::MAX));
    tree.set("Kids", kids);
    merged.objects.insert(root, lopdf::Object::Dictionary(tree));
    let mut catalog_dictionary = lopdf::Dictionary::new();
    catalog_dictionary.set("Type", lopdf::Object::Name(b"Catalog".to_vec()));
    catalog_dictionary.set("Pages", root);
    merged
        .objects
        .insert(catalog, lopdf::Object::Dictionary(catalog_dictionary));
    merged.trailer.set("Root", catalog);
    merged.max_id = next_id + 1;
    let mut output = Vec::new();
    merged.save_to(&mut output)?;
    Ok(output)
}

#[must_use]
pub fn signed_prefix(type_document_id: u64) -> &'static str {
    match type_document_id {
        4 => "NCS-",
        5 => "NDS-",
        9 => "NIS-",
        10 => "NAS-",
        11 => "DSS-",
        _ => "FES-",
    }
}

pub async fn join(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &crate::validation::Rules::parse(JOIN_RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let requested = data
        .get("pdfs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if requested.len() > JOINED_LIMIT {
        return Err(crate::validation::Errors::single(
            "pdfs",
            format!("Puede unir como máximo {JOINED_LIMIT} documentos."),
        )
        .into());
    }
    let nit = tenant.company.identification_number.clone();
    let mut sources = Vec::with_capacity(requested.len());
    for pdf in &requested {
        let kind = pdf
            .get("type_document_id")
            .and_then(text)
            .and_then(|id| id.parse().ok())
            .unwrap_or_default();
        let name = format!(
            "{}{}{}.pdf",
            signed_prefix(kind),
            pdf.get("prefix").and_then(text).unwrap_or_default(),
            pdf.get("number").and_then(text).unwrap_or_default()
        );
        let Some(bytes) = read_public(&platform, &nit, &name).await? else {
            return Ok(refusal(format!("No se encontro el archivo: {name}")));
        };
        sources.push(bytes);
    }
    let output = data
        .get("name_joined_pdfs")
        .and_then(text)
        .unwrap_or_default();
    if crate::storage::Location::public(&nit, &output).is_none() {
        return Err(crate::validation::Errors::single(
            "name_joined_pdfs",
            "El nombre del archivo no es válido.",
        )
        .into());
    }
    let joined = match tokio::task::spawn_blocking(move || merge(&sources))
        .await
        .map_err(Failure::internal)?
    {
        Ok(joined) => joined,
        Err(error) => return Ok(refusal(error.to_string())),
    };
    write_public(&platform, &nit, &output, &joined).await?;
    Ok(Json(json!({"success": true, "message": "Operacion realizada con exito.", "pdfbase64": STANDARD.encode(joined)})).into_response())
}
