use std::time::Duration;

use reqwest::Client;
use reqwest::header::CONTENT_TYPE;
use roxmltree::{Document, Node};
use serde_json::{Map, Value};

#[cfg(test)]
mod tests;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

#[must_use]
pub fn envelope_json(xml: &str) -> Value {
    Document::parse(xml).map_or_else(
        |_| Value::String(xml.to_owned()),
        |document| {
            let root = document.root_element();
            let mut top = Map::new();
            top.insert(root.tag_name().name().to_owned(), element(root));
            Value::Object(top)
        },
    )
}

fn element(node: Node) -> Value {
    let mut object = Map::new();
    let attributes: Map<String, Value> = node
        .attributes()
        .map(|attribute| {
            (
                attribute.name().to_owned(),
                Value::String(attribute.value().to_owned()),
            )
        })
        .collect();
    if !attributes.is_empty() {
        object.insert("_attributes".to_owned(), Value::Object(attributes));
    }
    let mut grouped: Vec<(&str, Vec<Value>)> = Vec::new();
    for child in node.children().filter(Node::is_element) {
        let value = element(child);
        match grouped
            .iter_mut()
            .find(|(name, _)| *name == child.tag_name().name())
        {
            Some((_, values)) => values.push(value),
            None => grouped.push((child.tag_name().name(), vec![value])),
        }
    }
    let leaf = grouped.is_empty();
    for (name, mut values) in grouped {
        let value = if values.len() == 1 {
            values.remove(0)
        } else {
            Value::Array(values)
        };
        object.insert(name.to_owned(), value);
    }
    let text: String = node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect();
    match (leaf && !text.trim().is_empty(), object.is_empty()) {
        (true, true) => Value::String(text),
        (true, false) => {
            object.insert("_value".to_owned(), Value::String(text));
            Value::Object(object)
        }
        (false, true) => Value::Array(Vec::new()),
        (false, false) => Value::Object(object),
    }
}

#[derive(Debug, Clone)]
pub struct Gateway {
    client: Client,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreachable(pub String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "DIAN web service is unreachable: {}", self.0)
    }
}

impl From<Unreachable> for String {
    fn from(unreachable: Unreachable) -> Self {
        unreachable.to_string()
    }
}

impl Default for Gateway {
    fn default() -> Self {
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            .build()
            .expect("an HTTP client with a TLS provider builds");
        Self { client }
    }
}

impl Gateway {
    pub async fn post(
        &self,
        url: &str,
        action: &str,
        envelope: String,
    ) -> Result<String, Unreachable> {
        let content_type = format!(
            "{};action=\"http://wcf.dian.colombia/IWcfDianCustomerServices/{action}\"",
            dian_transmission::SOAP_CONTENT_TYPE
        );
        let response = self
            .client
            .post(url)
            .header(CONTENT_TYPE, content_type)
            .body(envelope)
            .send()
            .await
            .map_err(|error| Unreachable(error.to_string()))?;
        crate::outbound::bounded_text(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(Unreachable)
    }

    pub async fn fetch(&self, url: &str) -> Result<String, Unreachable> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| Unreachable(error.to_string()))?;
        crate::outbound::bounded_text(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(Unreachable)
    }
}
