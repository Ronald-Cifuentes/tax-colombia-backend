use std::fmt;
use std::path::Path;

use tracing::{Event, Level, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::colombian_time;

const RETAINED_FILES: usize = 15;

pub struct Laravel;

impl<S, N> FormatEvent<S, N> for Laravel
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let level = match *event.metadata().level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARNING",
            Level::INFO => "INFO",
            _ => "DEBUG",
        };
        let mut fields = String::new();
        context
            .field_format()
            .format_fields(Writer::new(&mut fields), event)?;
        let now = colombian_time::now().format("%Y-%m-%d %H:%M:%S");
        writeln!(writer, "[{now}] dian_server.{level}: {fields}")
    }
}

fn filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())
}

fn daily(storage: &Path) -> Option<RollingFileAppender> {
    let builder = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("dian-server")
        .filename_suffix("log");
    builder
        .max_log_files(RETAINED_FILES)
        .build(storage.join("logs"))
        .ok()
}

pub fn install(storage: Option<&Path>) -> Option<WorkerGuard> {
    let (writer, guard) = storage
        .and_then(daily)
        .map(tracing_appender::non_blocking)
        .unzip();
    let files = writer.map(|writer| {
        tracing_subscriber::fmt::layer()
            .event_format(Laravel)
            .with_writer(writer)
            .with_filter(filter())
    });
    let stdout = tracing_subscriber::fmt::layer()
        .json()
        .with_filter(filter());
    tracing_subscriber::registry()
        .with(stdout)
        .with(files)
        .init();
    guard
}
