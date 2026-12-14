use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::Value;

use crate::companies::User;
use crate::settings::MailDefaults;

mod documents;

#[cfg(test)]
mod tests;

pub use documents::routes;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Smtp {
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub encryption: String,
    pub from_address: String,
    pub from_name: String,
}

fn filled(value: Option<&String>) -> Option<String> {
    value.filter(|text| !text.is_empty()).cloned()
}

impl Smtp {
    #[must_use]
    pub fn of_user(user: &User) -> Option<Self> {
        Some(Self {
            host: filled(user.mail_host.as_ref())?,
            port: filled(user.mail_port.as_ref())?,
            username: filled(user.mail_username.as_ref())?,
            password: filled(user.mail_password.as_ref())?,
            encryption: filled(user.mail_encryption.as_ref())?,
            from_address: user.mail_from_address.clone().unwrap_or_default(),
            from_name: user.mail_from_name.clone().unwrap_or_default(),
        })
    }

    #[must_use]
    pub fn defaults(settings: &MailDefaults) -> Self {
        Self {
            host: settings.host.clone(),
            port: settings.port.to_string(),
            username: settings.username.clone(),
            password: settings.password.clone(),
            encryption: settings.encryption.clone(),
            from_address: settings.from_address.clone(),
            from_name: settings.from_name.clone(),
        }
    }

    #[must_use]
    pub fn from_request(parameters: Option<&Value>) -> Option<Self> {
        let parameters = parameters?.as_object()?;
        let field = |name: &str| {
            parameters.get(name).and_then(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| value.as_number().map(ToString::to_string))
            })
        };
        Some(Self {
            host: field("host")?,
            port: field("port").unwrap_or_default(),
            username: field("username").unwrap_or_default(),
            password: field("password").unwrap_or_default(),
            encryption: field("encryption").unwrap_or_default(),
            from_address: field("from_address").unwrap_or_default(),
            from_name: field("from_name").unwrap_or_default(),
        })
    }

    #[must_use]
    pub fn resolve(request: Option<&Value>, user: &User, defaults: &MailDefaults) -> Self {
        let mut chosen = Self::from_request(request)
            .or_else(|| Self::of_user(user))
            .unwrap_or_else(|| Self::defaults(defaults));
        if chosen.from_address.is_empty() {
            chosen.from_address = if defaults.from_address.is_empty() {
                chosen.username.clone()
            } else {
                defaults.from_address.clone()
            };
        }
        if chosen.from_name.is_empty() {
            chosen.from_name.clone_from(&defaults.from_name);
        }
        chosen
    }

    async fn transport(
        &self,
        vetting: Option<bool>,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, MailError> {
        let encryption = self.encryption.to_ascii_lowercase();
        let (tls, default_port) = match encryption.as_str() {
            "ssl" | "smtps" => (Tls::Wrapper(TlsParameters::new(self.host.clone())?), 465),
            "tls" | "starttls" => (Tls::Required(TlsParameters::new(self.host.clone())?), 587),
            _ => (Tls::None, 25),
        };
        let port = self.port.trim().parse::<u16>().unwrap_or(default_port);
        let target = match vetting {
            Some(private_targets) => crate::outbound::address(&self.host, port, private_targets)
                .await
                .map_err(MailError)?
                .ip()
                .to_string(),
            None => self.host.clone(),
        };
        let builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(target)
            .port(port)
            .tls(tls);
        let builder = if self.username.is_empty() {
            builder
        } else {
            builder.credentials(Credentials::new(
                self.username.clone(),
                self.password.clone(),
            ))
        };
        Ok(builder.timeout(Some(TIMEOUT)).build())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailError(pub String);

impl std::fmt::Display for MailError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<E: std::error::Error> From<E> for MailError {
    fn from(error: E) -> Self {
        Self(error.to_string())
    }
}

pub struct Letter {
    pub to: String,
    pub subject: String,
    pub html: String,
    pub attachments: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct Mailer {
    defaults: MailDefaults,
    private_targets: bool,
}

impl Mailer {
    #[must_use]
    pub fn new(defaults: MailDefaults, private_targets: bool) -> Self {
        Self {
            defaults,
            private_targets,
        }
    }

    #[must_use]
    pub fn defaults(&self) -> &MailDefaults {
        &self.defaults
    }

    pub async fn send(&self, smtp: &Smtp, letter: Letter) -> Result<(), MailError> {
        let from = Mailbox::new(
            (!smtp.from_name.is_empty()).then(|| smtp.from_name.clone()),
            smtp.from_address.parse()?,
        );
        let body = letter.attachments.into_iter().fold(
            MultiPart::mixed().singlepart(SinglePart::html(letter.html)),
            |parts, (name, bytes)| {
                let kind =
                    ContentType::parse(content_type(&name)).unwrap_or(ContentType::TEXT_PLAIN);
                parts.singlepart(Attachment::new(name).body(bytes, kind))
            },
        );
        let message = Message::builder()
            .from(from)
            .to(letter.to.parse()?)
            .subject(letter.subject)
            .multipart(body)?;
        let vetting = (smtp.host != self.defaults.host).then_some(self.private_targets);
        smtp.transport(vetting).await?.send(message).await?;
        Ok(())
    }
}

fn content_type(name: &str) -> &'static str {
    match name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
    {
        Some(extension) if extension == "zip" => "application/zip",
        Some(extension) if extension == "pdf" => "application/pdf",
        Some(extension) if extension == "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}
