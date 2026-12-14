use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;

use super::Metrics;

#[test]
fn metrics_expose_golden_signals_in_prometheus_text() {
    let metrics = Metrics::default();
    metrics.record(StatusCode::OK, Duration::from_millis(3));
    metrics.record(StatusCode::INTERNAL_SERVER_ERROR, Duration::from_secs(2));
    metrics.record(
        StatusCode::from_u16(999).expect("status"),
        Duration::from_millis(1500),
    );
    let text = metrics.exposition();
    assert!(text.contains("dian_http_requests_in_flight 0"));
    assert!(text.contains("dian_http_responses_total{class=\"2xx\"} 1"));
    assert!(text.contains("dian_http_responses_total{class=\"5xx\"} 2"));
    assert!(text.contains("dian_http_request_duration_seconds_bucket{le=\"0.005\"} 1"));
    assert!(text.contains("dian_http_request_duration_seconds_bucket{le=\"5\"} 3"));
    assert!(text.contains("dian_http_request_duration_seconds_bucket{le=\"+Inf\"} 3"));
    assert!(text.contains("dian_http_request_duration_seconds_sum 3.503000"));
    assert!(text.contains("dian_http_request_duration_seconds_count 3"));
}

#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("captured lock")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_server_writes_logs_the_viewer_reads_like_laravel_logs() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .event_format(super::log_files::Laravel)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!(campo = 7, "fallo grave");
        tracing::warn!("aviso");
        tracing::info!("listo");
        tracing::debug!("detalle");
        tracing::trace!("rastro");
    });
    let text =
        String::from_utf8(captured.0.lock().expect("captured lock").clone()).expect("utf-8 logs");
    assert!(
        text.lines()
            .all(|line| line.starts_with('[') && line.contains("] dian_server.")),
        "{text}"
    );
    let parsed = crate::administration::logbook::entries(&text);
    let levels: Vec<(String, String)> = parsed
        .iter()
        .map(|entry| {
            (
                entry["level"].as_str().unwrap_or_default().to_owned(),
                entry["level_class"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let expected = [
        ("debug", "info"),
        ("debug", "info"),
        ("info", "info"),
        ("warning", "warning"),
        ("error", "danger"),
    ];
    assert_eq!(
        levels,
        expected.map(|(level, class)| (level.to_owned(), class.to_owned()))
    );
    assert_eq!(
        (parsed[4]["context"].clone(), parsed[4]["text"].clone()),
        (json!("dian_server"), json!("fallo grave campo=7"))
    );
}
