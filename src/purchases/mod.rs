use std::collections::HashMap;
use std::io::{Cursor, Read};

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian_transmission::{GetXmlByDocumentKey, Operation};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use zip::ZipArchive;

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::Tenant;
use crate::documents::text;
use crate::inquiries;
use crate::records;
use crate::storage::Location;
use crate::validation::{Errors, nit_check_digit};

const UNATTACHED: &str = "no-attached-document";

#[cfg(test)]
mod tests;

const EXTRACTION_LIMIT: usize = 200;
const LISTING_LIMIT: u32 = 100;
const MAX_REPORT_ENTRY: u64 = 32 * 1024 * 1024;

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/load-document-by-cufe", post(load_by_cufe))
        .route("/process-seller-document-reception", post(seller_reception))
        .route("/ubl2.1/purchases/extract", post(extract))
        .route("/ubl2.1/purchases", get(list))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Purchase {
    pub identification_number: String,
    pub dv: String,
    pub name_seller: String,
    pub type_document_id: u32,
    pub customer: String,
    pub customer_name: String,
    pub prefix: String,
    pub number: String,
    pub cufe: String,
    pub date_issue: String,
    pub sale: f64,
    pub total_discount: f64,
    pub subtotal: f64,
    pub total_tax: f64,
    pub total: f64,
    pub ambient_id: u32,
}

impl Purchase {
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "identification_number": self.identification_number,
            "dv": self.dv,
            "name_seller": self.name_seller,
            "state_document_id": 1,
            "type_document_id": self.type_document_id,
            "customer": self.customer,
            "customer_name": self.customer_name,
            "prefix": self.prefix,
            "number": self.number,
            "cufe": self.cufe,
            "date_issue": self.date_issue,
            "sale": self.sale,
            "total_discount": self.total_discount,
            "subtotal": self.subtotal,
            "total_tax": self.total_tax,
            "total": self.total,
            "ambient_id": self.ambient_id,
            "acu_recibo": 0,
            "rec_bienes": 0,
            "aceptacion": 0,
            "rechazo": 0,
        })
    }
}

fn path<'a, 'input>(node: Node<'a, 'input>, steps: &[&str]) -> Option<Node<'a, 'input>> {
    steps.iter().try_fold(node, |current, step| {
        current
            .children()
            .find(|child| child.tag_name().name() == *step)
    })
}

fn first<'a>(document: &'a Document, name: &str) -> Option<&'a str> {
    document
        .descendants()
        .find(|node| node.tag_name().name() == name)
        .and_then(|node| node.text())
}

fn amount(document: &Document, name: &str) -> f64 {
    first(document, name)
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or_default()
}

#[must_use]
pub fn embedded_invoice(xml: &str) -> Option<String> {
    let document = Document::parse(xml).ok()?;
    match document.root_element().tag_name().name() {
        "Invoice" => Some(xml.to_owned()),
        "AttachedDocument" => document
            .descendants()
            .filter(|node| node.tag_name().name() == "Description")
            .filter_map(|node| node.text())
            .find(|content| {
                Document::parse(content)
                    .is_ok_and(|inner| inner.root_element().tag_name().name() == "Invoice")
            })
            .map(str::to_owned),
        _ => None,
    }
}

#[must_use]
pub fn purchase(invoice: &str) -> Option<Purchase> {
    let document = Document::parse(invoice).ok()?;
    let root = document.root_element();
    let party = |role: &str, field: &str| {
        path(root, &[role, "Party", "PartyTaxScheme", field])
            .and_then(|node| node.text())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let identification_number = party("AccountingSupplierParty", "CompanyID");
    let customer_name = Some(party("AccountingCustomerParty", "RegistrationName"))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            path(
                root,
                &["AccountingCustomerParty", "Party", "PartyName", "Name"],
            )
            .and_then(|node| node.text())
            .map(str::to_owned)
        })
        .unwrap_or_default();
    let code = first(&document, "InvoiceTypeCode")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let sale = amount(&document, "TaxInclusiveAmount");
    let subtotal = amount(&document, "LineExtensionAmount");
    Some(Purchase {
        dv: nit_check_digit(&identification_number)
            .map(|digit| digit.to_string())
            .unwrap_or_default(),
        name_seller: first(&document, "RegistrationName")
            .unwrap_or_default()
            .trim()
            .to_owned(),
        type_document_id: dian::catalog::type_documents()
            .iter()
            .find(|kind| kind.code == code)
            .map_or(1, |kind| kind.id),
        customer: party("AccountingCustomerParty", "CompanyID"),
        customer_name,
        prefix: first(&document, "Prefix")
            .unwrap_or_default()
            .trim()
            .to_owned(),
        number: path(root, &["ID"])
            .and_then(|node| node.text())
            .unwrap_or_default()
            .trim()
            .to_owned(),
        cufe: first(&document, "UUID")
            .unwrap_or_default()
            .trim()
            .to_owned(),
        date_issue: format!(
            "{} {}",
            first(&document, "IssueDate").unwrap_or_default().trim(),
            first(&document, "IssueTime")
                .unwrap_or_default()
                .trim()
                .replace("-05:00", "")
        ),
        sale,
        total_discount: amount(&document, "AllowanceTotalAmount"),
        subtotal,
        total_tax: sale - subtotal,
        total: amount(&document, "PayableAmount"),
        ambient_id: first(&document, "ProfileExecutionID")
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(2),
        identification_number,
    })
}

