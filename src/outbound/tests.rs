use std::net::IpAddr;
use std::time::Duration;

use super::{client, routable};

#[test]
fn private_addresses_are_not_routable_targets() {
    for private in [
        "127.0.0.1",
        "10.1.2.3",
        "192.168.0.10",
        "169.254.169.254",
        "0.0.0.0",
        "255.255.255.255",
        "192.0.2.1",
        "::1",
        "::",
        "fd00::1",
        "fe80::1",
    ] {
        assert!(
            !routable(private.parse::<IpAddr>().expect("address")),
            "{private}"
        );
    }
    for public in ["8.8.8.8", "2606:4700:4700::1111"] {
        assert!(
            routable(public.parse::<IpAddr>().expect("address")),
            "{public}"
        );
    }
}

#[tokio::test]
async fn clients_are_pinned_to_vetted_addresses() {
    let timeout = Duration::from_secs(1);
    assert!(client("not a url", true, timeout).await.is_err());
    assert!(
        client("mailto:someone@example.com", true, timeout)
            .await
            .is_err()
    );
    assert!(
        client("unknown://host.example", true, timeout)
            .await
            .is_err()
    );
    assert_eq!(
        client("http://127.0.0.1:9/x", false, timeout)
            .await
            .err()
            .as_deref(),
        Some("host does not resolve to a public address")
    );
    assert!(client("http://host.invalid/", true, timeout).await.is_err());
    let (_, url) = client("http://127.0.0.1:9/hook", true, timeout)
        .await
        .expect("private targets allowed");
    assert_eq!(url.path(), "/hook");
}

#[tokio::test]
async fn bounded_text_rejects_oversized_bodies() {
    let small = reqwest::Response::from(axum::http::Response::new("hola"));
    assert_eq!(
        super::bounded_text(small, 4).await.expect("within limit"),
        "hola"
    );
    let large = reqwest::Response::from(axum::http::Response::new("hola mundo"));
    assert!(super::bounded_text(large, 4).await.is_err());
}

#[tokio::test]
async fn interrupted_bodies_are_errors() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("connection");
        let mut request = [0_u8; 1024];
        let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut request).await;
        let _ = tokio::io::AsyncWriteExt::write_all(
            &mut socket,
            b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nincompleto",
        )
        .await;
    });
    let response = reqwest::get(format!("http://{address}/"))
        .await
        .expect("headers arrive");
    assert!(super::bounded_text(response, 1024).await.is_err());
}
