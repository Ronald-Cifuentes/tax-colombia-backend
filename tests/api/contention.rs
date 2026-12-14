use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;
use sqlx::{Connection, MySqlConnection};

use crate::support::{application, call, configure, database_url, fake_dian, register, settings};

async fn resolution(connection: &mut MySqlConnection, nit: &str, type_document_id: u64) -> u64 {
    sqlx::query_scalar("SELECT r.id FROM resolutions r JOIN companies c ON c.id = r.company_id WHERE c.identification_number = ? AND r.type_document_id = ?")
        .bind(nit)
        .bind(type_document_id)
        .fetch_one(connection)
        .await
        .expect("configured resolution")
}

async fn deadlocks(monitor: &mut MySqlConnection) -> u64 {
    let counter: (String, String) = sqlx::query_as("SHOW GLOBAL STATUS LIKE 'Innodb_deadlocks'")
        .fetch_one(monitor)
        .await
        .expect("deadlock counter");
    counter.1.parse().expect("numeric counter")
}

async fn waiting_delete(monitor: &mut MySqlConnection) -> bool {
    let waiting: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE command = 'Execute' AND info LIKE 'DELETE FROM resolutions%'")
        .fetch_one(monitor)
        .await
        .expect("lock waits");
    waiting > 0
}

#[tokio::test]
async fn deadlocked_transactions_are_retried_against_the_real_engine() {
    let (dian_url, _dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let neighbour = register(&app).await;
    configure(&app, &neighbour).await;
    let company = register(&app).await;
    configure(&app, &company).await;
    let mut holder = MySqlConnection::connect(&database_url())
        .await
        .expect("holder connection");
    let mut monitor = MySqlConnection::connect(&database_url())
        .await
        .expect("monitor connection");
    let before = deadlocks(&mut monitor).await;
    let notes = resolution(&mut holder, &company.nit, 4).await;
    let invoices = resolution(&mut holder, &company.nit, 1).await;
    let neighbour_notes = resolution(&mut holder, &neighbour.nit, 4).await;
    sqlx::query("BEGIN")
        .execute(&mut holder)
        .await
        .expect("begin");
    for round in 0..30 {
        sqlx::query("UPDATE resolutions SET technical_key = ? WHERE id = ?")
            .bind(format!("k{round}"))
            .bind(notes)
            .execute(&mut holder)
            .await
            .expect("held note row");
    }
    let replaced = json!({"type_document_id": 4, "prefix": "NC", "from": 1, "to": 2000, "delete_all_type_resolutions": true});
    let server = app.clone();
    let token = company.token.clone();
    let request = tokio::spawn(async move {
        call(
            &server,
            "PUT",
            "/api/ubl2.1/config/resolution",
            Some(&token),
            Some(replaced),
        )
        .await
    });
    while !waiting_delete(&mut monitor).await {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sqlx::query("UPDATE resolutions SET technical_key = 'cruce' WHERE id IN (?, ?)")
        .bind(invoices)
        .bind(neighbour_notes)
        .execute(&mut holder)
        .await
        .expect("the holder survives the deadlock");
    sqlx::query("COMMIT")
        .execute(&mut holder)
        .await
        .expect("commit");
    let reply = request.await.expect("request task");
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let replaced_notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM resolutions r JOIN companies c ON c.id = r.company_id WHERE c.identification_number = ? AND r.type_document_id = 4 AND r.`to` = 2000")
        .bind(&company.nit)
        .fetch_one(&mut monitor)
        .await
        .expect("replaced resolution");
    assert_eq!(replaced_notes, 1);
    assert!(deadlocks(&mut monitor).await > before);
}