async fn existing(database: &MySqlPool, purchase: &Purchase) -> Result<Option<Value>, sqlx::Error> {
    Ok(sqlx::query("SELECT * FROM received_documents WHERE customer = ? AND identification_number = ? AND prefix <=> ? AND number = ? LIMIT 1")
        .bind(&purchase.customer)
        .bind(&purchase.identification_number)
        .bind(&purchase.prefix)
        .bind(&purchase.number)
        .fetch_optional(database)
        .await?
        .map(|row| records::json(&row)))
}

async fn save(
    platform: &Platform,
    purchase: &Purchase,
    xml_file: Option<&str>,
    pdf: &str,
) -> Result<Value, Failure> {
    let now = colombian_time::now();
    let file = xml_file.unwrap_or(UNATTACHED);
    let id = sqlx::query(
        "INSERT INTO received_documents (identification_number, dv, name_seller, state_document_id, type_document_id, customer, customer_name, prefix, \
         number, xml, cufe, date_issue, sale, subtotal, total, total_discount, total_tax, ambient_id, pdf, acu_recibo, rec_bienes, aceptacion, rechazo, \
         created_at, updated_at) VALUES (?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, 0, 0, ?, ?)",
    )
    .bind(&purchase.identification_number)
    .bind(&purchase.dv)
    .bind(&purchase.name_seller)
    .bind(purchase.type_document_id)
    .bind(&purchase.customer)
    .bind(&purchase.customer_name)
    .bind(&purchase.prefix)
    .bind(&purchase.number)
    .bind(file)
    .bind(&purchase.cufe)
    .bind(&purchase.date_issue)
    .bind(purchase.sale)
    .bind(purchase.subtotal)
    .bind(purchase.total)
    .bind(purchase.total_discount)
    .bind(purchase.total_tax)
    .bind(purchase.ambient_id)
    .bind(pdf)
    .bind(now)
    .bind(now)
    .execute(&platform.database)
    .await?
    .last_insert_id();
    let row = sqlx::query("SELECT * FROM received_documents WHERE id = ?")
        .bind(id)
        .fetch_one(&platform.database)
        .await?;
    Ok(records::json(&row))
}

pub async fn remember(
    platform: &Platform,
    purchase: &Purchase,
    xml_file: Option<&str>,
) -> Result<(), Failure> {
    if existing(&platform.database, purchase).await?.is_none() {
        save(platform, purchase, xml_file, UNATTACHED).await?;
    }
    Ok(())
}

enum Loaded {
    Refused(Value),
    Found {
        purchase: Box<Purchase>,
        invoice: String,
    },
}

