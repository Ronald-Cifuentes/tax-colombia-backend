use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use dian::catalog;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::administration::Administrator;
use crate::api::{Platform, Upload};
use crate::validation::nit_check_digit;

#[cfg(test)]
mod tests;

const TEXT_LIMIT: u64 = 4 * 1024 * 1024;
const CONVERSION: Duration = Duration::from_secs(30);
const UNCONFIGURED: &str =
    "Poppler (pdftotext) no está configurado. Añade la ruta en .env como PDFTOTEXT_PATH=";
const UNREADABLE: &str =
    "No se pudo extraer el texto del PDF. Verifique que el RUT no sea un documento escaneado.";

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("RUT patterns are valid")
}

static NIT_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)5\.\s*N[úu]mero de Identificaci[óo]n Tributaria"));
static DV_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"6\.\s*DV"));
static SECTIONAL_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)12\.\s*Direcci[óo]n seccional"));
static IDENTIFICATION_STOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"IDENTIFICACI[ÓO]N"));
static DIGIT: LazyLock<Regex> = LazyLock::new(|| pattern(r"\d"));
static TAXPAYER_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)24\.\s*Tipo de contribuyente"));
static DOCUMENT_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)25\.\s*Tipo de documento"));
static NUMBER_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)26\.\s*N[úu]mero de Identificaci[óo]n"));
static EXPEDITION_STOP: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)Lugar de expedici[óo]n|28\.\s*Pa[íi]s"));
static ORGANIZATION_VALUE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(\S.*?)\s+(\d)\s*$"));
static DOCUMENT_VALUE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(\S.*?)\s+((?:\d\s*){1,2})\s*$"));
static BUSINESS_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)35\.\s*Raz[óo]n social"));
static TRADE_NAME_STOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)36\.\s*Nombre comercial"));
static SURNAME_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)31\.\s*Primer apellido"));
static SECOND_SURNAME_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)32\.\s*Segundo apellido"));
static FIRST_NAME_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)33\.\s*Primer nombre"));
static OTHER_NAMES_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)34\.\s*Otros nombres"));
static LOCATION_SECTION: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*UBICACI[ÓO]N\s*$"));
static DEPARTMENT_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)39\.\s*Departamento"));
static CITY_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)40\.\s*Ciudad"));
static ADDRESS_STOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)41\.\s*Direcci[óo]n"));
static PLACE_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^\s*(\S.*?)\s+((?:\d\s?){3})\s*(\S.*?)\s{2,}(\d\s?\d)\s+(\S.*?)\s{2,}(\d\s?\d\s?\d)\s*$",
    )
});
static ADDRESS_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)41\.\s*Direcci[óo]n principal"));
static MAIL_STOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)42\.\s*Correo"));
static MAIL_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)42\.\s*Correo electr[óo]nico"));
static MAIL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[a-zA-Z0-9._%+\-]+@[a-zA-Z0-9.\-]+\.[A-Za-z]{2,}"));
static PHONE_LABEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)44\.\s*Tel[ée]fono\s*1"));
static SECOND_PHONE_LABEL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)45\.\s*Tel[ée]fono\s*2"));
static PHONE_VALUE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)44\.\s*Tel[ée]fono\s*1(.*)$"));
static LIABILITIES_SECTION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)Responsabilidades,\s*Calidades\s*y\s*Atributos([\s\S]{0,2500}?)(?:Usuarios aduaneros|IMPORTANTE:)",
    )
});
static LIABILITY_CODE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?m)(?:^|\s{2,})(\d{2})\s?-\s?\p{L}"));
static REGISTRATION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)77\.\s*No\.?\s*Matr[íi]cula\s+mercantil[^\S\r\n]+((?:\d[^\S\r\n]?){4,30})")
});
static LOOSE_REGISTRATION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)Matr[íi]cula\s+mercantil[^\S\r\n:]*:?[^\S\r\n]*((?:\d[^\S\r\n]?){6,30})")
});

fn find_line(lines: &[&str], expression: &Regex, from: usize) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, line)| expression.is_match(line))
        .map(|(index, _)| index)
}

fn next_value<'a>(
    lines: &[&'a str],
    label: usize,
    lookahead: usize,
    stop: &Regex,
    required: Option<&Regex>,
) -> Option<&'a str> {
    for line in lines.iter().skip(label + 1).take(lookahead) {
        if stop.is_match(line) {
            return None;
        }
        if !line.trim().is_empty() && required.is_none_or(|required| required.is_match(line)) {
            return Some(line);
        }
    }
    None
}

