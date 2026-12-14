use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use crate::client_address::TrustedProxies;
use crate::secrets::SecretKey;

#[cfg(test)]
mod tests;

pub const DIAN_PRODUCTION: &str = "https://vpfe.dian.gov.co/WcfDianCustomerServices.svc";
pub const DIAN_HABILITATION: &str = "https://vpfe-hab.dian.gov.co/WcfDianCustomerServices.svc";
const SECRETS: [&str; 4] = ["DATABASE_URL", "SECRETS_KEY", "API_KEY", "MAIL_PASSWORD"];
const SECRET_FILE_BYTES: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub address: SocketAddr,
    pub database_url: String,
    pub storage: PathBuf,
    pub public_url: String,
    pub operator_key: Option<String>,
    pub registration: bool,
    pub public_download: bool,
    pub dian: DianEndpoints,
    pub mail: MailDefaults,
    pub documents: DocumentPolicy,
    pub cors_origins: Vec<String>,
    pub body_limit: usize,
    pub requests_per_minute: u32,
    pub trusted_proxies: TrustedProxies,
    pub private_targets: bool,
    pub company_directory: String,
    pub secrets_key: SecretKey,
    pub pdftotext: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DianEndpoints {
    pub production: String,
    pub habilitation: String,
    pub website: String,
    pub catalog_production: String,
    pub catalog_habilitation: String,
}