async fn fetch(
    platform: &Platform,
    tenant: &Tenant,
    cufe: &str,
) -> Result<Result<Loaded, Response>, Failure> {
    let (answer, _) =
        match inquiries::xml_by_key(platform, tenant, cufe, &json!({"is_event": true})).await? {
            Ok(found) => found,
            Err(refusal) => return Ok(Err(refusal)),
        };
    let encoded = GetXmlByDocumentKey::response(&answer)
        .ok()
        .filter(|response| response.code.as_deref() == Some("100"))
        .and_then(|response| response.xml_bytes_base64);
    let Some(encoded) = encoded else {
        let message = crate::dian_gateway::envelope_json(&answer)["Envelope"]["Body"]["GetXmlByDocumentKeyResponse"]["GetXmlByDocumentKeyResult"]["Message"].clone();
        return Ok(Ok(Loaded::Refused(
            json!({"success": false, "message": message}),
        )));
    };
    let decoded =
        String::from_utf8_lossy(&STANDARD.decode(encoded.trim()).unwrap_or_default()).into_owned();
    let Some((purchase, invoice)) = embedded_invoice(&decoded)
        .and_then(|invoice| purchase(&invoice).map(|purchase| (purchase, invoice)))
    else {
        return Ok(Ok(Loaded::Refused(
            json!({"success": false, "message": "El CUFE ingresado no corresponde al XML de un documento Invoice."}),
        )));
    };
    if purchase.customer != tenant.company.identification_number {
        let message = format!(
            "El adquiriente del documento no corresponde a la empresa con nit: {}",
            tenant.company.identification_number
        );
        return Ok(Ok(Loaded::Refused(
            json!({"success": false, "message": message, "data": purchase.json()}),
        )));
    }
    Ok(Ok(Loaded::Found {
        purchase: Box::new(purchase),
        invoice,
    }))
}

async fn keep_file(
    platform: &Platform,
    tenant: &Tenant,
    purchase: &Purchase,
    invoice: &str,
) -> Result<String, Failure> {
    let name = format!(
        "received-{}.xml",
        purchase
            .cufe
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    );
    let public = Location::public(&tenant.company.identification_number, &name);
    let location = Failure::invariant(public, "safe received file name")?;
    platform
        .storage
        .write(&location, invoice.as_bytes())
        .await?;
    Ok(name)
}

async fn load_by_cufe(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let Some(cufe) = data.get("cufe").and_then(text) else {
        return Ok(
            Json(json!({"success": false, "message": "El campo cufe es requerido."}))
                .into_response(),
        );
    };
    if !tenant.company.state {
        return Ok(
            Json(json!({"success": false, "message": crate::plans::COMPANY_INACTIVE}))
                .into_response(),
        );
    }
    let (purchase, invoice) = match fetch(&platform, &tenant, &cufe).await? {
        Err(refusal) => return Ok(refusal),
        Ok(Loaded::Refused(reply)) => return Ok(Json(reply).into_response()),
        Ok(Loaded::Found { purchase, invoice }) => (purchase, invoice),
    };
    if let Some(stored) = existing(&platform.database, &purchase).await? {
        return Ok(Json(json!({"success": true, "message": "El documento ya existe en la base de datos.", "data": stored, "already_exists": true})).into_response());
    }
    if data.get("save") == Some(&Value::Bool(true)) {
        let file = keep_file(&platform, &tenant, &purchase, &invoice).await?;
        let stored = save(&platform, &purchase, Some(&file), UNATTACHED).await?;
        return Ok(Json(json!({"success": true, "message": "El documento fue cargado y guardado satisfactoriamente.", "data": stored, "saved": true})).into_response());
    }
    Ok(Json(json!({"success": true, "message": "Datos del documento obtenidos satisfactoriamente.", "data": purchase.json(), "saved": false})).into_response())
}

