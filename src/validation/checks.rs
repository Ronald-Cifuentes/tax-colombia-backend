use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;
use sqlx::MySqlPool;

use super::get;
use super::messages::Kind;
use super::rules::Rule;
use crate::colombian_time;

pub struct Lookup<'a> {
    pub database: &'a MySqlPool,
}

impl Lookup<'_> {
    async fn exists(&self, table: &str, column: &str, value: &Value) -> bool {
        let text = scalar(value).unwrap_or_default();
        match catalog_contains(table, column, &text) {
            Some(found) => found,
            None => self.stored(table, column, &text).await,
        }
    }

    async fn stored(&self, table: &str, column: &str, value: &str) -> bool {
        let query = match (table, column) {
            ("administrators", "id") => "SELECT COUNT(*) FROM administrators WHERE id = ?",
            ("administrators", "email") => "SELECT COUNT(*) FROM administrators WHERE email = ?",
            ("type_plans", "id") => "SELECT COUNT(*) FROM type_plans WHERE id = ?",
            _ => "SELECT COUNT(*) FROM type_plans WHERE name = ?",
        };
        sqlx::query_scalar::<_, i64>(query)
            .bind(value)
            .fetch_one(self.database)
            .await
            .is_ok_and(|count| count > 0)
    }
}

fn catalog_contains(table: &str, column: &str, value: &str) -> Option<bool> {
    use dian::catalog;
    let id = value.parse::<u32>().ok();
    let found = |present: fn(u32) -> bool| id.is_some_and(present);
    Some(match (table, column) {
        ("municipalities", "codefacturador") => catalog::municipalities()
            .iter()
            .any(|row| row.facturador_code == value),
        ("countries", "code_like") => catalog::countries()
            .iter()
            .any(|row| row.code.contains(value)),
        ("countries", _) => found(|id| catalog::countries().get(id).is_some()),
        ("credit_note_discrepancy_responses", _) => found(|id| {
            catalog::credit_note_discrepancy_responses()
                .get(id)
                .is_some()
        }),
        ("debit_note_discrepancy_responses", _) => found(|id| {
            catalog::debit_note_discrepancy_responses()
                .get(id)
                .is_some()
        }),
        ("discounts", _) => found(|id| catalog::discounts().get(id).is_some()),
        ("events", _) => found(|id| catalog::events().get(id).is_some()),
        ("languages", _) => found(|id| catalog::languages().get(id).is_some()),
        ("municipalities", _) => found(|id| catalog::municipalities().get(id).is_some()),
        ("payment_forms", _) => found(|id| catalog::payment_forms().get(id).is_some()),
        ("payment_methods", _) => found(|id| catalog::payment_methods().get(id).is_some()),
        ("prepaid_payment_types", _) => {
            found(|id| catalog::prepaid_payment_types().get(id).is_some())
        }
        ("reference_prices", _) => found(|id| catalog::reference_prices().get(id).is_some()),
        ("taxes", _) => found(|id| catalog::taxes().get(id).is_some()),
        ("type_currencies", _) => found(|id| catalog::type_currencies().get(id).is_some()),
        ("type_discounts", _) => found(|id| catalog::type_discounts().get(id).is_some()),
        ("type_document_identifications", _) => {
            found(|id| catalog::type_document_identifications().get(id).is_some())
        }
        ("type_documents", "code") => catalog::type_documents()
            .iter()
            .any(|row| row.code == value),
        ("type_documents", _) => found(|id| catalog::type_documents().get(id).is_some()),
        ("type_environments", _) => found(|id| catalog::type_environments().get(id).is_some()),
        ("type_generation_transmitions", _) => {
            found(|id| catalog::type_generation_transmitions().get(id).is_some())
        }
        ("type_item_identifications", _) => {
            found(|id| catalog::type_item_identifications().get(id).is_some())
        }
        ("type_liabilities", _) => found(|id| catalog::type_liabilities().get(id).is_some()),
        ("type_operations", _) => found(|id| catalog::type_operations().get(id).is_some()),
        ("type_organizations", _) => found(|id| catalog::type_organizations().get(id).is_some()),
        ("type_regimes", _) => found(|id| catalog::type_regimes().get(id).is_some()),
        ("type_rejections", _) => found(|id| catalog::type_rejections().get(id).is_some()),
        ("unit_measures", _) => found(|id| catalog::unit_measures().get(id).is_some()),
        _ => return None,
    })
}

