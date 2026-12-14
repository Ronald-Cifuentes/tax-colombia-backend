use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use crate::support::{application, call, operator_key, settings, status};

#[tokio::test]
async fn health_reports_a_reachable_database() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let reply = call(&app, "GET", "/health", None, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"status": "ok"}));
    assert!(reply.headers.contains_key("x-request-id"));
}

#[tokio::test]
async fn metrics_require_the_operator_key() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    assert_eq!(
        status(&app, "GET", "/metrics", None, None).await,
        StatusCode::UNAUTHORIZED
    );
    let reply = call(&app, "GET", "/metrics", Some(operator_key()), None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.text().contains("dian_http_responses_total"));
}

#[tokio::test]
async fn operator_routes_are_disabled_without_an_operator_key() {
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.operator_key = None;
    let app = application(configured).await;
    let reply = call(&app, "GET", "/metrics", Some(operator_key()), None).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.json(),
        json!({"code": 403, "status": false, "message": "Access to this route is disabled."})
    );
}

#[tokio::test]
async fn requests_beyond_the_quota_are_throttled() {
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.requests_per_minute = 1;
    let app = application(configured).await;
    let first = call(&app, "GET", "/api/ubl2.1/emailconfig", None, None).await;
    assert_eq!(
        first
            .headers
            .get("x-ratelimit-remaining")
            .map(|value| value.to_str().expect("ascii")),
        Some("0")
    );
    let second = call(&app, "GET", "/api/ubl2.1/emailconfig", None, None).await;
    assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(second.headers.contains_key("retry-after"));
    assert_eq!(second.json()["error"], "Too Many Attempts.");
}