async fn seller_reception(
    State(platform): State<Platform>,
    _: Tenant,
    Body(data): Body,
) -> Result<Json<Value>, Failure> {
    let company = data
        .get("company_idnumber")
        .and_then(text)
        .unwrap_or_default();
    let decoded = data
        .get("xml_document")
        .and_then(Value::as_str)
        .and_then(|encoded| STANDARD.decode(encoded).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let refusal = |message: &str| Ok(Json(json!({"success": false, "message": message})));
    let Some(xml) = decoded.filter(|xml| Document::parse(xml).is_ok()) else {
        return refusal("El archivo no se pudo cargar, revise los problemas asociados");
    };
    if !xml.contains("<AttachedDocument") {
        return refusal("El archivo  no es un AttachedDocument XML");
    }
    if !xml.contains("<ApplicationResponse") {
        return refusal(
            "El archivo no se encontro el ApplicationResponse dentro del AttachedDocument XML",
        );
    }
    let Some(purchase) = embedded_invoice(&xml).as_deref().and_then(purchase) else {
        return refusal(
            "el archivo no corresponde al AttachedDocument XML de un documento Invoice",
        );
    };
    if purchase.customer != company {
        return refusal(&format!(
            "El archivo  no corresponde un AttachedDocument XML del adquiriente {company}"
        ));
    }
    if existing(&platform.database, &purchase).await?.is_some() {
        return refusal("El archivo  ya existe en la base de datos...");
    }
    Ok(Json(
        json!({"success": true, "message": "El archivo fue cargado satisfactoriamente...", "data": purchase.json()}),
    ))
}

pub async fn receive_upload(
    platform: &Platform,
    nit: &str,
    file_name: &str,
    bytes: &[u8],
) -> Result<String, Failure> {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let Some(location) = Location::received(nit, name) else {
        return Ok(format!(
            "El archivo {name} no se pudo cargar, revise los problemas asociados"
        ));
    };
    if name.contains(".pdf") {
        let known: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM received_documents WHERE customer = ? AND pdf = ?",
        )
        .bind(nit)
        .bind(name)
        .fetch_one(&platform.database)
        .await?;
        if known == 0 {
            return Ok(format!(
                "El archivo {name} no corresponde a ningun registro de la base de datos"
            ));
        }
        platform.storage.write(&location, bytes).await?;
        return Ok(format!("El archivo {name} fue cargado exitosamente"));
    }
    let xml = String::from_utf8_lossy(bytes);
    let problem = if Document::parse(&xml).is_err() {
        Some("no se pudo cargar, revise los problemas asociados".to_owned())
    } else if !xml.contains("<AttachedDocument") {
        Some("no es un AttachedDocument XML".to_owned())
    } else if !xml.contains("<ApplicationResponse") {
        Some("no se encontro el ApplicationResponse dentro del AttachedDocument XML".to_owned())
    } else {
        None
    };
    let found = embedded_invoice(&xml).as_deref().and_then(purchase);
    let outcome = match (problem, found) {
        (Some(problem), _) => Err(problem),
        (None, None) => {
            Err("no corresponde al AttachedDocument XML de un documento Invoice".to_owned())
        }
        (None, Some(purchase)) if purchase.customer != nit => Err(format!(
            "no corresponde un AttachedDocument XML del adquiriente {nit}"
        )),
        (None, Some(purchase)) => Ok(purchase),
    };
    let purchase = match outcome {
        Ok(purchase) => purchase,
        Err(problem) => return Ok(format!("El archivo {name} {problem}")),
    };
    if existing(&platform.database, &purchase).await?.is_some() {
        return Ok(format!(
            "El archivo {name} ya existe en la base de datos..."
        ));
    }
    platform.storage.write(&location, bytes).await?;
    save(
        platform,
        &purchase,
        Some(name),
        &name.replace(".xml", ".pdf"),
    )
    .await?;
    Ok(format!(
        "El archivo {name} fue cargado satisfactoriamente..."
    ))
}

fn cell_text(cell: Node, shared: &[String]) -> String {
    let value: String = cell
        .descendants()
        .filter(|node| node.tag_name().name() == "t" || node.tag_name().name() == "v")
        .filter_map(|node| node.text())
        .collect();
    match cell.attribute("t") {
        Some("s") => value
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared.get(index))
            .cloned()
            .unwrap_or_default(),
        _ => value,
    }
}

fn column(reference: &str) -> usize {
    reference
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .fold(0, |total, letter| {
            total * 26 + (letter.to_ascii_uppercase() as usize - 'A' as usize + 1)
        })
        - 1
}

