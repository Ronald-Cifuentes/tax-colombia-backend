use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

mod checks;
mod messages;
mod rules;

#[cfg(test)]
mod tests;

pub use checks::{Lookup, nit_check_digit, numeric};
pub use rules::{Rule, Rules};

use messages::{Kind, attribute_name, line};

#[derive(Debug, Default, PartialEq)]
pub struct Errors {
    entries: Vec<(String, Vec<String>)>,
}

impl Errors {
    pub fn single(field: &str, message: impl Into<String>) -> Self {
        let mut errors = Self::default();
        errors.add(field, message.into());
        errors
    }

    fn add(&mut self, field: &str, message: String) {
        match self.entries.iter_mut().find(|(name, _)| name == field) {
            Some((_, messages)) => messages.push(message),
            None => self.entries.push((field.to_owned(), vec![message])),
        }
    }

    fn has(&self, field: &str) -> bool {
        self.entries.iter().any(|(name, _)| name == field)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn summary(&self) -> String {
        let count: usize = self
            .entries
            .iter()
            .map(|(_, messages)| messages.len())
            .sum();
        let first = self
            .entries
            .first()
            .and_then(|(_, messages)| messages.first())
            .cloned()
            .unwrap_or_default();
        match count {
            0 | 1 => first,
            2 => format!("{first} (and 1 more error)"),
            more => format!("{first} (and {} more errors)", more - 1),
        }
    }

    #[must_use]
    pub fn fields(&self) -> Value {
        Value::Object(
            self.entries
                .iter()
                .map(|(field, messages)| (field.clone(), json!(messages)))
                .collect::<Map<String, Value>>(),
        )
    }
}

pub fn normalized(value: Value, path: &str) -> Value {
    match value {
        Value::String(text)
            if matches!(
                path,
                "password" | "password_confirmation" | "current_password"
            ) =>
        {
            if text.is_empty() {
                Value::Null
            } else {
                Value::String(text)
            }
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Value::Null
            } else {
                Value::String(trimmed.to_owned())
            }
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|item| normalized(item, "")).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, item)| {
                    let child = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    let cleaned = normalized(item, &child);
                    (key, cleaned)
                })
                .collect(),
        ),
        other => other,
    }
}

pub async fn check(database: &MySqlPool, data: &Value, rules: &str) -> Result<(), Errors> {
    validate(data, &Rules::parse(rules, &[]), &Lookup { database }).await
}

