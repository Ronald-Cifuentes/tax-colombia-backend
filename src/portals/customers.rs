use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};

use super::listings::{self, Scope, Search};
use super::recovery::{self, Party};
use super::{
    CUSTOMER, holder, new_password, notice, password_updated, presented_password, started,
    unauthenticated,
};
use crate::administration::{Refusal, signed_in};
use crate::api::{Body, Platform};
use crate::validation::Errors;

const LISTED: u64 = 500;

pub async fn check(
    State(platform): State<Platform>,
    Path((nit, customer)): Path<(String, String)>,
) -> Result<StatusCode, Refusal> {
    let known: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM companies WHERE identification_number = ?), (SELECT COUNT(*) FROM customers WHERE identification_number = ?)",
    )
    .bind(&nit)
    .bind(&customer)
    .fetch_one(&platform.database)
    .await?;
    if known.0 == 0 || known.1 == 0 {
        return Err(Refusal::notice(
            StatusCode::NOT_FOUND,
            "Error en el ingreso para adquirientes",
            "Los datos de emisor y/o adquiriente no se encuentran registrados.",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn open(
    State(platform): State<Platform>,
    Path((nit, customer)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Response, Refusal> {
    let presented = presented_password(&platform, &data).await?;
    check(State(platform.clone()), Path((nit, customer.clone()))).await?;
    if !Party::Customer
        .verify(&platform, &customer, &presented)
        .await?
    {
        return Err(Errors::single(
            "password",
            "El password del cliente introducido no es valido.",
        )
        .into());
    }
    Ok(started(&platform, CUSTOMER, &customer))
}

pub async fn documents(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path((nit, customer)): Path<(String, String)>,
) -> Result<Json<Value>, Refusal> {
    if holder(&platform, &headers, CUSTOMER).as_deref() != Some(customer.as_str()) {
        return Err(unauthenticated());
    }
    let search = Search::of(&HashMap::new(), &[], &[]);
    let page = listings::issued(
        &platform,
        &Scope {
            company: &nit,
            customer: &customer,
        },
        &search,
        LISTED,
    )
    .await?;
    Ok(Json(json!({"data": page["data"]})))
}

pub async fn password(
    State(platform): State<Platform>,
    headers: HeaderMap,
    Path((_, customer)): Path<(String, String)>,
    Body(data): Body,
) -> Result<Json<Value>, Refusal> {
    let own = holder(&platform, &headers, CUSTOMER).as_deref() == Some(customer.as_str());
    let platform_admin = signed_in(&platform, &headers)
        .await?
        .is_some_and(|administrator| administrator.is_platform_admin());
    if !own && !platform_admin {
        return Err(unauthenticated());
    }
    let password = new_password(&platform, &data).await?;
    if !Party::Customer
        .store(&platform, &customer, &password)
        .await?
    {
        return Ok(Json(notice(
            "Actualizacion de password",
            "No se encontró el adquiriente.",
        )));
    }
    Ok(Json(password_updated()))
}

pub async fn recover(
    State(platform): State<Platform>,
    Path(customer): Path<String>,
) -> Result<Json<Value>, Refusal> {
    let (_, message) = recovery::request(&platform, Party::Customer, &customer).await?;
    Ok(Json(notice("Solicitud de nuevo password", message)))
}

pub async fn confirm(
    State(platform): State<Platform>,
    Path((customer, hash)): Path<(String, String)>,
) -> Result<Json<Value>, Refusal> {
    let message = recovery::confirm(&platform, Party::Customer, &customer, &hash).await?;
    Ok(Json(notice("Confirmacion de nuevo password", message)))
}