fn entry(archive: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> Option<String> {
    let file = archive.by_name(name).ok()?;
    let mut content = String::new();
    file.take(MAX_REPORT_ENTRY)
        .read_to_string(&mut content)
        .ok()?;
    Some(content)
}

#[must_use]
pub fn report_codes(workbook: Vec<u8>, nit: &str) -> Option<Vec<String>> {
    let mut archive = ZipArchive::new(Cursor::new(workbook)).ok()?;
    let shared_xml = entry(&mut archive, "xl/sharedStrings.xml").unwrap_or_default();
    let shared: Vec<String> = Document::parse(&shared_xml).map_or_else(
        |_| Vec::new(),
        |document| {
            document
                .root_element()
                .children()
                .filter(|node| node.tag_name().name() == "si")
                .map(|item| {
                    item.descendants()
                        .filter(|node| node.tag_name().name() == "t")
                        .filter_map(|node| node.text())
                        .collect()
                })
                .collect()
        },
    );
    let sheet = entry(&mut archive, "xl/worksheets/sheet1.xml")?;
    let document = Document::parse(&sheet).ok()?;
    let rows: Vec<HashMap<usize, String>> = document
        .descendants()
        .filter(|node| node.tag_name().name() == "row")
        .map(|row| {
            row.children()
                .filter(|cell| cell.tag_name().name() == "c")
                .map(|cell| {
                    (
                        column(cell.attribute("r").unwrap_or("A1")),
                        cell_text(cell, &shared),
                    )
                })
                .collect()
        })
        .collect();
    let (header, data) = rows.split_first()?;
    let find = |label: &str| {
        header
            .iter()
            .find(|(_, name)| name.trim().eq_ignore_ascii_case(label))
            .map(|(index, _)| *index)
    };
    let code = find("CUFE/CUDE")?;
    let receiver = find("NIT Receptor");
    Some(
        data.iter()
            .filter(|row| {
                receiver
                    .is_none_or(|index| row.get(&index).is_some_and(|value| value.trim() == nit))
            })
            .filter_map(|row| row.get(&code).map(|value| value.trim().to_owned()))
            .filter(|value| !value.is_empty())
            .collect(),
    )
}

async fn extract(
    State(platform): State<Platform>,
    tenant: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let mut codes: Vec<String> = data
        .get("cufes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(text)
        .collect();
    if let Some(report) = data.get("report").and_then(Value::as_str) {
        let decoded = STANDARD.decode(report).map_err(|_| {
            Errors::single(
                "report",
                "El campo report debe ser un archivo Excel en base64.",
            )
        })?;
        let found = report_codes(decoded, &tenant.company.identification_number)
            .ok_or_else(|| Errors::single("report", "El reporte no tiene la columna CUFE/CUDE."))?;
        codes.extend(found);
    }
    codes.sort();
    codes.dedup();
    if codes.is_empty() {
        return Err(Errors::single(
            "cufes",
            "Debe enviar al menos un CUFE o el reporte de documentos recibidos de la DIAN.",
        )
        .into());
    }
    if codes.len() > EXTRACTION_LIMIT {
        return Err(Errors::single(
            "cufes",
            format!("Puede extraer como máximo {EXTRACTION_LIMIT} documentos por solicitud."),
        )
        .into());
    }
    let mut results = Vec::with_capacity(codes.len());
    for cufe in codes {
        let outcome = match fetch(&platform, &tenant, &cufe).await? {
            Err(refusal) => return Ok(refusal),
            Ok(Loaded::Refused(reply)) => {
                json!({"cufe": cufe, "status": "failed", "message": reply["message"]})
            }
            Ok(Loaded::Found { purchase, invoice }) => {
                if let Some(stored) = existing(&platform.database, &purchase).await? {
                    json!({"cufe": cufe, "status": "existing", "data": stored})
                } else {
                    let file = keep_file(&platform, &tenant, &purchase, &invoice).await?;
                    json!({"cufe": cufe, "status": "saved", "data": save(&platform, &purchase, Some(&file), UNATTACHED).await?})
                }
            }
        };
        results.push(outcome);
    }
    let saved = results
        .iter()
        .filter(|result| result["status"] == "saved")
        .count();
    Ok(Json(json!({"success": true, "message": format!("Extracción finalizada: {saved} documento(s) nuevo(s)."), "documents": results})).into_response())
}

async fn list(
    State(platform): State<Platform>,
    tenant: Tenant,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Failure> {
    let after = query
        .get("after")
        .and_then(|after| after.parse::<u64>().ok())
        .unwrap_or_default();
    let limit = query
        .get("limit")
        .and_then(|limit| limit.parse::<u32>().ok())
        .unwrap_or(LISTING_LIMIT)
        .clamp(1, LISTING_LIMIT);
    let rows: Vec<Value> = sqlx::query("SELECT * FROM received_documents WHERE customer = ? AND id > ? AND deleted_at IS NULL ORDER BY id LIMIT ?")
        .bind(&tenant.company.identification_number)
        .bind(after)
        .bind(limit)
        .fetch_all(&platform.database)
        .await?
        .iter()
        .map(records::json)
        .collect();
    let next = (rows.len() == usize::try_from(limit).unwrap_or_default())
        .then(|| rows.last().map(|row| row["id"].clone()))
        .flatten();
    Ok(Json(json!({"success": true, "data": rows, "next": next})))
}
