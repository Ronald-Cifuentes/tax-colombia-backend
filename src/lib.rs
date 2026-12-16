mod access;
mod administration;
mod administrators;
mod api;
mod catalogs;
mod client_address;
mod colombian_time;
mod companies;
mod customers;
mod dian_gateway;
mod directory;
mod documents;
mod downloads;
mod events;
mod exchange_rates;
mod imports;
mod information;
mod inquiries;
mod mail;
mod observability;
mod outbound;
mod payroll;
mod plans;
mod portals;
mod purchases;
mod records;
mod rut;
mod schema;
mod scraping;
mod secrets;
mod settings;
mod storage;
mod throttling;
mod unregistered;
mod validation;
mod webhooks;
mod whatsapp;
mod xml;

use std::process::ExitCode;

pub use api::{Platform, Startup, platform, router};
pub use client_address::TrustedProxies;
pub use secrets::SecretKey;
pub use settings::{DianEndpoints, DocumentPolicy, MailDefaults, Settings};

pub async fn serve(
    settings: Settings,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Startup> {
    let address = settings.address;
    let application = router(platform(settings).await?);
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(address = %listener.local_addr()?, "dian-server listening");
    Ok(axum::serve(
        listener,
        application.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?)
}

pub async fn run() -> ExitCode {
    let settings = Settings::from_environment();
    let _guard = observability::install(
        settings
            .as_ref()
            .ok()
            .map(|settings| settings.storage.as_path()),
    );
    let outcome = match settings {
        Ok(settings) => serve(settings, terminated())
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "dian-server stopped");
            ExitCode::FAILURE
        }
    }
}

async fn terminated() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler installs");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