pub async fn passes(
    rule: &Rule,
    data: &Value,
    value: Option<&Value>,
    kind: Kind,
    lookup: &Lookup<'_>,
) -> bool {
    let text = value.and_then(scalar);
    match rule {
        Rule::Required => filled(value),
        Rule::Nullable => true,
        Rule::Text => value.is_some_and(Value::is_string),
        Rule::Integer => value.is_some_and(is_integer),
        Rule::Numeric => value.and_then(numeric).is_some(),
        Rule::Boolean => {
            matches!(value, Some(Value::Bool(_)))
                || value.is_some_and(|candidate| {
                    candidate.as_u64().is_some_and(|number| number < 2)
                        || matches!(candidate.as_str(), Some("0" | "1"))
                })
        }
        Rule::Array => value.is_some_and(|candidate| candidate.is_array() || candidate.is_object()),
        Rule::Email => text.as_deref().is_some_and(is_email),
        Rule::Url => text.as_deref().is_some_and(is_url),
        Rule::AlphaNum => text.as_deref().is_some_and(|candidate| {
            !candidate.is_empty() && candidate.chars().all(char::is_alphanumeric)
        }),
        Rule::In(options) | Rule::ResolutionSetting(options) => {
            text.is_some_and(|candidate| options.contains(&candidate))
        }
        Rule::Exists(table, column) => {
            lookup
                .exists(table, column, value.unwrap_or(&Value::Null))
                .await
        }
        Rule::Unique(table, column) => {
            !lookup
                .stored(table, column, &text.unwrap_or_default())
                .await
        }
        Rule::Between(min, max) => {
            compared(value, kind, min, |size, bound| size >= bound)
                && compared(value, kind, max, |size, bound| size <= bound)
        }
        Rule::Digits(size) => {
            text.is_some_and(|candidate| digits(&candidate) && candidate.len().to_string() == *size)
        }
        Rule::DigitsBetween(min, max) => text.is_some_and(|candidate| {
            let length = candidate.len();
            digits(&candidate)
                && min.parse().is_ok_and(|min: usize| length >= min)
                && max.parse().is_ok_and(|max: usize| length <= max)
        }),
        Rule::Size(size) => compared(value, kind, size, |size, bound| {
            (size - bound).abs() < f64::EPSILON
        }),
        Rule::Max(limit) => compared(value, kind, limit, |size, bound| size <= bound),
        Rule::Min(limit) => compared(value, kind, limit, |size, bound| size >= bound),
        Rule::DateFormat(format) => text
            .as_deref()
            .is_some_and(|candidate| matches_format(candidate, format)),
        Rule::After(other) => ordered(data, text.as_deref(), other, |first, second| first > second),
        Rule::AfterOrEqual(other) => ordered(data, text.as_deref(), other, |first, second| {
            first >= second
        }),
        Rule::BeforeOrEqual(other) => ordered(data, text.as_deref(), other, |first, second| {
            first <= second
        }),
        Rule::RequiredWith(fields) => {
            filled(value) || fields.iter().all(|field| !filled(get(data, field)))
        }
        Rule::RequiredWithout(fields) => {
            filled(value) || fields.iter().all(|field| filled(get(data, field)))
        }
        Rule::RequiredIf(other, values) => filled(value) || !loosely_in(get(data, other), values),
        Rule::RequiredUnless(other, values) => {
            filled(value) || loosely_in(get(data, other), values)
        }
        Rule::DianDv(other) => {
            let nit = get(data, other).and_then(scalar).unwrap_or_default();
            text.is_some_and(|candidate| {
                nit_check_digit(&nit).is_some_and(|digit| digit.to_string() == candidate)
            })
        }
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(true) => Some("1".to_owned()),
        Value::Bool(false) => Some(String::new()),
        _ => None,
    }
}

fn filled(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
        Some(_) => true,
    }
}

fn is_integer(value: &Value) -> bool {
    match value {
        Value::Number(number) => {
            number.is_i64()
                || number.is_u64()
                || number.as_f64().is_some_and(|float| float.fract() == 0.0)
        }
        Value::String(text) => {
            let unsigned = text.trim().strip_prefix(['-', '+']).unwrap_or(text.trim());
            digits(unsigned) && (unsigned == "0" || !unsigned.starts_with('0'))
        }
        _ => false,
    }
}

