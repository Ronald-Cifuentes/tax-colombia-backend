use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use super::listings::{self, DOCUMENT_TYPES, Scope, Search};
use super::recovery::{self, Party};
use super::{
    SELLER, holder, new_password, notice, password_updated, presented_password, started,
    unauthenticated,
};
use crate::administration::{Refusal, managed, signed_in};
use crate::api::{Body, Platform, Upload};
use crate::purchases;
use crate::validation::Errors;

const TITLE: &str = "Error en el ingreso para empresas";

pub async fn check(
    State(platform): State<Platform>,
    Path(nit): Path<String>,
) -> Result<StatusCode, Refusal> {
    let allowed: Option<bool> = sqlx::query_scalar(
        "SELECT allow_seller_login FROM companies WHERE identification_number = ?",
    )
    .bind(&nit)
    .fetch_optional(&platform.database)
    .await?;
    match allowed {
        None => Err(Refusal::notice(
            StatusCode::NOT_FOUND,
            TITLE,
            "Los datos de emisor no se encuentran registrados.",
        )),
        Some(false) => Err(Refusal::notice(
            StatusCode::FORBIDDEN,
            TITLE,
            "Esta empresa no tiene habilitada esta opcion",
        )),
        Some(true) => Ok(StatusCode::NO_CONTENT),
    }
}

pub async fn open(
    State(platform): State<Platform>,
    Path(nit): Path<String>,
    Body(data): Body,
) -> Result<Response, Refusal> {
    let presented = presented_password(&platform, &data).await?;
    check(State(platform.clone()), Path(nit.clone())).await?;
    if !Party::Seller.verify(&platform, &nit, &presented).await? {
        return Err(Errors::single(
            "password",
            "El password de la empresa introducido no es valido.",
        )
        .into());
    }
    Ok(started(&platform, SELLER, &nit))
}

fn signed_seller(platform: &Platform, headers: &HeaderMap, nit: &str) -> Result<(), Refusal> {
    (holder(platform, headers, SELLER).as_deref() == Some(nit))
        .then_some(())
        .ok_or_else(unauthenticated)
}

pub async fn documents(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    signed_seller(&platform, &headers, &nit)?;
    let search = Search::of(
        &query,
        &DOCUMENT_TYPES,
        &[("6", "date"), ("7", "customer"), ("8", "prefix")],
    );
    Ok(Json(
        listings::issued(
            &platform,
            &Scope {
                company: &nit,
                customer: "",
            },
            &search,
            15,
        )
        .await?,
    ))
}

pub async fn received(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path(nit): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    signed_seller(&platform, &headers, &nit)?;
    let fields = [
        ("2", "seller"),
        ("3", "name"),
        ("4", "acu_recibo"),
        ("5", "rec_bienes"),
        ("6", "aceptacion"),
        ("7", "rechazo"),
        ("8", "prefix"),
    ];
    let search = Search::of(&query, &["1"], &fields);
    Ok(Json(
        listings::received(&platform, &nit, &search, 10).await?,
    ))
}

pub async fn reception(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path(nit): Path<String>,
    Upload(upload): Upload,
) -> Result<Json<Value>, Refusal> {
    signed_seller(&platform, &headers, &nit)?;
    let (name, bytes) = upload.unwrap_or_default();
    let message = purchases::receive_upload(&platform, &nit, &name, &bytes).await?;
    Ok(Json(notice("Recepcion de documentos...", &message)))
}

pub async fn password(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path(nit): Path<String>,
    Body(data): Body,
) -> Result<Response, Refusal> {
    if signed_seller(&platform, &headers, &nit).is_err() {
        let administrator = signed_in(&platform, &headers)
            .await?
            .ok_or_else(unauthenticated)?;
        managed(&platform, &administrator, &nit).await?;
    }
    let password = new_password(&platform, &data).await?;
    Party::Seller.store(&platform, &nit, &password).await?;
    Ok(Json(password_updated()).into_response())
}

pub async fn recover(
    State(platform): State<Platform>,
    Path(nit): Path<String>,
) -> Result<Json<Value>, Refusal> {
    let (_, message) = recovery::request(&platform, Party::Seller, &nit).await?;
    Ok(Json(notice("Solicitud de nuevo password", message)))
}

pub async fn confirm(
    State(platform): State<Platform>,
    Path((nit, hash)): Path<(String, String)>,
) -> Result<Json<Value>, Refusal> {
    let message = recovery::confirm(&platform, Party::Seller, &nit, &hash).await?;
    Ok(Json(notice("Confirmacion de nuevo password", message)))
}
