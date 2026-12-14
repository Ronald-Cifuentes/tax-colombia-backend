use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::{Client, Url};

#[cfg(test)]
mod tests;

#[must_use]
pub fn routable(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation())
        }
        IpAddr::V6(v6) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local())
        }
    }
}

pub async fn address(host: &str, port: u16, private_targets: bool) -> Result<SocketAddr, String> {
    tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| error.to_string())?
        .find(|candidate| private_targets || routable(candidate.ip()))
        .ok_or_else(|| "host does not resolve to a public address".to_owned())
}

pub async fn bounded_text(mut response: reqwest::Response, limit: usize) -> Result<String, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if body.len() + chunk.len() > limit {
            return Err(format!("response exceeds {limit} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

pub async fn client(
    url: &str,
    private_targets: bool,
    timeout: Duration,
) -> Result<(Client, Url), String> {
    let url = Url::parse(url).map_err(|error| error.to_string())?;
    let host = url.host_str().ok_or("URL has no host")?.to_owned();
    let port = url.port_or_known_default().ok_or("URL has no port")?;
    let address = address(&host, port, private_targets).await?;
    let client = Client::builder()
        .resolve(&host, address)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .expect("an HTTP client with a TLS provider builds");
    Ok((client, url))
}
