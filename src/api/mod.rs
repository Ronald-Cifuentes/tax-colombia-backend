use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, HeaderValue, Method, header};
use sqlx::MySqlPool;
use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::secrets::Vault;
use crate::settings::Settings;
use crate::storage::Storage;
use crate::{
    access, administration, administrators, catalogs, companies, customers, dian_gateway,
    directory, documents, downloads, events, exchange_rates, imports, information, inquiries, mail,
    observability, payroll, plans, purchases, schema, throttling, unregistered, webhooks, whatsapp,
};

mod failure;
mod json;
mod upload;

#[cfg(test)]
mod tests;

pub use failure::{Failure, retried};
pub use json::{Body, reply_json};
pub use upload::Upload;

const REQUEST_TIMEOUT: Duration = Duration::from_mins(3);
const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone)]
pub struct Platform {
    pub database: MySqlPool,
    pub settings: Arc<Settings>,
    pub storage: Storage,
    pub dian: dian_gateway::Gateway,
    pub mail: mail::Mailer,
    pub throttle: Arc<throttling::Throttle>,
    pub metrics: Arc<observability::Metrics>,
    pub webhooks: webhooks::Dispatcher,
    pub vault: Arc<Vault>,
}

#[derive(Debug)]
pub struct Startup(pub String);

impl std::fmt::Display for Startup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Startup {}

impl From<sqlx::Error> for Startup {
    fn from(error: sqlx::Error) -> Self {
        Self(format!("database: {error}"))
    }
}

impl From<std::io::Error> for Startup {
    fn from(error: std::io::Error) -> Self {
        Self(format!("input/output: {error}"))
    }
}

pub async fn platform(settings: Settings) -> Result<Platform, Startup> {
    let options: MySqlConnectOptions = settings.database_url.parse()?;
    let database = MySqlPoolOptions::new()
        .max_connections(32)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options.timezone(None))
        .await?;
    schema::prepare(&database).await?;
    let storage = Storage::open(&settings.storage).await?;
    let settings = Arc::new(settings);
    let vault = Arc::new(Vault::new(settings.secrets_key));
    let webhooks =
        webhooks::Dispatcher::start(database.clone(), settings.private_targets, vault.clone());
    Ok(Platform {
        dian: dian_gateway::Gateway::default(),
        mail: mail::Mailer::new(settings.mail.clone(), settings.private_targets),
        throttle: Arc::new(throttling::Throttle::new(settings.requests_per_minute)),
        metrics: Arc::new(observability::Metrics::default()),
        database,
        settings,
        storage,
        webhooks,
        vault,
    })
}

pub fn router(platform: Platform) -> Router {
    let body_limit = platform.settings.body_limit;
    let cors = cors(&platform.settings.cors_origins);
    Router::new()
        .merge(observability::routes())
        .nest(
            "/api",
            Router::new()
                .merge(companies::routes())
                .merge(plans::routes())
                .merge(administrators::routes())
                .merge(catalogs::routes())
                .merge(customers::routes())
                .merge(exchange_rates::routes())
                .merge(whatsapp::routes())
                .merge(documents::routes())
                .merge(downloads::routes())
                .merge(inquiries::routes())
                .merge(events::routes())
                .merge(purchases::routes())
                .merge(information::routes())
                .merge(imports::routes())
                .merge(payroll::routes())
                .merge(unregistered::routes())
                .merge(mail::routes())
                .merge(directory::routes())
                .merge(webhooks::routes())
                .layer(axum::middleware::from_fn(access::announce_rotation))
                .layer(axum::middleware::from_fn_with_state(
                    platform.clone(),
                    throttling::guard,
                )),
        )
        .nest(
            "/admin-api",
            administration::routes().layer(axum::middleware::from_fn_with_state(
                platform.clone(),
                throttling::guard,
            )),
        )
        .layer(axum::middleware::from_fn_with_state(
            platform.clone(),
            observability::measure,
        ))
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(RequestBodyLimitLayer::new(body_limit))
        .layer(cors)
        .layer(TimeoutLayer::with_status_code(
            axum::http::StatusCode::GATEWAY_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(TraceLayer::new_for_http().make_span_with(observability::span))
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
        .with_state(platform)
}

fn cors(origins: &[String]) -> CorsLayer {
    let allowed: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            HeaderName::from_static("x-requested-with"),
        ])
        .allow_credentials(true)
        .expose_headers([REQUEST_ID, HeaderName::from_static(access::ROTATED_TOKEN)])
}
