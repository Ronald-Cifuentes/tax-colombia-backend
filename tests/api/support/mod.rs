use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dian_server::{DianEndpoints, DocumentPolicy, MailDefaults, Settings, TrustedProxies};
use dian_test_credentials::random_secret;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::Connection;
use tower::ServiceExt;

pub mod fake_dian;
pub mod fake_smtp;

const CONTAINER: &str = "dian-server-tests-mariadb-11.8.10";
const IMAGE: &str =
    "mariadb:11.8.10@sha256:f9c8e1499321d4fef75cd16828bfa6e64a108710ab50c27a27e27812f22afc24";
const STALE_AFTER: Duration = Duration::from_hours(6);
const TEST_DATABASES: &str =
    "SELECT schema_name FROM information_schema.schemata WHERE schema_name LIKE 'dian\\_test\\_%'";
const PLATFORM_ADMINISTRATOR: &str = "INSERT INTO users (id, name, email, password, \
     created_at, updated_at) VALUES (1, 'Administrador', ?, ?, NOW(), NOW())";
pub const ADMIN_EMAIL: &str = "admin@dian.test";
pub const ACCEPTED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/send-bill-sync-accepted.xml"
));
pub const REJECTED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/send-bill-sync-rejected.xml"
));
pub const TEST_SET: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/send-test-set-async.xml"
));

static DATABASE: OnceLock<String> = OnceLock::new();
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct LaravelPassword {
    pub plain: String,
    pub hash: String,
}

impl LaravelPassword {
    fn generated() -> Self {
        let plain = random_secret();
        let hash = bcrypt::hash_with_result(&plain, 4)
            .expect("bcrypt hash")
            .format_for_version(bcrypt::Version::TwoY);
        Self { plain, hash }
    }
}

static OPERATOR_KEY: LazyLock<String> = LazyLock::new(random_secret);
static SECRETS_KEY: LazyLock<String> = LazyLock::new(random_secret);
static ADMINISTRATOR: LazyLock<LaravelPassword> = LazyLock::new(LaravelPassword::generated);
static LEGACY: LazyLock<LaravelPassword> = LazyLock::new(LaravelPassword::generated);

pub fn operator_key() -> &'static str {
    &OPERATOR_KEY
}

pub fn secrets_key() -> &'static str {
    &SECRETS_KEY
}

pub fn admin_password() -> &'static str {
    &ADMINISTRATOR.plain
}

pub fn legacy_password() -> &'static LaravelPassword {
    &LEGACY
}

