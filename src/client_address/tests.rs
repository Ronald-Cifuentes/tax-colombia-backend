use std::net::{IpAddr, SocketAddr};

use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, HeaderValue};

use super::{TrustedProxies, resolve};

fn trusted(list: &str) -> TrustedProxies {
    list.parse().expect("valid trusted proxies")
}

fn address(text: &str) -> IpAddr {
    text.parse().expect("valid address")
}

fn forwarded(values: &[&[u8]]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_bytes(value).expect("header value"),
        );
    }
    headers
}

#[test]
fn trusted_proxies_are_addresses_or_ranges_separated_by_commas() {
    assert_eq!(trusted(""), TrustedProxies::default());
    assert_eq!(trusted(" , "), TrustedProxies::default());
    assert_eq!(
        trusted(" 10.0.0.0/8 ,192.168.1.10,2001:db8::/32 "),
        TrustedProxies(vec![
            "10.0.0.0/8".parse().expect("range"),
            "192.168.1.10/32".parse().expect("address"),
            "2001:db8::/32".parse().expect("range"),
        ])
    );
    assert!("10.0.0.0/33".parse::<TrustedProxies>().is_err());
    assert!("10.0.0.0/8,nginx".parse::<TrustedProxies>().is_err());
}

#[test]
fn an_untrusted_peer_cannot_spoof_its_address() {
    let headers = forwarded(&[b"203.0.113.7"]);
    assert_eq!(
        trusted("").client(address("198.51.100.4"), &headers),
        address("198.51.100.4")
    );
    assert_eq!(
        trusted("10.0.0.0/8").client(address("198.51.100.4"), &headers),
        address("198.51.100.4")
    );
    assert_eq!(
        trusted("10.0.0.0/8").client(address("::ffff:198.51.100.4"), &headers),
        address("198.51.100.4")
    );
}

#[test]
fn a_trusted_peer_names_the_first_untrusted_address_from_the_right() {
    let proxies = trusted("10.0.0.0/8");
    let peer = address("10.0.0.2");
    assert_eq!(
        proxies.client(peer, &forwarded(&[b"203.0.113.7"])),
        address("203.0.113.7")
    );
    assert_eq!(
        proxies.client(peer, &forwarded(&[b"198.51.100.1, 203.0.113.7, 10.0.0.5"])),
        address("203.0.113.7")
    );
    assert_eq!(
        proxies.client(
            peer,
            &forwarded(&[b"198.51.100.1", b"203.0.113.7,10.0.0.5"])
        ),
        address("203.0.113.7")
    );
    assert_eq!(
        proxies.client(peer, &forwarded(&[b"not an address, 203.0.113.7"])),
        address("203.0.113.7")
    );
    assert_eq!(
        proxies.client(peer, &forwarded(&[b"203.0.113.7:51234"])),
        address("203.0.113.7")
    );
}

#[test]
fn ipv6_and_mapped_ipv4_addresses_are_compared_canonically() {
    let proxies = trusted("2001:db8::/32,10.0.0.0/8");
    assert_eq!(
        proxies.client(
            address("2001:db8::10"),
            &forwarded(&[b"2a00:1450:4001::5, 2001:db8::20"])
        ),
        address("2a00:1450:4001::5")
    );
    assert_eq!(
        proxies.client(
            address("2001:db8::10"),
            &forwarded(&[b"[2a00:1450:4001::5]:443"])
        ),
        address("2a00:1450:4001::5")
    );
    assert_eq!(
        proxies.client(
            address("::ffff:10.0.0.2"),
            &forwarded(&[b"::ffff:203.0.113.7"])
        ),
        address("203.0.113.7")
    );
}

#[test]
fn missing_malformed_or_fully_trusted_chains_fall_back_to_the_peer() {
    let proxies = trusted("10.0.0.0/8");
    let peer = address("10.0.0.2");
    for values in [
        &[][..],
        &[&b""[..]][..],
        &[&b"203.0.113.7, garbage"[..]][..],
        &[&b"203.0.113.7,,10.0.0.5"[..]][..],
        &[&b"fe80::1%eth0"[..]][..],
        &[&b"203.0.113.7, \xff"[..]][..],
        &[&b"10.0.0.7, 10.0.0.5"[..]][..],
    ] {
        assert_eq!(proxies.client(peer, &forwarded(values)), peer, "{values:?}");
    }
}

#[test]
fn requests_resolve_through_their_connection() {
    let proxies = trusted("10.0.0.0/8");
    let mut request = Request::builder()
        .header("x-forwarded-for", "203.0.113.7")
        .body(Body::empty())
        .expect("request");
    assert_eq!(resolve(&request, &proxies), None);
    request.extensions_mut().insert(ConnectInfo(
        "10.0.0.2:41000".parse::<SocketAddr>().expect("socket"),
    ));
    assert_eq!(resolve(&request, &proxies), Some(address("203.0.113.7")));
}
