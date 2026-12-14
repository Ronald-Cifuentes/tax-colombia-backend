use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::access::Operator;
use crate::api::{Body, Failure, Platform};
use crate::colombian_time;
use crate::companies::Tenant;
use crate::records;
use crate::validation;

const MODELS: &str = include_str!("models.tsv");

const PAYMENT_METHOD_RULES: &str = "
name required|string|max:255
code nullable|string|max:50
";

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/ubl2.1/listing", get(listing))
        .route(
            "/table/health_type_document_identifications",
            get(health_identifications),
        )
        .route(
            "/table/municipality-code-by-facturador/{code}",
            get(municipality_by_code),
        )
        .route(
            "/table/municipality-codes-by-facturador",
            post(municipalities_by_codes),
        )
        .route(
            "/table/payment-methods",
            get(payment_methods)
                .post(create_payment_method)
                .delete(delete_payment_methods),
        )
        .route(
            "/table/payment-methods/{id}",
            put(update_payment_method).delete(delete_payment_method),
        )
        .route("/table/payment-forms", get(payment_forms))
        .route("/table/items", get(items))
}

fn models() -> impl Iterator<Item = (&'static str, &'static str)> {
    MODELS
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once('\t'))
}

async fn rows(database: &MySqlPool, query: &'static str) -> Result<Vec<Value>, sqlx::Error> {
    Ok(sqlx::query(query)
        .fetch_all(database)
        .await?
        .iter()
        .map(records::json)
        .collect())
}

async fn listing(
    State(platform): State<Platform>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Failure> {
    let requested: Option<Vec<String>> = query.get("models").map(|models| {
        models
            .replace(' ', "")
            .split(',')
            .map(str::to_owned)
            .collect()
    });
    let mut listing = Map::new();
    for (name, sql) in models().filter(|(name, _)| {
        requested
            .as_ref()
            .is_none_or(|wanted| wanted.iter().any(|model| model == name))
    }) {
        let mut rows = rows(&platform.database, sql).await?;
        if name == "Municipality" {
            let departments: HashMap<u64, Value> = rows_by_id(&platform.database).await?;
            for municipality in &mut rows {
                let department = municipality["department_id"]
                    .as_u64()
                    .and_then(|id| departments.get(&id))
                    .cloned()
                    .unwrap_or(Value::Null);
                municipality["department"] = department;
            }
        }
        listing.insert(name.to_owned(), Value::Array(rows));
    }
    Ok(Json(Value::Object(listing)))
}

async fn rows_by_id(database: &MySqlPool) -> Result<HashMap<u64, Value>, sqlx::Error> {
    Ok(rows(
        database,
        "SELECT id, name, code, created_at, updated_at FROM departments",
    )
    .await?
    .into_iter()
    .map(|department| (department["id"].as_u64().unwrap_or_default(), department))
    .collect())
}

async fn health_identifications(
    State(platform): State<Platform>,
    _: Tenant,
) -> Result<Json<Value>, Failure> {
    let rows = rows(
        &platform.database,
        "SELECT * FROM health_type_document_identifications ORDER BY id",
    )
    .await?;
    Ok(Json(json!({"health_type_document_identifications": rows})))
}

fn municipality(row: &Value) -> Value {
    json!({
        "codefacturador": row["codefacturador"].as_u64().map(|code| code.to_string()),
        "municipality_code": row["code"],
        "municipality_id": row["id"],
        "municipality_name": row["name"],
    })
}

async fn municipality_by_code(
    State(platform): State<Platform>,
    _: Tenant,
    Path(code): Path<String>,
) -> Result<Response, Failure> {
    let code = code.trim().to_owned();
    let found = sqlx::query("SELECT id, code, codefacturador, name FROM municipalities WHERE codefacturador = ? LIMIT 1")
        .bind(&code)
        .fetch_optional(&platform.database)
        .await?
        .map(|row| records::json(&row));
    Ok(match found {
        Some(row) => {
            let mut body = municipality(&row);
            body["success"] = json!(true);
            Json(body).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "message": "Municipio no encontrado para el codefacturador proporcionado."})),
        )
            .into_response(),
    })
}

async fn municipalities_by_codes(
    State(platform): State<Platform>,
    _: Tenant,
    Body(data): Body,
) -> Result<Response, Failure> {
    let Some(input) = data.get("codefacturadores").and_then(Value::as_array) else {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"success": false, "message": "El campo codefacturadores debe ser un arreglo."}))).into_response());
    };
    let requested: Vec<String> = input
        .iter()
        .filter_map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_number().map(ToString::to_string))
        })
        .map(|code| code.trim().to_owned())
        .filter(|code| !code.is_empty())
        .collect();
    if requested.is_empty() {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"success": false, "message": "El campo codefacturadores es requerido."})),
        )
            .into_response());
    }
    let known: HashMap<String, Value> = rows(&platform.database, "SELECT id, code, codefacturador, name FROM municipalities WHERE codefacturador IS NOT NULL")
        .await?
        .iter()
        .map(|row| (row["codefacturador"].as_u64().map(|code| code.to_string()).unwrap_or_default(), municipality(row)))
        .collect();
    let data: Map<String, Value> = requested
        .iter()
        .filter_map(|code| known.get(code).map(|found| (code.clone(), found.clone())))
        .collect();
    let missing: Vec<&String> = requested
        .iter()
        .filter(|code| !data.contains_key(*code))
        .collect();
    Ok(
        Json(json!({"success": true, "data": data, "requested": requested, "missing": missing}))
            .into_response(),
    )
}