fn docker(arguments: &[&str]) -> Option<String> {
    let output = Command::new("docker").args(arguments).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn server_address() -> String {
    if let Ok(url) = std::env::var("DIAN_SERVER_TEST_MYSQL") {
        return url;
    }
    if docker(&["inspect", "--format", "{{.State.Running}}", CONTAINER]).as_deref() != Some("true")
    {
        let _ = docker(&["rm", "-f", "-v", CONTAINER]);
        docker(&[
            "run",
            "-d",
            "--name",
            CONTAINER,
            "--user",
            "999:999",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges:true",
            "--memory",
            "2g",
            "--cpus",
            "2",
            "--pids-limit",
            "256",
            "--tmpfs",
            "/var/lib/mysql:uid=999,gid=999",
            "--tmpfs",
            "/run/mysqld:uid=999,gid=999",
            "--tmpfs",
            "/tmp:uid=999,gid=999",
            "-p",
            "127.0.0.1::3306",
            "-e",
            "MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1",
            IMAGE,
            "--character-set-server=utf8mb4",
            "--collation-server=utf8mb4_unicode_ci",
        ]);
    }
    let port =
        docker(&["port", CONTAINER, "3306/tcp"]).expect("the test database publishes its port");
    let address: SocketAddr = port
        .lines()
        .next()
        .expect("a published address")
        .parse()
        .expect("a socket address");
    let deadline = Instant::now() + Duration::from_secs(120);
    while TcpStream::connect(address).is_err() {
        assert!(Instant::now() < deadline, "the test database did not start");
        std::thread::sleep(Duration::from_millis(500));
    }
    format!("mysql://root@{address}")
}

pub fn database_url() -> String {
    DATABASE
        .get_or_init(|| {
            let server = server_address();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let name = format!("dian_test_{}_{nanos}", std::process::id());
            let creation = server.clone();
            let statement =
                format!("CREATE DATABASE {name} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci");
            let url = format!("{server}/{name}");
            let prepared = url.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a runtime");
                runtime.block_on(async move {
                    let deadline = Instant::now() + Duration::from_secs(120);
                    loop {
                        match sqlx::MySqlConnection::connect(&creation).await {
                            Ok(mut connection) => {
                                let stale: Vec<String> = sqlx::query_scalar(TEST_DATABASES)
                                    .fetch_all(&mut connection)
                                    .await
                                    .expect("test databases listed");
                                let cutoff = nanos.saturating_sub(STALE_AFTER.as_nanos());
                                let abandoned = stale.into_iter().filter(|name| {
                                    name.rsplit('_')
                                        .next()
                                        .and_then(|created| created.parse::<u128>().ok())
                                        .is_some_and(|created| created < cutoff)
                                });
                                for name in abandoned {
                                    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                                        "DROP DATABASE IF EXISTS `{name}`"
                                    )))
                                    .execute(&mut connection)
                                    .await
                                    .expect("stale database dropped");
                                }
                                sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
                                    .execute(&mut connection)
                                    .await
                                    .expect("database created");
                                break;
                            }
                            Err(error) => {
                                assert!(
                                    Instant::now() < deadline,
                                    "the test database refused connections: {error}"
                                );
                                tokio::time::sleep(Duration::from_millis(500)).await;
                            }
                        }
                    }
                    let platform = dian_server::platform(settings_with(
                        prepared.clone(),
                        "http://127.0.0.1:9/dian",
                    ))
                    .await
                    .expect("schema prepared");
                    sqlx::query(PLATFORM_ADMINISTRATOR)
                        .bind(ADMIN_EMAIL)
                        .bind(&ADMINISTRATOR.hash)
                        .execute(&platform.database)
                        .await
                        .expect("platform administrator");
                });
            })
            .join()
            .expect("database setup thread");
            url
        })
        .clone()
}

pub fn scratch_directory(label: &str) -> PathBuf {
    let unique = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "dian-server-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("scratch directory");
    path
}

pub fn settings(dian: &str) -> Settings {
    settings_with(database_url(), dian)
}

pub fn settings_with(database_url: String, dian: &str) -> Settings {
    Settings {
        address: "127.0.0.1:0".parse().expect("address"),
        database_url,
        storage: scratch_directory("storage"),
        public_url: "http://api.test".to_owned(),
        operator_key: Some(operator_key().to_owned()),
        registration: true,
        public_download: true,
        dian: DianEndpoints {
            production: dian.to_owned(),
            habilitation: dian.to_owned(),
            website: dian
                .trim_end_matches("/WcfDianCustomerServices.svc")
                .to_owned(),
            catalog_production: dian
                .trim_end_matches("/WcfDianCustomerServices.svc")
                .to_owned(),
            catalog_habilitation: dian
                .trim_end_matches("/WcfDianCustomerServices.svc")
                .to_owned(),
        },
        mail: MailDefaults::default(),
        documents: DocumentPolicy {
            validate_before_sending: false,
            save_response: false,
            send_customer_credentials: true,
        },
        cors_origins: vec!["https://admin.test".to_owned()],
        body_limit: 4 * 1024 * 1024,
        requests_per_minute: 10_000,
        trusted_proxies: TrustedProxies::default(),
        private_targets: true,
        company_directory: format!(
            "{}/directory",
            dian.trim_end_matches("/WcfDianCustomerServices.svc")
        ),
        secrets_key: secrets_key().parse().expect("test secrets key"),
        pdftotext: Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rut/pdftotext"
        ))),
    }
}

