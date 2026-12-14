use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian::unique_code::{Stamp, stamp};
use dian_signature::{Credentials, EnvelopedSignature, sign_document};
use dian_transmission::{GetStatus, GetStatusZip, Operation, SendBillSync, SendTestSetAsync};
use serde_json::{Value, json};

use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::dian_gateway::envelope_json;
use crate::documents::{self, UNAVAILABLE, text};
use crate::validation::{self, Lookup, Rules};

#[cfg(test)]
mod tests;

const SIGN_RULES: &str = "
documentbase64 required|string
certificate required|string
password required|string
softwareid required|string
technicalKey required_if:tipodoc,=,INVOICE|string
pin required|integer
documentnumber required|integer
tipodoc required|string
";

const SEND_RULES: &str = "
identificationnumber required|numeric|digits_between:1,15
testSetID required_if:ambiente,=,HABILITACION|string
ambiente required|string
";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/signdocument", post(sign))
        .route("/ubl2.1/senddocument", post(send))
        .route("/ubl2.1/statusdocument", post(document_status))
        .route("/ubl2.1/statuszip", post(zip_status))
}

fn field(data: &Value, name: &str) -> String {
    data.get(name).and_then(text).unwrap_or_default()
}

fn unreadable(message: &str, errors: &Value) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"message": message, "errors": errors})),
    )
        .into_response()
}

fn decoded(encoded: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(encoded)
        .ok()
        .filter(|bytes| !bytes.is_empty())
}

fn credentials(data: &Value) -> Result<Credentials, Response> {
    let invalid = || {
        unreadable(
            "The given data of the certificate was invalid.",
            &json!({"errors": "The base64 encoding is not valid."}),
        )
    };
    let certificate = decoded(&field(data, "certificate")).ok_or_else(invalid)?;
    Credentials::from_pkcs12(&certificate, &field(data, "password")).map_err(|error| {
        let detail = error.to_string();
        unreadable(
            "The certificate could not be read.",
            &json!({"certificate": detail, "password": detail}),
        )
    })
}

struct Signed {
    xml: String,
    code: String,
    code_key: &'static str,
}

fn signed(data: &Value, credentials: &Credentials) -> Result<Result<Signed, Response>, Failure> {
    let Some(document) = decoded(&field(data, "documentbase64")) else {
        return Ok(Err(unreadable(
            "The given data of the document was invalid.",
            &json!({"errors": "The base64 encoding is not valid."}),
        )));
    };
    let kind = field(data, "tipodoc");
    let code_key = match kind.as_str() {
        "INVOICE" => "cufe",
        "NC" | "ND" => "cude",
        other => return Ok(Err(Json(json!({"message": format!("El tipo de documento {other} no es soportado por esta peticion"), "success": "false"})).into_response())),
    };
    let technical_key = (kind == "INVOICE").then(|| field(data, "technicalKey"));
    let (software_id, software_pin) = (field(data, "softwareid"), field(data, "pin"));
    let unsigned = String::from_utf8_lossy(&document).into_owned();
    let stamp_input = Stamp {
        software_id: &software_id,
        software_pin: &software_pin,
        technical_key: technical_key.as_deref(),
    };
    let stamped = stamp(&unsigned, &stamp_input).map_err(Failure::rejected)?;
    let signing_time = colombian_time::now()
        .format("%Y-%m-%dT%H:%M:%S%.3f-05:00")
        .to_string();
    let signature = EnvelopedSignature {
        credentials,
        extension_content_position: documents::signature_slot(&stamped.xml),
        signing_time: &signing_time,
        claimed_role: "supplier",
    };
    let xml = sign_document(&stamped.xml, &signature).map_err(Failure::rejected)?;
    Ok(Ok(Signed {
        xml,
        code: stamped.code,
        code_key,
    }))
}

