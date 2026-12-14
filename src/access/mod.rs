use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::extract::{FromRequestParts, Request};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::api::{Failure, Platform};
use crate::companies::{self, Tenant};
use crate::secrets::Vault;

#[cfg(test)]
mod tests;

const TOKEN_PREFIX: &str = "dian_";
const TOKEN_BYTES: usize = 24;
pub const ROTATED_TOKEN: &str = "x-api-token-rotated";

#[must_use]
pub fn issue_token() -> String {
    format!(
        "{TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(random_bytes::<TOKEN_BYTES>())
    )
}

#[must_use]
pub fn random_secret() -> String {
    hex(&random_bytes::<32>())
}

#[must_use]
pub fn digest(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

#[must_use]
pub fn random_password(length: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    random_bytes::<64>()
        .iter()
        .take(length)
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect()
}

#[must_use]
pub fn verify_password(stored: &str, presented: &str) -> Option<bool> {
    match PasswordHash::new(stored) {
        Ok(hash) => Argon2::default()
            .verify_password(presented.as_bytes(), &hash)
            .ok()
            .map(|()| false),
        Err(_) => bcrypt::verify(presented, stored)
            .ok()
            .filter(|valid| *valid)
            .map(|_| true),
    }
}

#[must_use]
pub fn hash_password(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("Argon2 hashes any password with default parameters")
        .to_string()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).expect("the operating system provides randomness");
    bytes
}

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

pub async fn tenant_from_headers(
    platform: &Platform,
    headers: &HeaderMap,
    rotation: &Rotation,
) -> Result<Tenant, Failure> {
    let presented = bearer(headers).ok_or(Failure::Unauthenticated)?.to_owned();
    if !well_formed(&presented) {
        return legacy(platform, rotation, &presented).await;
    }
    companies::authenticated(&platform.database, &platform.vault.token_key(&presented))
        .await?
        .ok_or(Failure::Unauthenticated)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let header = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = &header[header.rfind("Bearer ")? + 7..];
    Some(token.split(',').next().unwrap_or(token).trim())
}

fn well_formed(token: &str) -> bool {
    token.strip_prefix(TOKEN_PREFIX).is_some_and(|secret| {
        URL_SAFE_NO_PAD
            .decode(secret)
            .is_ok_and(|bytes| bytes.len() == TOKEN_BYTES)
    })
}

#[derive(Clone, Default)]
pub struct Rotation(Arc<Mutex<Option<String>>>);

pub async fn announce_rotation(mut request: Request, next: Next) -> Response {
    let rotation = Rotation::default();
    request.extensions_mut().insert(rotation.clone());
    let mut response = next.run(request).await;
    let rotated = rotation
        .0
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .and_then(|token| HeaderValue::from_str(&token).ok());
    if let Some(token) = rotated {
        response.headers_mut().insert(ROTATED_TOKEN, token);
    }
    response
}

async fn legacy(
    platform: &Platform,
    rotation: &Rotation,
    presented: &str,
) -> Result<Tenant, Failure> {
    let usable = !Vault::is_token_key(presented) && presented.len() <= 80;
    let found = usable
        .then_some(companies::authenticated(&platform.database, presented).await?)
        .flatten();
    let tenant = found.ok_or(Failure::Unauthenticated)?;
    let token = issue_token();
    let swapped = sqlx::query("UPDATE users SET api_token = ? WHERE id = ? AND api_token = ?")
        .bind(platform.vault.token_key(&token))
        .bind(tenant.user.id)
        .bind(presented)
        .execute(&platform.database)
        .await?;
    tracing::warn!(user = tenant.user.id, "legacy apidian api_token rotated");
    *rotation.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(token);
    (swapped.rows_affected() == 1)
        .then_some(tenant)
        .ok_or(Failure::Unauthenticated)
}

pub fn same_secret(presented: &str, expected: &str) -> bool {
    bool::from(Sha256::digest(presented.as_bytes()).ct_eq(&Sha256::digest(expected.as_bytes())))
}

impl FromRequestParts<Platform> for Tenant {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, platform: &Platform) -> Result<Self, Failure> {
        let rotation = parts
            .extensions
            .get::<Rotation>()
            .cloned()
            .unwrap_or_default();
        tenant_from_headers(platform, &parts.headers, &rotation).await
    }
}

pub struct Operator;

impl FromRequestParts<Platform> for Operator {
    type Rejection = Failure;

    fn from_request_parts(
        parts: &mut Parts,
        platform: &Platform,
    ) -> impl Future<Output = Result<Self, Failure>> + Send {
        let expected = platform
            .settings
            .operator_key
            .as_deref()
            .ok_or(Failure::Disabled);
        std::future::ready(expected.and_then(|expected| match bearer(&parts.headers) {
            Some(presented) if same_secret(presented, expected) => Ok(Self),
            _ => Err(Failure::Unauthenticated),
        }))
    }
}
