use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Number, Value};
use sqlx::mysql::MySqlRow;
use sqlx::{Column, Row, TypeInfo, ValueRef};

use crate::colombian_time;

#[must_use]
pub fn object(row: &MySqlRow) -> Map<String, Value> {
    row.columns()
        .iter()
        .map(|column| {
            (
                column.name().to_owned(),
                cell(row, column.ordinal(), column.type_info().name()),
            )
        })
        .collect()
}

#[must_use]
pub fn json(row: &MySqlRow) -> Value {
    Value::Object(object(row))
}

fn cell(row: &MySqlRow, index: usize, kind: &str) -> Value {
    if row.try_get_raw(index).is_ok_and(|raw| raw.is_null()) {
        return Value::Null;
    }
    match kind {
        "BIGINT UNSIGNED" | "INT UNSIGNED" | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED"
        | "TINYINT UNSIGNED" => row
            .try_get::<u64, _>(index)
            .map_or(Value::Null, Value::from),
        "BIGINT" | "INT" | "SMALLINT" | "MEDIUMINT" | "TINYINT" | "BOOLEAN" | "YEAR" => row
            .try_get::<i64, _>(index)
            .map_or(Value::Null, Value::from),
        "DOUBLE" | "FLOAT" => row
            .try_get::<f64, _>(index)
            .ok()
            .and_then(Number::from_f64)
            .map_or(Value::Null, Value::Number),
        "TIMESTAMP" => row
            .try_get::<DateTime<Utc>, _>(index)
            .map_or(Value::Null, |moment| {
                Value::String(colombian_time::serialized(moment.naive_utc()))
            }),
        "DATETIME" => row
            .try_get::<NaiveDateTime, _>(index)
            .map_or(Value::Null, |moment| {
                Value::String(moment.format("%Y-%m-%d %H:%M:%S").to_string())
            }),
        _ => row
            .try_get::<String, _>(index)
            .map_or(Value::Null, Value::String),
    }
}