async fn sign(State(platform): State<Platform>, Body(data): Body) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse(SIGN_RULES, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let credentials = match credentials(&data) {
        Ok(credentials) => credentials,
        Err(refusal) => return Ok(refusal),
    };
    let signed = match signed(&data, &credentials)? {
        Ok(signed) => signed,
        Err(refusal) => return Ok(refusal),
    };
    let mut reply = json!({
        "message": format!("El documento Nro {} firmado con éxito", field(&data, "documentnumber")),
        "invoicexml": STANDARD.encode(&signed.xml),
    });
    reply[signed.code_key] = json!(signed.code);
    Ok(Json(reply).into_response())
}

async fn send(State(platform): State<Platform>, Body(data): Body) -> Result<Response, Failure> {
    validation::validate(
        &data,
        &Rules::parse(&format!("{SIGN_RULES}{SEND_RULES}"), &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let credentials = match credentials(&data) {
        Ok(credentials) => credentials,
        Err(refusal) => return Ok(refusal),
    };
    let signed = match signed(&data, &credentials)? {
        Ok(signed) => signed,
        Err(refusal) => return Ok(refusal),
    };
    let ambiente = field(&data, "ambiente");
    let number = field(&data, "documentnumber");
    let prefix = match field(&data, "tipodoc").as_str() {
        "INVOICE" => "fv",
        "NC" => "nc",
        _ => "nd",
    };
    let name = documents::dian_name(
        prefix,
        &field(&data, "identificationnumber"),
        number.parse().unwrap_or_default(),
    );
    let package = dian_transmission::package(&format!("{name}.xml"), &signed.xml)
        .map_err(Failure::internal)?;
    let file_name = format!("{number}.xml");
    let (_, answer) = match ambiente.as_str() {
        "HABILITACION" => {
            let test_set_id = field(&data, "testSetID");
            documents::exchange(&platform, &SendTestSetAsync { file_name: &file_name, content_file: &package, test_set_id: &test_set_id }, &credentials, 2).await?
        }
        "PRODUCCION" => documents::exchange(&platform, &SendBillSync { file_name: &file_name, content_file: &package }, &credentials, 1).await?,
        other => return Ok(Json(json!({"message": format!("El ambiente de trabajo {other} no es valido para esta peticion"), "success": "false"})).into_response()),
    };
    let Ok(answer) = answer else {
        return Ok(Json(json!({"success": false, "message": UNAVAILABLE})).into_response());
    };
    let sent = signed.code_key == "cufe" || ambiente == "PRODUCCION";
    let mut reply = json!({
        "message": format!("El documento Nro {number} firmado{} con éxito", if sent { " y enviado" } else { "" }),
        "ResponseDian": envelope_json(&answer),
        "invoicexml": STANDARD.encode(&signed.xml),
    });
    reply[signed.code_key] = json!(signed.code);
    Ok(Json(reply).into_response())
}

async fn status<O: Operation>(
    platform: &Platform,
    data: &Value,
    key: &str,
    operation: &O,
) -> Result<Response, Failure> {
    let rules = format!(
        "certificate required|string\npassword required|string\n{key} required|string\nambiente required|string"
    );
    validation::validate(
        data,
        &Rules::parse(&rules, &[]),
        &Lookup {
            database: &platform.database,
        },
    )
    .await?;
    let credentials = match credentials(data) {
        Ok(credentials) => credentials,
        Err(refusal) => return Ok(refusal),
    };
    let environment = if field(data, "ambiente") == "HABILITACION" {
        2
    } else {
        1
    };
    let (_, answer) = documents::exchange(platform, operation, &credentials, environment).await?;
    let Ok(answer) = answer else {
        return Ok(Json(json!({"success": false, "message": UNAVAILABLE})).into_response());
    };
    Ok(Json(
        json!({"message": "Consulta generada con éxito", "ResponseDian": envelope_json(&answer)}),
    )
    .into_response())
}

async fn document_status(
    State(platform): State<Platform>,
    Body(data): Body,
) -> Result<Response, Failure> {
    let cufe = field(&data, "cufe");
    status(&platform, &data, "cufe", &GetStatus { track_id: &cufe }).await
}

async fn zip_status(
    State(platform): State<Platform>,
    Body(data): Body,
) -> Result<Response, Failure> {
    let key = field(&data, "zipkey");
    status(&platform, &data, "zipkey", &GetStatusZip { track_id: &key }).await
}
