use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::api::{Failure, Platform};
use crate::client_address;

#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_mins(1);
const TRACKED_CLIENTS: usize = 10_000;

#[derive(Debug)]
pub struct Throttle {
    limit: u32,
    windows: Mutex<HashMap<String, (Instant, u32)>>,
}

pub enum Verdict {
    Allowed { remaining: u32 },
    Limited { retry_after: u64 },
}

impl Throttle {
    #[must_use]
    pub fn new(limit: u32) -> Self {
        Self {
            limit,
            windows: Mutex::new(HashMap::new()),
        }
    }

    pub fn admit(&self, client: &str, now: Instant) -> Verdict {
        let mut windows = self
            .windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if windows.len() >= TRACKED_CLIENTS {
            windows.retain(|_, (started, _)| now.duration_since(*started) < WINDOW);
        }
        let (started, used) = windows.entry(client.to_owned()).or_insert((now, 0));
        if now.duration_since(*started) >= WINDOW {
            *started = now;
            *used = 0;
        }
        if *used >= self.limit {
            return Verdict::Limited {
                retry_after: WINDOW
                    .saturating_sub(now.duration_since(*started))
                    .as_secs()
                    .max(1),
            };
        }
        *used += 1;
        Verdict::Allowed {
            remaining: self.limit - *used,
        }
    }

    #[must_use]
    pub fn limit(&self) -> u32 {
        self.limit
    }
}

pub async fn guard(State(platform): State<Platform>, request: Request, next: Next) -> Response {
    let client = client_address::resolve(&request, &platform.settings.trusted_proxies)
        .map_or_else(String::new, |address| address.to_string());
    match platform.throttle.admit(&client, Instant::now()) {
        Verdict::Limited { retry_after } => Failure::TooManyRequests(retry_after).into_response(),
        Verdict::Allowed { remaining } => {
            let mut response = next.run(request).await;
            let headers = response.headers_mut();
            headers.insert(
                "x-ratelimit-limit",
                HeaderValue::from(platform.throttle.limit()),
            );
            headers.insert("x-ratelimit-remaining", HeaderValue::from(remaining));
            response
        }
    }
}