pub fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            let trimmed = text.trim();
            let shaped = trimmed.chars().any(|character| character.is_ascii_digit())
                && trimmed.chars().all(|character| {
                    character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E')
                });
            if shaped { trimmed.parse().ok() } else { None }
        }
        _ => None,
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn size_of(value: Option<&Value>, kind: Kind) -> f64 {
    match (kind, value.unwrap_or(&Value::Null)) {
        (Kind::Numeric, candidate) if numeric(candidate).is_some() => {
            numeric(candidate).unwrap_or_default()
        }
        (_, Value::Array(items)) => count(items.len()),
        (_, Value::Object(fields)) => count(fields.len()),
        (_, candidate) => scalar(candidate).map_or(0.0, |text| count(text.chars().count())),
    }
}

fn count(length: usize) -> f64 {
    f64::from(u32::try_from(length).unwrap_or(u32::MAX))
}

fn compared(value: Option<&Value>, kind: Kind, bound: &str, accepts: fn(f64, f64) -> bool) -> bool {
    bound
        .trim()
        .parse::<f64>()
        .is_ok_and(|limit| accepts(size_of(value, kind), limit))
}

fn is_email(text: &str) -> bool {
    match text.rsplit_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && !domain.is_empty()
                && !text.chars().any(char::is_whitespace)
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !domain.contains("..")
                && !local.contains('@')
        }
        None => false,
    }
}

fn is_url(text: &str) -> bool {
    reqwest::Url::parse(text)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
}

fn chrono_format(php: &str) -> String {
    php.chars()
        .map(|character| match character {
            'Y' => "%Y".to_owned(),
            'm' => "%m".to_owned(),
            'd' => "%d".to_owned(),
            'H' => "%H".to_owned(),
            'i' => "%M".to_owned(),
            's' => "%S".to_owned(),
            other => other.to_string(),
        })
        .collect()
}

fn matches_format(text: &str, php: &str) -> bool {
    let format = chrono_format(php);
    let date = php.contains(['Y', 'm', 'd']);
    let time = php.contains(['H', 'i', 's']);
    let rendered = match (date, time) {
        (true, true) => NaiveDateTime::parse_from_str(text, &format)
            .ok()
            .map(|moment| moment.format(&format).to_string()),
        (true, false) => NaiveDate::parse_from_str(text, &format)
            .ok()
            .map(|day| day.format(&format).to_string()),
        _ => NaiveTime::parse_from_str(text, &format)
            .ok()
            .map(|moment| moment.format(&format).to_string()),
    };
    rendered.is_some_and(|rendered| rendered == text)
}

pub fn is_date(text: &str) -> bool {
    parse_date(text).is_some()
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    text.trim()
        .split([' ', 'T'])
        .next()
        .and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
}

fn ordered(
    data: &Value,
    text: Option<&str>,
    other: &str,
    accepts: fn(NaiveDate, NaiveDate) -> bool,
) -> bool {
    let reference = parse_date(other).or_else(|| match get(data, other).and_then(scalar) {
        Some(field) => parse_date(&field),
        None => Some(colombian_time::today()),
    });
    match (text.and_then(parse_date), reference) {
        (Some(first), Some(second)) => accepts(first, second),
        _ => false,
    }
}

fn loosely_in(other: Option<&Value>, values: &[String]) -> bool {
    match other {
        Some(Value::Bool(flag)) => values
            .iter()
            .any(|value| (value == "true") == *flag && matches!(value.as_str(), "true" | "false")),
        None | Some(Value::Null) => values.iter().any(|value| value == "null"),
        Some(candidate) => {
            let text = scalar(candidate).unwrap_or_default();
            values.iter().any(|value| {
                *value == text
                    || (numeric(&Value::String(value.clone())).is_some()
                        && numeric(candidate) == numeric(&Value::String(value.clone())))
            })
        }
    }
}

#[must_use]
pub fn nit_check_digit(nit: &str) -> Option<u32> {
    const WEIGHTS: [u32; 15] = [3, 7, 13, 17, 19, 23, 29, 37, 41, 43, 47, 53, 59, 67, 71];
    let trimmed = nit.trim();
    if trimmed.is_empty() || trimmed.len() > WEIGHTS.len() || !digits(trimmed) {
        return None;
    }
    let sum: u32 = trimmed
        .bytes()
        .rev()
        .zip(WEIGHTS)
        .map(|(byte, weight)| u32::from(byte - b'0') * weight)
        .sum();
    Some(match sum % 11 {
        remainder @ (0 | 1) => remainder,
        remainder => 11 - remainder,
    })
}