#[tokio::test]
async fn oversized_bodies_are_rejected() {
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.body_limit = 64;
    let app = application(configured).await;
    let reply = call(
        &app,
        "POST",
        "/api/ubl2.1/config/900123456/8",
        Some(operator_key()),
        Some(json!({"padding": "x".repeat(200)})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn cors_allows_only_configured_origins() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    let allowed = axum::http::Request::builder()
        .method("OPTIONS")
        .uri("/api/ubl2.1/emailconfig")
        .header("origin", "https://admin.test")
        .header("access-control-request-method", "GET")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = tower::ServiceExt::oneshot(app.clone(), allowed)
        .await
        .expect("response");
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .map(|value| value.to_str().expect("ascii")),
        Some("https://admin.test")
    );
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-credentials")
            .map(|value| value.to_str().expect("ascii")),
        Some("true")
    );
    let denied = axum::http::Request::builder()
        .method("OPTIONS")
        .uri("/api/ubl2.1/emailconfig")
        .header("origin", "https://evil.test")
        .header("access-control-request-method", "GET")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = tower::ServiceExt::oneshot(app, denied)
        .await
        .expect("response");
    assert!(
        response
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
}

#[tokio::test]
async fn invalid_configuration_fails_at_startup() {
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.database_url = "postgres://not-mysql".to_owned();
    let failure = dian_server::platform(configured)
        .await
        .err()
        .expect("startup fails");
    assert_ne!(failure.to_string(), "");
    let mut unparsable = settings("http://127.0.0.1:9/dian");
    unparsable.database_url = "no es una url".to_owned();
    assert!(dian_server::platform(unparsable).await.is_err());
    let mut blocked = settings("http://127.0.0.1:9/dian");
    let file = crate::support::scratch_directory("blocked").join("archivo");
    std::fs::write(&file, b"x").expect("file");
    blocked.storage = file;
    assert!(
        dian_server::platform(blocked)
            .await
            .err()
            .expect("storage fails")
            .to_string()
            .starts_with("input/output")
    );
    let mut unreachable = settings("http://127.0.0.1:9/dian");
    unreachable.database_url = "mysql://127.0.0.1:1/none".to_owned();
    assert!(dian_server::platform(unreachable).await.is_err());
}

#[tokio::test]
async fn health_reports_an_unavailable_database() {
    let platform = dian_server::platform(settings("http://127.0.0.1:9/dian"))
        .await
        .expect("platform starts");
    platform.database.close().await;
    let app = dian_server::router(platform);
    let health = call(&app, "GET", "/health", None, None).await;
    assert_eq!(health.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(health.json(), serde_json::json!({"status": "unavailable"}));
}

#[tokio::test]
async fn the_server_binary_serves_until_terminated() {
    let invalid = std::process::Command::new(env!("CARGO_BIN_EXE_dian-server"))
        .env("MAIL_PORT", "smtp")
        .output()
        .expect("binary runs");
    assert!(!invalid.status.success());
    let storage = crate::support::scratch_directory("binary");
    let unreachable = std::process::Command::new(env!("CARGO_BIN_EXE_dian-server"))
        .env("SECRETS_KEY", crate::support::secrets_key())
        .env("DATABASE_URL", "mysql://127.0.0.1:1/none")
        .env("STORAGE_PATH", &storage)
        .output()
        .expect("binary runs");
    assert!(!unreachable.status.success());
    let secrets = crate::support::scratch_directory("secrets");
    let secrets_key = secrets.join("secrets_key");
    let database_url = secrets.join("database_url");
    std::fs::write(&secrets_key, format!("{}\n", crate::support::secrets_key()))
        .expect("secrets key file");
    std::fs::write(&database_url, crate::support::database_url()).expect("database URL file");
    let conflicting = std::process::Command::new(env!("CARGO_BIN_EXE_dian-server"))
        .env_remove("DATABASE_URL")
        .env("SECRETS_KEY", crate::support::secrets_key())
        .env("SECRETS_KEY_FILE", &secrets_key)
        .env("DATABASE_URL_FILE", &database_url)
        .output()
        .expect("binary runs");
    assert!(!conflicting.status.success());
    let printed = String::from_utf8_lossy(&conflicting.stdout);
    assert!(
        printed.contains("SECRETS_KEY and SECRETS_KEY_FILE are both set"),
        "{printed}"
    );
    assert!(!printed.contains(crate::support::secrets_key()));
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_dian-server"))
        .env("RUST_LOG", "info")
        .env_remove("SECRETS_KEY")
        .env_remove("DATABASE_URL")
        .env("SECRETS_KEY_FILE", &secrets_key)
        .env("DATABASE_URL_FILE", &database_url)
        .env("BIND_ADDRESS", "127.0.0.1:0")
        .env("STORAGE_PATH", &storage)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("server starts");
    let output = server.stdout.take().expect("server output");
    let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(output));
    let mut listening = String::new();
    while !listening.contains("dian-server listening") {
        listening = lines
            .next_line()
            .await
            .expect("readable output")
            .expect("listening log");
    }
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    let address = listening
        .split("\"address\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("bound address")
        .to_owned();
    let health = reqwest::get(format!("http://{address}/health"))
        .await
        .expect("health answers");
    assert_eq!(health.status(), 200);
    let throttled = reqwest::get(format!(
        "http://{address}/api/ubl2.1/listing?models=Country"
    ))
    .await
    .expect("listing answers");
    assert_eq!(throttled.status(), 200);
    assert!(throttled.headers().contains_key("x-ratelimit-limit"));
    let signalled = std::process::Command::new("kill")
        .arg("-TERM")
        .arg(server.id().expect("running server").to_string())
        .status()
        .expect("signal sent");
    assert!(signalled.success());
    assert!(server.wait().await.expect("server exits").success());
    let logs: Vec<std::path::PathBuf> = std::fs::read_dir(storage.join("logs"))
        .expect("log folder")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    let daily = logs
        .iter()
        .find(|path| path.extension().is_some_and(|extension| extension == "log"))
        .expect("daily log file");
    let written = std::fs::read_to_string(daily).expect("readable log");
    assert!(
        written.lines().any(|line| line.starts_with('[')
            && line.contains("dian_server.INFO: dian-server listening")),
        "{written}"
    );
}

#[tokio::test]
async fn unknown_routes_are_measured_by_their_path() {
    let app = application(settings("http://127.0.0.1:9/dian")).await;
    assert_eq!(
        status(&app, "GET", "/api/no-existe", None, None).await,
        StatusCode::NOT_FOUND
    );
}

async fn limited(app: &Router, peer: &str, forwarded: &str) -> bool {
    let mut request = Request::builder()
        .uri("/api/ubl2.1/emailconfig")
        .header("x-forwarded-for", forwarded)
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(peer.parse::<SocketAddr>().expect("peer")));
    let response = app.clone().oneshot(request).await.expect("response");
    response.status() == StatusCode::TOO_MANY_REQUESTS
}

#[tokio::test]
async fn forwarded_addresses_count_only_behind_trusted_proxies() {
    let mut configured = settings("http://127.0.0.1:9/dian");
    configured.requests_per_minute = 1;
    configured.trusted_proxies = "10.0.0.0/8".parse().expect("trusted proxies");
    let app = application(configured).await;
    assert!(!limited(&app, "10.0.0.2:5000", "203.0.113.7").await);
    assert!(!limited(&app, "10.0.0.2:5000", "198.51.100.1, 203.0.113.8").await);
    assert!(limited(&app, "10.0.0.3:5000", "203.0.113.7").await);
    assert!(!limited(&app, "198.51.100.4:5000", "203.0.113.9").await);
    assert!(limited(&app, "198.51.100.4:5000", "203.0.113.10").await);
}