pub async fn application(settings: Settings) -> Router {
    dian_server::router(
        dian_server::platform(settings)
            .await
            .expect("platform starts"),
    )
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "JSON body ({error}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub async fn call(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("accept", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

pub fn nit() -> String {
    let unique = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    format!(
        "9{:08}",
        (nanos / 1000 + u128::from(unique) * 7919 + u128::from(std::process::id())) % 100_000_000
    )
}

pub fn check_digit(nit: &str) -> u32 {
    const WEIGHTS: [u32; 15] = [3, 7, 13, 17, 19, 23, 29, 37, 41, 43, 47, 53, 59, 67, 71];
    let sum: u32 = nit
        .bytes()
        .rev()
        .zip(WEIGHTS)
        .map(|(byte, weight)| u32::from(byte - b'0') * weight)
        .sum();
    match sum % 11 {
        remainder @ (0 | 1) => remainder,
        remainder => 11 - remainder,
    }
}

pub fn company_body(email: &str) -> Value {
    serde_json::json!({
        "type_document_identification_id": 6,
        "type_organization_id": 1,
        "type_regime_id": 1,
        "type_liability_id": 14,
        "business_name": "EMPRESA DE PRUEBAS SAS",
        "merchant_registration": "0000000-00",
        "municipality_id": 820,
        "address": "CALLE 1 # 2-3",
        "phone": "3001234567",
        "type_liability_ids": [14],
        "email": email,
    })
}

pub struct Company {
    pub nit: String,
    pub dv: u32,
    pub token: String,
    pub email: String,
    pub password: String,
}

pub async fn register(app: &Router) -> Company {
    let nit = nit();
    let dv = check_digit(&nit);
    let email = format!("{nit}@empresa.test");
    let reply = call(
        app,
        "POST",
        &format!("/api/ubl2.1/config/{nit}/{dv}"),
        Some(operator_key()),
        Some(company_body(&email)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let issued = reply.json();
    let token = issued["token"].as_str().expect("issued token").to_owned();
    let password = issued["password"]
        .as_str()
        .expect("issued password")
        .to_owned();
    Company {
        nit,
        dv,
        token,
        email,
        password,
    }
}

pub fn invoice(number: u64) -> Value {
    let mut body: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/invoice.json"
    )))
    .expect("invoice fixture");
    body["number"] = json!(number);
    body
}

pub fn certificate() -> String {
    STANDARD.encode(&dian_test_credentials::modern().pkcs12)
}

pub fn certificate_password() -> &'static str {
    &dian_test_credentials::modern().password
}

pub async fn configure(app: &Router, company: &Company) {
    let token = Some(company.token.as_str());
    let steps = [
        (
            "PUT",
            "/api/ubl2.1/config/software",
            json!({"id": "a3b1c2d4-0000-4000-8000-000000000001", "pin": "12345"}),
        ),
        (
            "PUT",
            "/api/ubl2.1/config/certificate",
            json!({"certificate": certificate(), "password": certificate_password()}),
        ),
        (
            "PUT",
            "/api/ubl2.1/config/resolution",
            json!({
                "type_document_id": 1, "prefix": "SETP", "resolution": "18760000001",
                "resolution_date": "2019-01-19",
                "technical_key": "fc8eac422eba16e22ffd8c6f94b3f40a6e38162c",
                "from": 990_000_000, "to": 995_000_000,
                "date_from": "2019-01-19", "date_to": "2030-01-19"
            }),
        ),
        (
            "PUT",
            "/api/ubl2.1/config/resolution",
            json!({"type_document_id": 4, "prefix": "NC", "from": 1, "to": 1000}),
        ),
    ];
    for (method, path, body) in steps {
        let reply = call(app, method, path, token, Some(body)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.text());
    }
}

