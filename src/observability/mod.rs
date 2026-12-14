use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;
use tracing::Span;

use crate::access::Operator;
use crate::api::Platform;

mod log_files;
#[cfg(test)]
mod tests;

pub use log_files::install;

const BUCKETS: [(u64, &str); 10] = [
    (5_000, "0.005"),
    (10_000, "0.01"),
    (25_000, "0.025"),
    (50_000, "0.05"),
    (100_000, "0.1"),
    (250_000, "0.25"),
    (500_000, "0.5"),
    (1_000_000, "1"),
    (5_000_000, "5"),
    (30_000_000, "30"),
];

#[derive(Debug, Default)]
pub struct Metrics {
    in_flight: AtomicU64,
    responses: [AtomicU64; 5],
    buckets: [AtomicU64; BUCKETS.len()],
    count: AtomicU64,
    total_micros: AtomicU64,
}

impl Metrics {
    fn record(&self, status: StatusCode, elapsed: Duration) {
        let class = usize::from(status.as_u16() / 100).clamp(1, 5) - 1;
        let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        self.responses[class].fetch_add(1, Ordering::Relaxed);
        for (bucket, (limit, _)) in self.buckets.iter().zip(BUCKETS) {
            if micros <= limit {
                bucket.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total_micros.fetch_add(micros, Ordering::Relaxed);
    }

    #[must_use]
    pub fn exposition(&self) -> String {
        let mut text = String::from("# TYPE dian_http_requests_in_flight gauge\n");
        let _ = writeln!(
            text,
            "dian_http_requests_in_flight {}",
            self.in_flight.load(Ordering::Relaxed)
        );
        text.push_str("# TYPE dian_http_responses_total counter\n");
        for (index, counter) in self.responses.iter().enumerate() {
            let _ = writeln!(
                text,
                "dian_http_responses_total{{class=\"{}xx\"}} {}",
                index + 1,
                counter.load(Ordering::Relaxed)
            );
        }
        text.push_str("# TYPE dian_http_request_duration_seconds histogram\n");
        for (bucket, (_, label)) in self.buckets.iter().zip(BUCKETS) {
            let _ = writeln!(
                text,
                "dian_http_request_duration_seconds_bucket{{le=\"{label}\"}} {}",
                bucket.load(Ordering::Relaxed)
            );
        }
        let count = self.count.load(Ordering::Relaxed);
        let _ = writeln!(
            text,
            "dian_http_request_duration_seconds_bucket{{le=\"+Inf\"}} {count}"
        );
        let micros = self.total_micros.load(Ordering::Relaxed);
        let _ = writeln!(
            text,
            "dian_http_request_duration_seconds_sum {}.{:06}",
            micros / 1_000_000,
            micros % 1_000_000
        );
        let _ = writeln!(text, "dian_http_request_duration_seconds_count {count}");
        text
    }
}

pub fn span(request: &Request) -> Span {
    let path = request.extensions().get::<MatchedPath>().map_or_else(
        || request.uri().path().to_owned(),
        |matched| matched.as_str().to_owned(),
    );
    let id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    tracing::info_span!("request", method = %request.method(), path, request_id = id)
}

pub async fn measure(State(platform): State<Platform>, request: Request, next: Next) -> Response {
    let started = Instant::now();
    platform.metrics.in_flight.fetch_add(1, Ordering::Relaxed);
    let response = next.run(request).await;
    platform.metrics.in_flight.fetch_sub(1, Ordering::Relaxed);
    platform
        .metrics
        .record(response.status(), started.elapsed());
    response
}

async fn health(State(platform): State<Platform>) -> Response {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&platform.database)
        .await
    {
        Ok(_) => axum::Json(json!({"status": "ok"})).into_response(),
        Err(error) => {
            tracing::error!(%error, "health check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(json!({"status": "unavailable"})),
            )
                .into_response()
        }
    }
}

async fn metrics(State(platform): State<Platform>, _: Operator) -> String {
    platform.metrics.exposition()
}

pub fn routes() -> Router<Platform> {
    Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics))
}
