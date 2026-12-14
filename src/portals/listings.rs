use std::collections::HashMap;

use dian::catalog;
use serde_json::{Value, json};
use sqlx::Row;

use crate::administration::paginated_by;
use crate::api::Platform;
use crate::documents::id;
use crate::records;

macro_rules! issued_filter {
    () => {
        "FROM documents WHERE state_document_id = 1 AND (? = '' OR identification_number = ?) AND (? = '' OR customer = ?) \
         AND (? <> 'type' OR (type_document_id = ? AND number LIKE ?)) AND (? <> 'date' OR date_issue LIKE ?) \
         AND (? <> 'company' OR identification_number LIKE ?) AND (? <> 'customer' OR customer LIKE ?) AND (? <> 'prefix' OR prefix LIKE ?)"
    };
}

macro_rules! received_filter {
    () => {
        "FROM received_documents WHERE customer = ? AND state_document_id = 1 AND deleted_at IS NULL \
         AND (? <> 'type' OR (type_document_id = 1 AND number LIKE ?)) AND (? <> 'seller' OR identification_number LIKE ?) \
         AND (? <> 'name' OR name_seller LIKE ?) AND (? <> 'prefix' OR prefix LIKE ?) AND (? <> 'acu_recibo' OR acu_recibo = 1) \
         AND (? <> 'rec_bienes' OR rec_bienes = 1) AND (? <> 'aceptacion' OR aceptacion = 1) AND (? <> 'rechazo' OR rechazo = 1)"
    };
}

pub struct Scope<'a> {
    pub company: &'a str,
    pub customer: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Search {
    pub(super) field: &'static str,
    pub(super) kind: u64,
    pub(super) like: String,
    pub(super) page: u64,
}

pub const DOCUMENT_TYPES: [&str; 6] = ["1", "2", "3", "4", "5", "11"];

impl Search {
    #[must_use]
    pub fn of(
        query: &HashMap<String, String>,
        types: &[&str],
        fields: &[(&str, &'static str)],
    ) -> Self {
        let code = query
            .get("search_field")
            .map(String::as_str)
            .unwrap_or_default();
        let field = if types.contains(&code) {
            "type"
        } else {
            fields
                .iter()
                .find(|(known, _)| *known == code)
                .map_or("", |(_, field)| *field)
        };
        let value = query
            .get("search_value")
            .map(String::as_str)
            .unwrap_or_default();
        Self {
            field,
            kind: code.parse().unwrap_or_default(),
            like: format!("%{value}%"),
            page: crate::administration::page_of(query),
        }
    }
}

fn portal_item(mut row: Value) -> Value {
    let kind = row["type_document_id"].as_u64().unwrap_or_default();
    row["type_document_name"] = json!(
        catalog::type_documents()
            .get(id(kind))
            .map(|kind| kind.name)
    );
    row
}

type Statement<'q> = sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>;

fn issued_filters<'q>(
    statement: Statement<'q>,
    scope: &Scope<'q>,
    search: &'q Search,
) -> Statement<'q> {
    let like = search.like.as_str();
    statement
        .bind(scope.company)
        .bind(scope.company)
        .bind(scope.customer)
        .bind(scope.customer)
        .bind(search.field)
        .bind(search.kind)
        .bind(like)
        .bind(search.field)
        .bind(like)
        .bind(search.field)
        .bind(like)
        .bind(search.field)
        .bind(like)
        .bind(search.field)
        .bind(like)
}

fn received_filters<'q>(
    statement: Statement<'q>,
    customer: &'q str,
    search: &'q Search,
) -> Statement<'q> {
    let like = search.like.as_str();
    let field = search.field;
    statement
        .bind(customer)
        .bind(field)
        .bind(like)
        .bind(field)
        .bind(like)
        .bind(field)
        .bind(like)
        .bind(field)
        .bind(like)
        .bind(field)
        .bind(field)
        .bind(field)
        .bind(field)
}

pub async fn issued(
    platform: &Platform,
    scope: &Scope<'_>,
    search: &Search,
    per_page: u64,
) -> Result<Value, sqlx::Error> {
    let counted = issued_filters(
        sqlx::query(concat!("SELECT COUNT(*) ", issued_filter!())),
        scope,
        search,
    )
    .fetch_one(&platform.database)
    .await?;
    let total: i64 = counted.try_get(0)?;
    let listing = sqlx::query(concat!(
        "SELECT id, type_document_id, DATE_FORMAT(date_issue, '%Y-%m-%d %H:%i:%s') AS date_issue, identification_number, customer, prefix, number, \
         xml, pdf, aceptacion ",
        issued_filter!(),
        " ORDER BY id DESC LIMIT ? OFFSET ?"
    ));
    let rows = issued_filters(listing, scope, search)
        .bind(per_page)
        .bind((search.page - 1) * per_page)
        .fetch_all(&platform.database)
        .await?;
    Ok(paginated_by(
        rows.iter().map(records::json).map(portal_item).collect(),
        total,
        search.page,
        per_page,
    ))
}

pub async fn received(
    platform: &Platform,
    customer: &str,
    search: &Search,
    per_page: u64,
) -> Result<Value, sqlx::Error> {
    let counted = received_filters(
        sqlx::query(concat!("SELECT COUNT(*) ", received_filter!())),
        customer,
        search,
    )
    .fetch_one(&platform.database)
    .await?;
    let total: i64 = counted.try_get(0)?;
    let listing = sqlx::query(concat!(
        "SELECT id, type_document_id, DATE_FORMAT(date_issue, '%Y-%m-%d %H:%i:%s') AS date_issue, identification_number, dv, name_seller, prefix, number, \
         total_tax, total, xml, pdf, cufe, acu_recibo, rec_bienes, aceptacion, rechazo ",
        received_filter!(),
        " ORDER BY id DESC LIMIT ? OFFSET ?"
    ));
    let rows = received_filters(listing, customer, search)
        .bind(per_page)
        .bind((search.page - 1) * per_page)
        .fetch_all(&platform.database)
        .await?;
    Ok(paginated_by(
        rows.iter()
            .map(records::json)
            .map(crate::administration::received_item)
            .collect(),
        total,
        search.page,
        per_page,
    ))
}