pub fn status_answer(message: &str, key: &str, file_name: &str) -> String {
    let encoded = ACCEPTED
        .split("XmlBase64Bytes>")
        .nth(1)
        .and_then(|rest| rest.split('<').next())
        .expect("application response");
    format!(
        "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\"><s:Body>\
         <GetStatusResponse xmlns=\"http://wcf.dian.colombia\">\
         <GetStatusResult xmlns:b=\"http://schemas.datacontract.org/2004/07/DianResponse\" \
         xmlns:i=\"http://www.w3.org/2001/XMLSchema-instance\">\
         <b:ErrorMessage/><b:IsValid>true</b:IsValid><b:StatusCode>00</b:StatusCode>\
         <b:StatusDescription>Procesado Correctamente.</b:StatusDescription>\
         <b:StatusMessage>{message}</b:StatusMessage>\
         <b:XmlBase64Bytes>{encoded}</b:XmlBase64Bytes>\
         <b:XmlDocumentKey>{key}</b:XmlDocumentKey><b:XmlFileName>{file_name}</b:XmlFileName>\
         </GetStatusResult></GetStatusResponse></s:Body></s:Envelope>"
    )
}

pub fn dian_file_name(prefix: &str, nit: &str, counter: u64) -> String {
    let year = (chrono::Utc::now() - chrono::TimeDelta::hours(5)).format("%y");
    format!("{prefix}{nit:0>10}000{year}{counter:08}")
}

pub fn attached_document(customer: &str) -> String {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/attached-document.xml"
    ))
    .replace("900123456", customer)
}

pub fn xml_by_key(document: &str) -> String {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/get-xml-by-document-key.xml"
    ))
    .replace("PEludm9pY2UvPg==", &STANDARD.encode(document))
}

pub fn answer_as(operation: &str, valid: bool) -> String {
    let answer = ACCEPTED.replace("SendBillSync", operation);
    if valid {
        answer
    } else {
        answer.replace("<b:IsValid>true", "<b:IsValid>false")
    }
}

pub async fn call_raw(app: &Router, path: &str, content_type: &str, body: Vec<u8>) -> Reply {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", content_type)
        .body(Body::from(body))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

pub async fn admin_call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: &str,
    body: Option<Value>,
) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("accept", "application/json")
        .header("x-requested-with", "XMLHttpRequest")
        .header("cookie", cookie);
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

pub async fn sign_in(app: &Router, email: &str, password: &str) -> String {
    let reply = admin_call(
        app,
        "POST",
        "/admin-api/session",
        "",
        Some(json!({"email": email, "password": password})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let cookie = reply.headers["set-cookie"]
        .to_str()
        .expect("session cookie");
    cookie.split(';').next().expect("cookie pair").to_owned()
}

pub async fn admin_upload(
    app: &Router,
    path: &str,
    cookie: &str,
    file_name: &str,
    bytes: &[u8],
) -> Reply {
    let boundary = "dian-boundary";
    let mut body =
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nx\r\n")
            .into_bytes();
    if !file_name.is_empty() {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
                 filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header("accept", "application/json")
        .header("x-requested-with", "XMLHttpRequest")
        .header("cookie", cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

pub async fn execute(statement: &str, values: &[&str]) {
    let mut database = <sqlx::MySqlConnection as sqlx::Connection>::connect(&database_url())
        .await
        .expect("test database");
    let mut query = sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()));
    for value in values {
        query = query.bind(*value);
    }
    query.execute(&mut database).await.expect("statement");
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = std::fmt::Write::write_fmt(&mut text, format_args!("{byte:02x}"));
            text
        })
}

pub async fn post(app: &Router, path: &str, token: Option<&str>, body: Value) -> Value {
    call(app, "POST", path, token, Some(body)).await.json()
}

pub async fn get(app: &Router, path: &str, token: Option<&str>) -> Value {
    call(app, "GET", path, token, None).await.json()
}

pub async fn status(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> StatusCode {
    call(app, method, path, token, body).await.status
}