impl DianEndpoints {
    #[must_use]
    pub fn for_environment(&self, environment: u64) -> &str {
        if environment == 1 {
            &self.production
        } else {
            &self.habilitation
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailDefaults {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub encryption: String,
    pub from_address: String,
    pub from_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentPolicy {
    pub validate_before_sending: bool,
    pub save_response: bool,
    pub send_customer_credentials: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Invalid(Option<String>),
    Missing,
    Conflicting,
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    pub variable: &'static str,
    pub problem: Problem,
}

impl SettingsError {
    fn invalid(variable: &'static str, value: String) -> Self {
        let shown = (!SECRETS.contains(&variable)).then_some(value);
        Self {
            variable,
            problem: Problem::Invalid(shown),
        }
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variable = self.variable;
        match &self.problem {
            Problem::Invalid(Some(value)) => write!(
                formatter,
                "environment variable {variable} has an invalid value: {value:?}"
            ),
            Problem::Invalid(None) => {
                write!(
                    formatter,
                    "environment variable {variable} has an invalid value"
                )
            }
            Problem::Missing => write!(
                formatter,
                "environment variable {variable} or {variable}_FILE is required"
            ),
            Problem::Conflicting => write!(
                formatter,
                "environment variables {variable} and {variable}_FILE are both set; set only one"
            ),
            Problem::Unreadable(reason) => write!(
                formatter,
                "environment variable {variable}_FILE names an unreadable file: {reason}"
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

fn optional_path(lookup: &impl Fn(&str) -> Option<String>, variable: &str) -> Option<PathBuf> {
    lookup(variable)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

fn read_secret(path: &str) -> io::Result<String> {
    let mut content = String::new();
    std::fs::File::open(path)?
        .take(SECRET_FILE_BYTES as u64 + 1)
        .read_to_string(&mut content)?;
    if content.len() > SECRET_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file is larger than 64 KiB",
        ));
    }
    Ok(content.trim_end_matches(['\r', '\n']).to_owned())
}

fn secret(
    lookup: &impl Fn(&str) -> Option<String>,
    variable: &'static str,
) -> Result<Option<String>, SettingsError> {
    let set = |name: &str| lookup(name).filter(|value| !value.is_empty());
    match (set(variable), set(&format!("{variable}_FILE"))) {
        (Some(_), Some(_)) => Err(SettingsError {
            variable,
            problem: Problem::Conflicting,
        }),
        (value, None) => Ok(value),
        (None, Some(path)) => read_secret(&path).map(Some).map_err(|error| SettingsError {
            variable,
            problem: Problem::Unreadable(format!("{path}: {error}")),
        }),
    }
}

impl Settings {
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, SettingsError> {
        let secrets = SECRETS
            .into_iter()
            .map(|variable| Ok((variable, secret(&lookup, variable)?)))
            .collect::<Result<HashMap<_, _>, SettingsError>>()?;
        let lookup = |variable: &str| {
            secrets
                .get(variable)
                .cloned()
                .unwrap_or_else(|| lookup(variable))
        };
        let text =
            |variable: &str, default: &str| lookup(variable).unwrap_or_else(|| default.to_owned());
        Ok(Self {
            address: parsed(&lookup, "BIND_ADDRESS", "0.0.0.0:8080")?,
            database_url: required(&lookup, "DATABASE_URL")?,
            storage: PathBuf::from(text("STORAGE_PATH", "storage")),
            public_url: text("APP_URL", "http://127.0.0.1:8080")
                .trim_end_matches('/')
                .to_owned(),
            operator_key: lookup("API_KEY").filter(|key| !key.is_empty()),
            registration: parsed(&lookup, "ENABLE_API_REGISTER", "true")?,
            public_download: parsed(&lookup, "ALLOW_PUBLIC_DOWNLOAD", "false")?,
            dian: DianEndpoints {
                production: text("DIAN_PRODUCTION_URL", DIAN_PRODUCTION),
                habilitation: text("DIAN_HABILITATION_URL", DIAN_HABILITATION),
                website: text("DIAN_WEBSITE_URL", "https://www.dian.gov.co")
                    .trim_end_matches('/')
                    .to_owned(),
                catalog_production: text(
                    "DIAN_CATALOG_PRODUCTION_URL",
                    "https://catalogo-vpfe.dian.gov.co",
                )
                .trim_end_matches('/')
                .to_owned(),
                catalog_habilitation: text(
                    "DIAN_CATALOG_HABILITATION_URL",
                    "https://catalogo-vpfe-hab.dian.gov.co",
                )
                .trim_end_matches('/')
                .to_owned(),
            },
            mail: MailDefaults {
                host: text("MAIL_HOST", ""),
                port: parsed(&lookup, "MAIL_PORT", "587")?,
                username: text("MAIL_USERNAME", ""),
                password: text("MAIL_PASSWORD", ""),
                encryption: text("MAIL_ENCRYPTION", "tls"),
                from_address: text("MAIL_FROM_ADDRESS", ""),
                from_name: text("MAIL_FROM_NAME", ""),
            },
            documents: DocumentPolicy {
                validate_before_sending: parsed(&lookup, "VALIDATE_BEFORE_SENDING", "false")?,
                save_response: parsed(&lookup, "SAVE_RESPONSE_DIAN_TO_DB", "false")?,
                send_customer_credentials: parsed(
                    &lookup,
                    "APPLY_SEND_CUSTOMER_CREDENTIALS",
                    "true",
                )?,
            },
            cors_origins: text("CORS_ALLOWED_ORIGINS", "")
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned)
                .collect(),
            body_limit: parsed(&lookup, "MAX_BODY_BYTES", "16777216")?,
            requests_per_minute: parsed(&lookup, "RATE_LIMIT_PER_MINUTE", "60")?,
            trusted_proxies: parsed(&lookup, "TRUSTED_PROXIES", "")?,
            private_targets: parsed(&lookup, "OUTBOUND_ALLOW_PRIVATE_TARGETS", "false")?,
            company_directory: text(
                "COMPANY_DIRECTORY_URL",
                "https://www.einforma.co/servlet/app/portal/ENTP/prod/LISTA_EMPRESAS/razonsocial",
            )
            .trim_end_matches('/')
            .to_owned(),
            secrets_key: parse("SECRETS_KEY", required(&lookup, "SECRETS_KEY")?)?,
            pdftotext: optional_path(&lookup, "PDFTOTEXT_PATH"),
        })
    }

    pub fn from_environment() -> Result<Self, SettingsError> {
        Self::from_lookup(|variable| std::env::var(variable).ok())
    }
}

fn required(
    lookup: &impl Fn(&str) -> Option<String>,
    variable: &'static str,
) -> Result<String, SettingsError> {
    let value = lookup(variable).filter(|value| !value.is_empty());
    value.ok_or(SettingsError {
        variable,
        problem: Problem::Missing,
    })
}

fn parse<T: FromStr>(variable: &'static str, value: String) -> Result<T, SettingsError> {
    value
        .trim()
        .parse()
        .map_err(|_| SettingsError::invalid(variable, value))
}

fn parsed<T: FromStr>(
    lookup: &impl Fn(&str) -> Option<String>,
    variable: &'static str,
    default: &str,
) -> Result<T, SettingsError> {
    parse(
        variable,
        lookup(variable).unwrap_or_else(|| default.to_owned()),
    )
}
