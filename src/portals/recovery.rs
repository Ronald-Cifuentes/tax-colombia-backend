use serde_json::Value;

use crate::access;
use crate::api::{Failure, Platform};
use crate::documents;
use crate::mail::{Letter, Smtp};

const CONFIRMED: &str =
    "Se ha actualizado satisfactoriamente su password de ingreso a la plataforma.";
const UNCONFIRMED: &str =
    "No ha sido posible realizar la operacion, consulte con su administrador de plataforma.";
pub const REQUESTED: &str =
    "Se ha enviado un mensaje de correo electronico para confirmar el cambio de contraseña.";
const UNSENT: &str = "No fue posible enviar el correo. Revise configuración SMTP y conectividad.";

#[derive(Clone, Copy)]
pub enum Party {
    Seller,
    Customer,
}

#[derive(sqlx::FromRow)]
struct Contact {
    id: u64,
    name: Option<String>,
    email: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Credentials {
    id: u64,
    password: Option<String>,
    newpassword: Option<String>,
}

impl Party {
    fn contact(self) -> &'static str {
        match self {
            Self::Seller => {
                "SELECT c.id, u.name, u.email FROM companies c JOIN users u ON u.id = c.user_id WHERE c.identification_number = ? LIMIT 1"
            }
            Self::Customer => {
                "SELECT id, name, email FROM customers WHERE identification_number = ? ORDER BY id LIMIT 1"
            }
        }
    }

    fn credentials(self) -> &'static str {
        match self {
            Self::Seller => {
                "SELECT id, password, newpassword FROM companies WHERE identification_number = ? LIMIT 1"
            }
            Self::Customer => {
                "SELECT id, password, newpassword FROM customers WHERE identification_number = ? ORDER BY id LIMIT 1"
            }
        }
    }

    fn replace(self) -> &'static str {
        match self {
            Self::Seller => "UPDATE companies SET password = ?, newpassword = NULL WHERE id = ?",
            Self::Customer => "UPDATE customers SET password = ?, newpassword = NULL WHERE id = ?",
        }
    }

    fn rehash(self) -> &'static str {
        match self {
            Self::Seller => "UPDATE companies SET password = ? WHERE id = ?",
            Self::Customer => "UPDATE customers SET password = ? WHERE id = ?",
        }
    }

    fn pending(self) -> &'static str {
        match self {
            Self::Seller => "UPDATE companies SET newpassword = ? WHERE id = ?",
            Self::Customer => "UPDATE customers SET newpassword = ? WHERE id = ?",
        }
    }

    fn missing(self) -> &'static str {
        match self {
            Self::Seller => "No se encontró la empresa.",
            Self::Customer => "No se encontró el adquiriente.",
        }
    }

    fn without_email(self) -> &'static str {
        match self {
            Self::Seller => "No hay email registrado para enviar la recuperación.",
            Self::Customer => "El adquiriente no tiene email registrado.",
        }
    }

    fn page(self) -> (&'static str, &'static str) {
        match self {
            Self::Seller => ("accept-retrieve-password-seller", "empresas"),
            Self::Customer => ("accept-retrieve-password", "clientes"),
        }
    }

    async fn credentials_of(
        self,
        platform: &Platform,
        identification: &str,
    ) -> Result<Option<Credentials>, sqlx::Error> {
        sqlx::query_as(self.credentials())
            .bind(identification)
            .fetch_optional(&platform.database)
            .await
    }

    pub async fn verify(
        self,
        platform: &Platform,
        identification: &str,
        presented: &str,
    ) -> Result<bool, sqlx::Error> {
        let Some(Credentials {
            id,
            password: Some(stored),
            ..
        }) = self.credentials_of(platform, identification).await?
        else {
            return Ok(false);
        };
        let Some(outdated) = access::verify_password(&stored, presented) else {
            return Ok(false);
        };
        if outdated {
            sqlx::query(self.rehash())
                .bind(access::hash_password(presented))
                .bind(id)
                .execute(&platform.database)
                .await?;
        }
        Ok(true)
    }

    pub async fn store(
        self,
        platform: &Platform,
        identification: &str,
        password: &str,
    ) -> Result<bool, sqlx::Error> {
        let Some(credentials) = self.credentials_of(platform, identification).await? else {
            return Ok(false);
        };
        sqlx::query(self.replace())
            .bind(access::hash_password(password))
            .bind(credentials.id)
            .execute(&platform.database)
            .await?;
        Ok(true)
    }
}

pub async fn request(
    platform: &Platform,
    party: Party,
    identification: &str,
) -> Result<(bool, &'static str), Failure> {
    let contact: Option<Contact> = sqlx::query_as(party.contact())
        .bind(identification)
        .fetch_optional(&platform.database)
        .await?;
    let Some(Contact { id, name, email }) = contact else {
        return Ok((false, party.missing()));
    };
    let Some(email) = email.filter(|email| !email.is_empty()) else {
        return Ok((false, party.without_email()));
    };
    let password = access::random_password(10);
    let confirmation = access::random_secret();
    let pending = format!(
        "{}|{}",
        access::digest(&confirmation),
        access::hash_password(&password)
    );
    sqlx::query(party.pending())
        .bind(pending)
        .bind(id)
        .execute(&platform.database)
        .await?;
    let (page, audience) = party.page();
    let link = format!(
        "{}/{page}/{identification}/{confirmation}",
        platform.settings.public_url
    );
    let html = format!(
        "<!doctype html><html lang=\"es\"><body><p>Señor(es),</p><p>{}</p><p>Para confirmar la recuperacion de su password haga click en el siguiente enlace:</p>\
         <p><a href=\"{link}\">{link}</a></p><p>Nuevo Password de Ingreso a la plataforma despues de confirmar: {password}</p></body></html>",
        documents::escape(name.as_deref().unwrap_or_default())
    );
    let letter = Letter {
        to: email,
        subject: format!("Recuperacion de Credenciales de Ingreso a la plataforma de {audience}"),
        html,
        attachments: Vec::new(),
    };
    if let Err(error) = platform
        .mail
        .send(&Smtp::defaults(platform.mail.defaults()), letter)
        .await
    {
        tracing::warn!(%error, "password recovery email failed");
        sqlx::query(party.pending())
            .bind(Value::Null)
            .bind(id)
            .execute(&platform.database)
            .await?;
        return Ok((false, UNSENT));
    }
    Ok((true, REQUESTED))
}

pub async fn confirm(
    platform: &Platform,
    party: Party,
    identification: &str,
    presented: &str,
) -> Result<&'static str, Failure> {
    let pending = party
        .credentials_of(platform, identification)
        .await?
        .and_then(|credentials| Some((credentials.id, credentials.newpassword?)));
    let Some((id, pending)) = pending else {
        return Ok(UNCONFIRMED);
    };
    let (digest, hash) = pending.split_once('|').unwrap_or_default();
    if digest.is_empty() || !access::same_secret(&access::digest(presented), digest) {
        return Ok(UNCONFIRMED);
    }
    sqlx::query(party.replace())
        .bind(hash)
        .bind(id)
        .execute(&platform.database)
        .await?;
    Ok(CONFIRMED)
}