pub async fn validate(data: &Value, rules: &Rules, lookup: &Lookup<'_>) -> Result<(), Errors> {
    let mut errors = Errors::default();
    for (pattern, list) in rules.iter() {
        for (attribute, indices) in expand(data, pattern) {
            let target = Target {
                attribute: &attribute,
                indices: &indices,
                wildcard: pattern.contains('*'),
            };
            check_attribute(data, &target, list, rules, lookup, &mut errors).await;
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

struct Target<'a> {
    attribute: &'a str,
    indices: &'a [String],
    wildcard: bool,
}

async fn check_attribute(
    data: &Value,
    target: &Target<'_>,
    list: &[Rule],
    rules: &Rules,
    lookup: &Lookup<'_>,
    errors: &mut Errors,
) {
    let Target {
        attribute,
        indices,
        wildcard,
    } = *target;
    let value = get(data, attribute);
    let present = has(data, attribute);
    let nullable = list.iter().any(|rule| matches!(rule, Rule::Nullable));
    let kind = kind_of(list, value);
    for rule in list {
        let rule = rule.with_indices(indices);
        let implicit = rule.is_implicit();
        let blank = value.is_some_and(|candidate| {
            candidate
                .as_str()
                .is_some_and(|text| text.trim().is_empty())
        });
        let lookup_rule = matches!(rule, Rule::Exists(..) | Rule::Unique(..));
        let validatable = (implicit || (present && !blank))
            && (implicit || !nullable || value.is_some_and(|candidate| !candidate.is_null()))
            && !(lookup_rule && errors.has(attribute));
        if !validatable || checks::passes(&rule, data, value, kind, lookup).await {
            continue;
        }
        let text = rules.custom_message(attribute, rule.name()).map_or_else(
            || message(&rule, data, attribute, wildcard, kind),
            str::to_owned,
        );
        errors.add(attribute, text);
        if implicit {
            break;
        }
    }
}

fn kind_of(list: &[Rule], value: Option<&Value>) -> Kind {
    if list
        .iter()
        .any(|rule| matches!(rule, Rule::Numeric | Rule::Integer))
    {
        Kind::Numeric
    } else if value.is_some_and(|candidate| candidate.is_array() || candidate.is_object()) {
        Kind::Array
    } else {
        Kind::Text
    }
}

fn message(rule: &Rule, data: &Value, attribute: &str, wildcard: bool, kind: Kind) -> String {
    let template =
        line(rule.name(), kind).replace(":attribute", &attribute_name(attribute, wildcard));
    let displayable = |field: &str| {
        attribute_name(
            field,
            field.chars().any(|character| character.is_ascii_digit()) && field.contains('.'),
        )
    };
    match rule {
        Rule::Between(min, max) | Rule::DigitsBetween(min, max) => {
            template.replace(":min", min).replace(":max", max)
        }
        Rule::Digits(size) | Rule::Size(size) => {
            template.replace(":digits", size).replace(":size", size)
        }
        Rule::Max(limit) => template.replace(":max", limit),
        Rule::Min(limit) => template.replace(":min", limit),
        Rule::DateFormat(format) => template.replace(":format", format),
        Rule::AfterOrEqual(reference) | Rule::After(reference) | Rule::BeforeOrEqual(reference) => {
            let shown = if checks::is_date(reference) {
                reference.clone()
            } else {
                displayable(reference)
            };
            template.replace(":date", &shown)
        }
        Rule::RequiredIf(other, _) => {
            let shown = match get(data, other) {
                Some(Value::Bool(flag)) => flag.to_string(),
                Some(Value::String(text)) => text.clone(),
                Some(Value::Number(number)) => number.to_string(),
                _ => "empty".to_owned(),
            };
            template
                .replace(":other", &displayable(other))
                .replace(":value", &shown)
        }
        Rule::RequiredUnless(other, values) => template
            .replace(":other", &displayable(other))
            .replace(":values", &values.join(", ")),
        Rule::RequiredWith(fields) | Rule::RequiredWithout(fields) => template.replace(
            ":values",
            &fields
                .iter()
                .map(|field| displayable(field))
                .collect::<Vec<_>>()
                .join(" / "),
        ),
        _ => template,
    }
}

pub fn get<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(data, |current, segment| match current {
            Value::Object(fields) => fields.get(segment),
            Value::Array(items) => segment
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get(index)),
            _ => None,
        })
}

fn has(data: &Value, path: &str) -> bool {
    get(data, path).is_some()
}

fn expand<'a>(data: &'a Value, pattern: &str) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>, Option<&'a Value>)> =
        vec![(String::new(), Vec::new(), Some(data))];
    for segment in pattern.split('.') {
        found = found
            .into_iter()
            .flat_map(|(prefix, indices, node)| {
                let keys: Vec<String> = match (segment, node) {
                    ("*", Some(Value::Array(items))) => {
                        (0..items.len()).map(|index| index.to_string()).collect()
                    }
                    ("*", Some(Value::Object(fields))) => fields.keys().cloned().collect(),
                    ("*", _) => Vec::new(),
                    (name, _) => vec![name.to_owned()],
                };
                keys.into_iter()
                    .map(|key| {
                        let child = node.and_then(|parent| get(parent, &key));
                        let mut matched = indices.clone();
                        if segment == "*" {
                            matched.push(key.clone());
                        }
                        let attribute = if prefix.is_empty() {
                            key
                        } else {
                            format!("{prefix}.{key}")
                        };
                        (attribute, matched, child)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    found
        .into_iter()
        .map(|(attribute, indices, _)| (attribute, indices))
        .collect()
}