fn column(line: &str, expression: &Regex) -> Option<i64> {
    expression
        .find(line)
        .and_then(|found| i64::try_from(line[..found.start()].chars().count()).ok())
}

fn slice(line: &str, start: i64, end: Option<i64>) -> String {
    let start = start.max(0);
    let skipped = line
        .chars()
        .skip(usize::try_from(start).unwrap_or_default());
    match end {
        Some(end) if end <= start => String::new(),
        Some(end) => skipped
            .take(usize::try_from(end - start).unwrap_or_default())
            .collect(),
        None => skipped.collect(),
    }
}

fn collapse(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn digits(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

fn check_digit(nit: &str) -> Option<String> {
    nit_check_digit(nit).map(|digit| digit.to_string())
}

fn code_id(rows: impl IntoIterator<Item = (u32, &'static str)>, code: &str) -> Option<u32> {
    rows.into_iter()
        .find(|(_, candidate)| candidate.trim() == code)
        .map(|(id, _)| id)
}

const UNACCENTED: [(char, char); 16] = [
    ('á', 'a'),
    ('à', 'a'),
    ('ä', 'a'),
    ('é', 'e'),
    ('è', 'e'),
    ('ë', 'e'),
    ('í', 'i'),
    ('ì', 'i'),
    ('ï', 'i'),
    ('ó', 'o'),
    ('ò', 'o'),
    ('ö', 'o'),
    ('ú', 'u'),
    ('ù', 'u'),
    ('ü', 'u'),
    ('ñ', 'n'),
];

fn folded(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .map(|character| {
            UNACCENTED
                .iter()
                .find(|(accented, _)| *accented == character)
                .map_or(character, |(_, plain)| *plain)
        })
        .collect()
}

fn identification(lines: &[&str], fields: &mut Map<String, Value>) {
    let Some(label) = find_line(lines, &NIT_LABEL, 0) else {
        return;
    };
    let dv_column = column(lines[label], &DV_LABEL);
    let sectional = column(lines[label], &SECTIONAL_LABEL);
    let Some(value) = next_value(lines, label, 4, &IDENTIFICATION_STOP, Some(&DIGIT)) else {
        return;
    };
    let mut nit = String::new();
    let mut dv = None;
    if let Some(dv_column) = dv_column {
        nit = digits(&slice(value, 0, Some(dv_column - 1)));
        let part = slice(
            value,
            dv_column - 2,
            Some(sectional.unwrap_or(dv_column + 12) + 2),
        );
        dv = part.chars().find(char::is_ascii_digit).map(String::from);
    }
    let line_digits = digits(&slice(value, 0, sectional));
    let consistent = !nit.is_empty() && dv.is_some() && check_digit(&nit) == dv;
    if !consistent && line_digits.len() >= 8 {
        let (candidate, digit) = line_digits.split_at(line_digits.len() - 1);
        if check_digit(candidate).as_deref() == Some(digit) {
            candidate.clone_into(&mut nit);
            dv = Some(digit.to_owned());
        }
    }
    if !nit.is_empty() {
        fields.insert("nit".to_owned(), json!(nit));
        fields.extend(dv.map(|dv| ("dv".to_owned(), json!(dv))));
    }
}

fn taxpayer(lines: &[&str], fields: &mut Map<String, Value>) {
    let mut organization = None;
    let mut document = None;
    if let Some(label) = find_line(lines, &TAXPAYER_LABEL, 0) {
        let document_column = column(lines[label], &DOCUMENT_LABEL);
        let number_column = column(lines[label], &NUMBER_LABEL);
        if let Some(value) = next_value(lines, label, 3, &EXPEDITION_STOP, None) {
            let part = slice(value, 0, document_column);
            if let Some(found) = ORGANIZATION_VALUE.captures(part.trim_end()) {
                let code: u32 = found[2].parse().unwrap_or_default();
                fields.insert("organization_text".to_owned(), json!(collapse(&found[1])));
                fields.insert("organization_code".to_owned(), json!(code));
                let kinds = catalog::type_organizations()
                    .iter()
                    .map(|row| (row.id, row.code));
                fields.extend(
                    code_id(kinds, &code.to_string())
                        .map(|id| ("type_organization_id".to_owned(), json!(id))),
                );
                organization = Some(code);
            }
            if let Some(document_column) = document_column {
                let part = slice(
                    value,
                    document_column - 2,
                    number_column.map(|number| number - 2),
                );
                document = DOCUMENT_VALUE
                    .captures(part.trim_end())
                    .map(|found| digits(&found[2]));
            }
        }
    }
    match organization {
        Some(1) => document = Some("31".to_owned()),
        Some(2) if document.is_none() => document = Some("13".to_owned()),
        _ => {}
    }
    if let Some(document) = document {
        let kinds = catalog::type_document_identifications()
            .iter()
            .map(|row| (row.id, row.code));
        fields.extend(
            code_id(kinds, &document)
                .map(|id| ("type_document_identification_id".to_owned(), json!(id))),
        );
    }
    let business = find_line(lines, &BUSINESS_LABEL, 0)
        .and_then(|label| next_value(lines, label, 4, &TRADE_NAME_STOP, None))
        .map(collapse)
        .filter(|name| !name.is_empty());
    let name = business
        .or_else(|| person_name(lines))
        .filter(|name| !name.is_empty());
    fields.extend(name.map(|name| ("business_name".to_owned(), json!(name))));
}

fn person_name(lines: &[&str]) -> Option<String> {
    let label = find_line(lines, &SURNAME_LABEL, 0)?;
    let second_surname = column(lines[label], &SECOND_SURNAME_LABEL);
    let first_name = column(lines[label], &FIRST_NAME_LABEL);
    let other_names = column(lines[label], &OTHER_NAMES_LABEL);
    let value = next_value(lines, label, 4, &BUSINESS_LABEL, None)?;
    let shifted = |column: Option<i64>| column.unwrap_or_default() - 2;
    let surname = collapse(&slice(value, 0, second_surname));
    let second = collapse(&slice(
        value,
        shifted(second_surname),
        first_name.map(|column| column - 2),
    ));
    let first = collapse(&slice(
        value,
        shifted(first_name),
        other_names.map(|column| column - 2),
    ));
    let others = collapse(&slice(value, shifted(other_names), None));
    Some(collapse(&format!("{first} {others} {surname} {second}")))
}

fn place(value: &str, fields: &mut Map<String, Value>) {
    let Some(found) = PLACE_VALUE.captures(value.trim_end()) else {
        return;
    };
    let department_name = collapse(&found[3]);
    let department_code = format!("{:0>2}", digits(&found[4]));
    let municipality_name = collapse(&found[5]);
    let municipality_code = format!("{department_code}{:0>3}", digits(&found[6]));
    fields.insert("department_code".to_owned(), json!(department_code));
    fields.insert("department_text".to_owned(), json!(department_name));
    fields.insert("municipality_code".to_owned(), json!(municipality_code));
    fields.insert("municipality_text".to_owned(), json!(municipality_name));
    let departments = catalog::departments();
    let department = departments
        .iter()
        .find(|department| format!("{:0>2}", department.code) == department_code)
        .or_else(|| {
            departments
                .iter()
                .find(|department| folded(department.name) == folded(&department_name))
        });
    let Some(department) = department else {
        return;
    };
    fields.insert("department_id".to_owned(), json!(department.id));
    let local = || {
        catalog::municipalities()
            .iter()
            .filter(|municipality| municipality.department_id == department.id)
    };
    let unpadded = municipality_code.trim_start_matches('0');
    let municipality = local()
        .find(|municipality| {
            let code = municipality.code;
            format!("{code:0>5}") == municipality_code
                || code == municipality_code
                || code == unpadded
                || code == &municipality_code[2..]
        })
        .or_else(|| {
            local().find(|municipality| folded(municipality.name) == folded(&municipality_name))
        });
    fields.extend(
        municipality.map(|municipality| ("municipality_id".to_owned(), json!(municipality.id))),
    );
}

fn location(lines: &[&str], text: &str, fields: &mut Map<String, Value>) {
    let section = find_line(lines, &LOCATION_SECTION, 0).unwrap_or_default();
    let department = find_line(lines, &DEPARTMENT_LABEL, section)
        .filter(|label| CITY_LABEL.is_match(lines[*label]));
    if let Some(value) =
        department.and_then(|label| next_value(lines, label, 3, &ADDRESS_STOP, None))
    {
        place(value, fields);
    }
    let address = find_line(lines, &ADDRESS_LABEL, section)
        .and_then(|label| next_value(lines, label, 3, &MAIL_STOP, None));
    fields.extend(address.map(|address| ("address".to_owned(), json!(collapse(address)))));
    let zone = find_line(lines, &MAIL_LABEL, section)
        .map(|label| format!("{}\n{}", lines[label], lines.get(label + 1).unwrap_or(&"")));
    let mail = zone
        .as_deref()
        .and_then(|zone| MAIL.find(zone))
        .or_else(|| MAIL.find(text))
        .map(|found| found.as_str().trim().to_owned());
    fields.extend(mail.map(|mail| ("email".to_owned(), json!(mail))));
    if let Some(label) = find_line(lines, &PHONE_LABEL, section) {
        let mut parts = SECOND_PHONE_LABEL.splitn(lines[label], 2);
        let first = parts
            .next()
            .and_then(|part| PHONE_VALUE.captures(part))
            .map(|found| digits(&found[1]))
            .unwrap_or_default();
        let second = parts.next().map(digits).unwrap_or_default();
        let phone = [first, second].into_iter().find(|phone| phone.len() >= 7);
        fields.extend(phone.map(|phone| ("phone".to_owned(), json!(phone))));
    }
}

fn liabilities(text: &str, fields: &mut Map<String, Value>) {
    let section = LIABILITIES_SECTION
        .captures(text)
        .and_then(|found| found.get(1))
        .map_or(text, |found| found.as_str());
    let codes: Vec<u32> = LIABILITY_CODE
        .captures_iter(section)
        .filter_map(|found| found[1].parse().ok())
        .collect();
    if codes.is_empty() {
        return;
    }
    let regime = if codes.contains(&48) { "48" } else { "49" };
    let regimes = catalog::type_regimes().iter().map(|row| (row.id, row.code));
    fields.extend(code_id(regimes, regime).map(|id| ("type_regime_id".to_owned(), json!(id))));
    let liability = [(13, "O-13"), (15, "O-15"), (23, "O-23"), (47, "O-47")]
        .into_iter()
        .find(|(code, _)| codes.contains(code))
        .map_or("R-99-PN", |(_, liability)| liability);
    let kinds = catalog::type_liabilities()
        .iter()
        .map(|row| (row.id, row.code));
    fields.extend(code_id(kinds, liability).map(|id| ("type_liability_id".to_owned(), json!(id))));
}

fn registration(text: &str, fields: &mut Map<String, Value>) {
    let found = REGISTRATION
        .captures(text)
        .or_else(|| LOOSE_REGISTRATION.captures(text));
    fields
        .extend(found.map(|found| ("merchant_registration".to_owned(), json!(digits(&found[1])))));
}

#[must_use]
pub fn fields(text: &str) -> Value {
    let lines: Vec<&str> = text
        .split(['\n'])
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut fields = Map::new();
    identification(&lines, &mut fields);
    taxpayer(&lines, &mut fields);
    location(&lines, text, &mut fields);
    liabilities(text, &mut fields);
    registration(text, &mut fields);
    Value::Object(fields)
}

async fn converted(program: &Path, pdf: Vec<u8>) -> std::io::Result<String> {
    let mut child = Command::new(program)
        .args(["-layout", "-enc", "UTF-8", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let (mut input, output) = child
        .stdin
        .take()
        .zip(child.stdout.take())
        .ok_or(std::io::ErrorKind::BrokenPipe)?;
    tokio::spawn(async move { input.write_all(&pdf).await });
    let mut text = Vec::new();
    output.take(TEXT_LIMIT).read_to_end(&mut text).await?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

fn answer(status: StatusCode, body: Value) -> (StatusCode, Json<Value>) {
    (status, Json(body))
}

pub async fn extract(
    State(platform): State<Platform>,
    _: Administrator,
    Upload(upload): Upload,
) -> (StatusCode, Json<Value>) {
    let Some((name, pdf)) = upload else {
        return answer(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "message": "No se envió el archivo RUT"}),
        );
    };
    if !name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pdf"))
    {
        return answer(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "message": "El archivo debe ser un PDF válido."}),
        );
    }
    let Some(program) = platform
        .settings
        .pdftotext
        .as_deref()
        .filter(|program| program.exists())
    else {
        return answer(
            StatusCode::OK,
            json!({"success": false, "message": UNCONFIGURED}),
        );
    };
    let text = tokio::time::timeout(CONVERSION, converted(program, pdf))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if text.trim().is_empty() {
        return answer(
            StatusCode::OK,
            json!({"success": false, "message": UNREADABLE}),
        );
    }
    answer(
        StatusCode::OK,
        json!({"success": true, "fields": fields(&text), "raw_text": text}),
    )
}