async fn listed(
    platform: &Platform,
    key: &str,
    query: &'static str,
) -> Result<Json<Value>, Failure> {
    let listing = rows(&platform.database, query).await?;
    Ok(Json(json!({ key: listing })))
}

async fn payment_methods(
    State(platform): State<Platform>,
    _: Tenant,
) -> Result<Json<Value>, Failure> {
    listed(
        &platform,
        "payment_methods",
        "SELECT * FROM payment_methods ORDER BY id",
    )
    .await
}

async fn payment_forms(
    State(platform): State<Platform>,
    _: Tenant,
) -> Result<Json<Value>, Failure> {
    listed(
        &platform,
        "payment_forms",
        "SELECT * FROM payment_forms ORDER BY id",
    )
    .await
}

async fn payment_method(database: &MySqlPool, id: u64) -> Result<Option<Value>, sqlx::Error> {
    Ok(sqlx::query("SELECT * FROM payment_methods WHERE id = ?")
        .bind(id)
        .fetch_optional(database)
        .await?
        .map(|row| records::json(&row)))
}

fn method_missing() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"success": false, "message": "Método de pago no encontrado"})),
    )
        .into_response()
}

async fn create_payment_method(
    State(platform): State<Platform>,
    _: Operator,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::check(&platform.database, &data, PAYMENT_METHOD_RULES).await?;
    let now = colombian_time::now();
    let id = sqlx::query(
        "INSERT INTO payment_methods (name, code, created_at, updated_at) VALUES (?, ?, ?, ?)",
    )
    .bind(data["name"].as_str())
    .bind(data["code"].as_str().unwrap_or_default())
    .bind(now)
    .bind(now)
    .execute(&platform.database)
    .await?
    .last_insert_id();
    let created = payment_method(&platform.database, id).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"success": true, "payment_method": created, "id": id})),
    )
        .into_response())
}

async fn update_payment_method(
    State(platform): State<Platform>,
    _: Operator,
    Path(id): Path<u64>,
    Body(data): Body,
) -> Result<Response, Failure> {
    if payment_method(&platform.database, id).await?.is_none() {
        return Ok(method_missing());
    }
    let rules = "name required|string|max:255\ncode nullable|string|max:50";
    let partial = if data.get("name").is_some() {
        rules
    } else {
        "code nullable|string|max:50"
    };
    validation::check(&platform.database, &data, partial).await?;
    sqlx::query("UPDATE payment_methods SET name = COALESCE(?, name), code = COALESCE(?, code), updated_at = ? WHERE id = ?")
        .bind(data["name"].as_str())
        .bind(data["code"].as_str())
        .bind(colombian_time::now())
        .bind(id)
        .execute(&platform.database)
        .await?;
    Ok(Json(
        json!({"success": true, "payment_method": payment_method(&platform.database, id).await?}),
    )
    .into_response())
}

async fn delete_payment_method(
    State(platform): State<Platform>,
    _: Operator,
    Path(id): Path<u64>,
) -> Result<Response, Failure> {
    let deleted = sqlx::query("DELETE FROM payment_methods WHERE id = ?")
        .bind(id)
        .execute(&platform.database)
        .await?;
    if deleted.rows_affected() == 0 {
        return Ok(method_missing());
    }
    Ok(Json(json!({"success": true, "message": "Método de pago eliminado"})).into_response())
}

async fn delete_payment_methods(
    State(platform): State<Platform>,
    _: Operator,
    Body(data): Body,
) -> Result<Response, Failure> {
    validation::check(
        &platform.database,
        &data,
        "name required|string|max:255\ncode required|string|max:50",
    )
    .await?;
    let deleted = sqlx::query("DELETE FROM payment_methods WHERE name = ? AND code = ?")
        .bind(data["name"].as_str())
        .bind(data["code"].as_str())
        .execute(&platform.database)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Ok(method_missing());
    }
    Ok(Json(json!({"success": true, "deleted": deleted})).into_response())
}

async fn items(
    State(platform): State<Platform>,
    tenant: Tenant,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Failure> {
    let pattern = format!(
        "%{}%",
        query.get("search").map(String::as_str).unwrap_or_default()
    );
    let rows: Vec<Value> = sqlx::query(
        "SELECT id, name, second_name, description, internal_id, CAST(sale_unit_price AS CHAR) AS sale_unit_price, \
         CAST(percentage_of_profit AS CHAR) AS percentage_of_profit, is_set, has_perception, \
         CAST(percentage_perception AS CHAR) AS percentage_perception, companies_id, status FROM items WHERE companies_id = ? \
         AND (name LIKE ? OR internal_id LIKE ?) ORDER BY id LIMIT 1000",
    )
    .bind(tenant.company.id)
    .bind(&pattern)
    .bind(&pattern)
    .fetch_all(&platform.database)
    .await?
    .iter()
    .map(records::json)
    .collect();
    Ok(Json(json!({"success": true, "data": rows})))
}
