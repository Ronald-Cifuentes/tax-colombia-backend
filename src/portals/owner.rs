use std::collections::HashMap;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::Value;

use super::listings::{self, DOCUMENT_TYPES, Scope, Search};
use super::{
    OWNER, holder, new_password, password_updated, presented_password, started, unauthenticated,
};
use crate::access;
use crate::administration::{Refusal, signed_in};
use crate::api::{Body, Failure, Platform};
use crate::storage::Location;
use crate::validation::Errors;

const PASSWORD_FILE: &str = "filepassowner.api";

fn password_file() -> Result<Location, Failure> {
    Failure::invariant(Location::root_file(PASSWORD_FILE), "owner password file")
}

async fn verified(platform: &Platform, presented: &str) -> Result<bool, Refusal> {
    let location = password_file()?;
    let stored = platform
        .storage
        .read(&location)
        .await?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    if stored.starts_with('$') {
        return Ok(access::verify_password(&stored, presented).is_some());
    }
    let legacy = !stored.is_empty() && access::same_secret(presented, &stored);
    if legacy {
        platform
            .storage
            .write(&location, access::hash_password(presented).as_bytes())
            .await?;
    }
    Ok(legacy)
}

pub async fn open(State(platform): State<Platform>, Body(data): Body) -> Result<Response, Refusal> {
    let presented = presented_password(&platform, &data).await?;
    if !verified(&platform, &presented).await? {
        return Err(Errors::single(
            "password",
            "El password de propietario introducido no es valido.",
        )
        .into());
    }
    Ok(started(&platform, OWNER, "owner"))
}

pub async fn documents(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    holder(&platform, &headers, OWNER).ok_or_else(unauthenticated)?;
    let search = Search::of(
        &query,
        &DOCUMENT_TYPES,
        &[
            ("6", "date"),
            ("7", "company"),
            ("8", "customer"),
            ("9", "prefix"),
        ],
    );
    Ok(Json(
        listings::issued(
            &platform,
            &Scope {
                company: "",
                customer: "",
            },
            &search,
            20,
        )
        .await?,
    ))
}

pub async fn password(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let administrator = signed_in(&platform, &headers).await?;
    let allowed = holder(&platform, &headers, OWNER).is_some()
        || administrator.is_some_and(|administrator| administrator.is_platform_admin());
    if !allowed {
        return Err(unauthenticated());
    }
    let password = new_password(&platform, &data).await?;
    platform
        .storage
        .write(
            &password_file()?,
            access::hash_password(&password).as_bytes(),
        )
        .await?;
    Ok(Json(password_updated()))
}
