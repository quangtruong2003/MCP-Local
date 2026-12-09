//! Public Funnel health verification: constructs the capability-scoped health
//! URL, probes it through the public tunnel with bounded retries, and reports
//! errors that never echo the capability token or its URL path.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

/// Marker header the bridge must return on the public health endpoint.
const HEALTH_MARKER_HEADER: &str = "x-mcp-bridge-health";

/// Timeout for the initial unpinned probe using system DNS. Kept short so a
/// stalled MagicDNS CGNAT (`100.64.0.0/10`) or broken IPv6 path hands off to
/// the global-IP pinned client quickly.
const DIRECT_REQUEST_TIMEOUT_SECS: u64 = 3;

/// Per-attempt timeout for pinned/retry public health probes and passive
/// monitoring. A cold TLS 1.3 handshake through Tailscale Funnel ingress and
/// DERP/VPN relays regularly takes 3-7s, so a 2s cutoff aborted healthy probes.
const REQUEST_TIMEOUT_SECS: u64 = 8;

/// Delays (ms) between five total probe attempts. The first probe is always
/// immediate; these four waits total only 1.5s instead of the old 5.5s.
pub const RETRY_DELAYS_MS: [u64; 4] = [100, 200, 400, 800];

/// After the five fast probes, keep probing once per second until this total
/// verification window expires. A cold tsnet start can need several extra
/// seconds before Tailscale's public ingress routes the funnel name — the old
/// budget gave up right there, so the first start failed while a manual Retry
/// (clicked seconds later) succeeded. Success still returns on the first good
/// probe, so a warm start is never slowed down.
const VERIFY_TOTAL_DEADLINE_SECS: u64 = 30;

/// Delay between slow-tail probes once the fast schedule is exhausted.
const TAIL_PROBE_DELAY_MS: u64 = 1_000;

/// Re-run DNS fallback resolution at most this often while probes keep
/// failing with connection errors and no usable public IP pin is known (a fresh
/// funnel name may appear on DoH resolvers later than on none).
const RESOLVE_RETRY_SECS: u64 = 3;

/// Re-resolve DoH at most this often once a public pin is already known, in
/// case Tailscale updates the Funnel ingress records mid-startup.
const RESOLVE_REFRESH_PINNED_SECS: u64 = 10;

/// DNS-over-HTTPS JSON resolvers tried in order when the system resolver
/// yields no usable public address for the funnel host.
const DOH_ENDPOINTS: [&str; 2] = [
    "https://dns.google/resolve",
    "https://cloudflare-dns.com/dns-query",
];

/// Per-attempt timeout for a DoH lookup. Both resolvers race concurrently, so
/// a 6s ceiling adds zero latency on fast networks while surviving slower VPN
/// links instead of dropping back to non-global MagicDNS addresses.
const DOH_TIMEOUT_SECS: u64 = 6;

#[derive(Debug, thiserror::Error)]
pub enum HealthError {
    #[error("invalid Funnel hostname")]
    InvalidFqdn,
    #[error("public health request failed: {0}")]
    Request(String),
    #[error("public health endpoint returned HTTP {status}")]
    UnexpectedStatus { status: u16 },
    #[error("public health endpoint returned an invalid marker")]
    InvalidMarker,
}

/// Builds `https://{fqdn}/{capability}/health`, rejecting FQDN strings that
/// could alter the URL shape (paths, queries, fragments, whitespace, scheme
/// prefixes) and re-validating the parsed host against the input.
fn health_url(fqdn: &str, capability: &str) -> Result<url::Url, HealthError> {
    let invalid = fqdn.is_empty()
        || fqdn.contains('/')
        || fqdn.contains('?')
        || fqdn.contains('#')
        || fqdn.contains("://")
        || fqdn.starts_with("http")
        || fqdn.chars().any(char::is_whitespace);
    if invalid {
        return Err(HealthError::InvalidFqdn);
    }
    let parsed = url::Url::parse(&format!("https://{fqdn}/{capability}/health"))
        .map_err(|_| HealthError::InvalidFqdn)?;
    // Defense against parse surprises: the host must round-trip to the input.
    match parsed.host_str() {
        Some(host) if host == fqdn => Ok(parsed),
        _ => Err(HealthError::InvalidFqdn),
    }
}

/// One probe attempt. Takes a full [`url::Url`] so tests can point it at a
/// local server instead of the real tunnel.
async fn try_once(client: &reqwest::Client, url: &url::Url) -> Result<(), HealthError> {
    let response = client
        .get(url.clone())
        .send()
        .await
        .map_err(classify_request)?;
    let status = response.status();
    if status != reqwest::StatusCode::NO_CONTENT {
        return Err(HealthError::UnexpectedStatus {
            status: status.as_u16(),
        });
    }
    let marker_ok = response.headers().get(HEALTH_MARKER_HEADER)
        == Some(&reqwest::header::HeaderValue::from_static("ok"));
    if !marker_ok {
        return Err(HealthError::InvalidMarker);
    }
    Ok(())
}

/// Runs the first public probe immediately while IPv4 fallback resolution
/// happens in the background. A healthy endpoint therefore never waits on
/// system DNS/DoH pre-resolution; only a failed direct probe waits for the
/// fallback result before the remaining retries.
async fn first_probe_with_background_resolution(
    client: &reqwest::Client,
    url: &url::Url,
    resolver: tokio::task::JoinHandle<Vec<SocketAddr>>,
) -> (Result<(), HealthError>, Option<Vec<SocketAddr>>) {
    let result = try_once(client, url).await;
    match &result {
        // A successful probe obviously needs no fallback. Likewise, an HTTP
        // response (even 404) or a bad marker proves DNS/TLS/connectivity are
        // already working; only the public route is not ready yet. Waiting on
        // alternate DNS in those cases can only make startup slower.
        Ok(()) | Err(HealthError::UnexpectedStatus { .. }) | Err(HealthError::InvalidMarker) => {
            resolver.abort();
            (result, None)
        }
        Err(HealthError::Request(_)) => {
            let addrs = resolver.await.unwrap_or_default();
            (result, Some(addrs))
        }
        Err(HealthError::InvalidFqdn) => {
            resolver.abort();
            (result, None)
        }
    }
}

/// A passive, single-attempt public health measurement. Unlike startup
/// verification this never retries, changes state, or follows redirects.
/// It uses the manager's already verified capability URL only, pinning to
/// globally routable ingress addresses so local Tailscale MagicDNS CGNAT IPs
/// (`100.64.0.0/10`) do not cause false `network` failures against FunnelOnly.
pub async fn monitor_public_health(fqdn: &str, endpoint: &str) -> (crate::usage::monitor::ProbeOutcome, u64) {
    use crate::usage::monitor::ProbeOutcome as P;
    let parsed = match url::Url::parse(endpoint) {
        Ok(p) => p,
        Err(_) => return (P::InvalidEndpoint, 0),
    };
    if parsed.scheme() != "https"
        || parsed.host_str() != Some(fqdn)
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return (P::InvalidEndpoint, 0);
    }
    let Some(mut parts) = parsed.path_segments() else {
        return (P::InvalidEndpoint, 0);
    };
    let Some(capability) = parts.next() else {
        return (P::InvalidEndpoint, 0);
    };
    if capability.is_empty()
        || !capability
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || parts.next() != Some("mcp")
        || parts.next().is_some()
    {
        return (P::InvalidEndpoint, 0);
    }
    let Ok(url) = health_url(fqdn, capability) else {
        return (P::InvalidEndpoint, 0);
    };
    let addrs = resolve_probe_addrs(fqdn).await;
    let started = Instant::now();
    let result = async {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none());
        if !addrs.is_empty() {
            builder = builder.resolve_to_addrs(fqdn, &addrs);
        }
        let client = builder.build().map_err(|_| P::Network)?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|e| if e.is_timeout() { P::Timeout } else { P::Network })?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(P::HttpError);
        }
        if response.headers().get(HEALTH_MARKER_HEADER)
            != Some(&reqwest::header::HeaderValue::from_static("ok"))
        {
            return Err(P::InvalidMarker);
        }
        Ok(P::Ok)
    }
    .await;
    (result.unwrap_or_else(|p| p), started.elapsed().as_millis() as u64)
}

/// Maps a reqwest failure to a token-free error kind string. Never embeds the
/// raw reqwest message, which references the full URL including the capability.
fn classify_request(e: reqwest::Error) -> HealthError {
    let kind = if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect"
    } else {
        "network"
    };
    HealthError::Request(format!("request to public health endpoint failed: {kind}"))
}

/// True only for globally routable IPv4 addresses (`Ipv4Addr::is_global` is
/// still unstable): rejects this-network, private, loopback, CGNAT/shared,
/// link-local, documentation, benchmarking, multicast, and reserved ranges so
/// a hostile or broken DNS answer can never aim the probe at internal
/// services.
fn is_global_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !matches!(
        o,
        [0, _, _, _]
            | [10, _, _, _]
            | [127, _, _, _]
            | [100, 64..=127, _, _]
            | [169, 254, _, _]
            | [172, 16..=31, _, _]
            | [192, 0, 0, _]
            | [192, 0, 2, _]
            | [192, 168, _, _]
            | [198, 18..=19, _, _]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
            | [224..=239, _, _, _]
            | [240..=255, _, _, _]
    )
}

/// True only for globally routable IPv6 unicast (`2000::/3`), rejecting
/// documentation (`2001:db8::/32`), IETF protocol assignments (`2001::/23`),
/// unique-local (including Tailscale `fd7a:...`), link-local, loopback, and
/// multicast ranges.
fn is_global_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && (s[1] == 0x0db8 || (s[1] & 0xfe00) == 0x0000))
}

/// Extracts globally routable IPv4 addresses from a DoH JSON response (the
/// RFC 8484-style JSON served by Google/Cloudflare). Non-A answers, malformed
/// data, and non-global addresses (loopback, private, CGNAT, reserved) are
/// dropped so a hostile or broken answer can never redirect the probe.
fn parse_doh_ipv4(body: &str) -> Vec<Ipv4Addr> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(answers) = value.get("Answer").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    answers
        .iter()
        .filter(|a| a.get("type").and_then(serde_json::Value::as_u64) == Some(1))
        .filter_map(|a| a.get("data").and_then(serde_json::Value::as_str))
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|ip| is_global_v4(*ip))
        .collect()
}

/// Extracts globally routable IPv6 addresses from a DoH JSON AAAA response.
fn parse_doh_ipv6(body: &str) -> Vec<Ipv6Addr> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(answers) = value.get("Answer").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    answers
        .iter()
        .filter(|a| a.get("type").and_then(serde_json::Value::as_u64) == Some(28))
        .filter_map(|a| a.get("data").and_then(serde_json::Value::as_str))
        .filter_map(|s| s.parse::<Ipv6Addr>().ok())
        .filter(|ip| is_global_v6(*ip))
        .collect()
}

/// One DoH lookup against `endpoint` (e.g. `https://dns.google/resolve`).
async fn doh_query(client: &reqwest::Client, endpoint: &str, fqdn: &str, rr_type: &str) -> Option<String> {
    // `fqdn` is pre-validated by `health_url` (no whitespace, slashes, or
    // query metacharacters), so interpolating it into the query is safe.
    let url = format!("{endpoint}?name={fqdn}&type={rr_type}");
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/dns-json")
        .send()
        .await
        .ok()?;
    response.text().await.ok()
}

async fn doh_lookup_v4(client: &reqwest::Client, endpoint: &str, fqdn: &str) -> Vec<Ipv4Addr> {
    doh_query(client, endpoint, fqdn, "A")
        .await
        .map(|body| parse_doh_ipv4(&body))
        .unwrap_or_default()
}

async fn doh_lookup_v6(client: &reqwest::Client, endpoint: &str, fqdn: &str) -> Vec<Ipv6Addr> {
    doh_query(client, endpoint, fqdn, "AAAA")
        .await
        .map(|body| parse_doh_ipv6(&body))
        .unwrap_or_default()
}

/// Races two resolver futures and returns the first non-empty answer. If
/// the first completed resolver has no usable addresses, wait only for the
/// other one. This keeps a slow/unreachable DoH provider off the fallback
/// critical path without sacrificing the second-provider safety net.
async fn first_nonempty<T, A, B>(a: A, b: B) -> Vec<T>
where
    A: std::future::Future<Output = Vec<T>>,
    B: std::future::Future<Output = Vec<T>>,
{
    tokio::pin!(a);
    tokio::pin!(b);
    tokio::select! {
        first = &mut a => {
            if first.is_empty() { b.await } else { first }
        }
        first = &mut b => {
            if first.is_empty() { a.await } else { first }
        }
    }
}

/// Resolves probe targets for `fqdn`: global IPv4 addresses from the system
/// resolver first, then DoH A-record fallback, then global IPv6 fallback if no
/// IPv4 address is available. Empty means "no pin" — the caller falls back to
/// the client's own resolution. Pinning defeats local MagicDNS (`100.64.0.0/10`
/// refused by `FunnelOnly`) and ISP resolvers that answer AAAA-only for `*.ts.net`.
async fn resolve_probe_addrs(fqdn: &str) -> Vec<SocketAddr> {
    if fqdn.parse::<IpAddr>().is_ok() {
        return Vec::new();
    }
    let mut sys_v6 = Vec::new();
    if let Ok(addrs) = tokio::net::lookup_host((fqdn, 443)).await {
        let mut v4 = Vec::new();
        for a in addrs {
            match a {
                SocketAddr::V4(addr) if is_global_v4(*addr.ip()) => v4.push(SocketAddr::V4(addr)),
                SocketAddr::V6(addr) if is_global_v6(*addr.ip()) => sys_v6.push(SocketAddr::V6(addr)),
                _ => {}
            }
        }
        if !v4.is_empty() {
            return v4;
        }
    }
    let Ok(doh_client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(DOH_TIMEOUT_SECS))
        .build()
    else {
        return sys_v6;
    };
    let found_v4 = first_nonempty(
        doh_lookup_v4(&doh_client, DOH_ENDPOINTS[0], fqdn),
        doh_lookup_v4(&doh_client, DOH_ENDPOINTS[1], fqdn),
    )
    .await;
    if !found_v4.is_empty() {
        return found_v4
            .into_iter()
            .map(|ip| SocketAddr::from((ip, 443)))
            .collect();
    }
    if !sys_v6.is_empty() {
        return sys_v6;
    }
    first_nonempty(
        doh_lookup_v6(&doh_client, DOH_ENDPOINTS[0], fqdn),
        doh_lookup_v6(&doh_client, DOH_ENDPOINTS[1], fqdn),
    )
    .await
    .into_iter()
    .map(|ip| SocketAddr::from((ip, 443)))
    .collect()
}

/// Builds a probe client with `timeout`, optionally pinning `fqdn` to
/// known-global addresses.
fn probe_client(
    fqdn: &str,
    pin: Option<&[SocketAddr]>,
    timeout: Duration,
) -> Result<reqwest::Client, HealthError> {
    let mut builder = reqwest::Client::builder().timeout(timeout);
    if let Some(addrs) = pin {
        builder = builder.resolve_to_addrs(fqdn, addrs);
    }
    builder.build().map_err(|_| {
        HealthError::Request("request to public health endpoint failed: client".into())
    })
}

/// Runs `try_once` bounded by `budget` so a slow retry never overruns the
/// outer verification deadline.
async fn try_once_bounded(
    client: &reqwest::Client,
    url: &url::Url,
    budget: Duration,
) -> Result<(), HealthError> {
    tokio::time::timeout(budget, try_once(client, url))
        .await
        .unwrap_or_else(|_| {
            Err(HealthError::Request(
                "request to public health endpoint failed: timeout".into(),
            ))
        })
}

/// Verifies the public Funnel health endpoint for an already-constructed URL.
///
/// Schedule: one immediate probe (with background global-IP fallback
/// resolution), four fast retries, then a one-second slow tail up to
/// `deadline`. Retries use [`REQUEST_TIMEOUT_SECS`] (clamped to remaining
/// deadline) and rotate across multiple resolved ingress IPs on connection
/// failures so a single stalled ingress node does not poison every attempt.
async fn verify_url(url: &url::Url, fqdn: &str, deadline: Duration) -> Result<(), HealthError> {
    let min_attempt = Duration::from_millis(200);
    let direct_timeout = Duration::from_secs(DIRECT_REQUEST_TIMEOUT_SECS)
        .min(deadline)
        .max(min_attempt);
    let retry_timeout = Duration::from_secs(REQUEST_TIMEOUT_SECS)
        .min(deadline)
        .max(min_attempt);
    let direct_client = probe_client(fqdn, None, direct_timeout)?;

    // DNS fallback used to block the happy path before the first request. Run
    // it concurrently instead: if ordinary HTTPS works, Online can be reached
    // immediately; if it fails (MagicDNS CGNAT or broken IPv6), the
    // already-running resolver supplies global ingress addresses for retries.
    let fqdn_owned = fqdn.to_string();
    let resolver = tokio::spawn(async move { resolve_probe_addrs(&fqdn_owned).await });
    let (first, resolved) =
        first_probe_with_background_resolution(&direct_client, url, resolver).await;
    let mut last = match first {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };

    let mut pinned_addrs = resolved.unwrap_or_default();
    let mut client = probe_client(
        fqdn,
        (!pinned_addrs.is_empty()).then_some(pinned_addrs.as_slice()),
        retry_timeout,
    )?;
    let mut last_resolve = Instant::now();
    let started = Instant::now();

    // On a connection-type failure:
    // - if unpinned, re-run DoH every RESOLVE_RETRY_SECS for late propagation;
    // - if pinned, rotate ingress IPs between attempts (reqwest tries the first
    //   address first on TLS/connect failures) and refresh DoH occasionally.
    macro_rules! maybe_repin {
        () => {
            if matches!(last, HealthError::Request(_)) {
                let refresh_cadence = if pinned_addrs.is_empty() {
                    Duration::from_secs(RESOLVE_RETRY_SECS)
                } else {
                    Duration::from_secs(RESOLVE_REFRESH_PINNED_SECS)
                };
                let prev = pinned_addrs.clone();
                if last_resolve.elapsed() >= refresh_cadence {
                    last_resolve = Instant::now();
                    let fresh = resolve_probe_addrs(fqdn).await;
                    if !fresh.is_empty() {
                        pinned_addrs = fresh;
                    }
                }
                if pinned_addrs.len() > 1 && pinned_addrs.first() == prev.first() {
                    pinned_addrs.rotate_left(1);
                }
                if !pinned_addrs.is_empty() && pinned_addrs != prev {
                    client = probe_client(fqdn, Some(&pinned_addrs), retry_timeout)?;
                }
            }
        };
    }

    for delay_ms in RETRY_DELAYS_MS {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match try_once_bounded(&client, url, remaining).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = e;
                maybe_repin!();
            }
        }
    }

    // Slow tail: tolerate cold-start funnel/ingress propagation instead of
    // failing and requiring a manual Retry.
    while started.elapsed() < deadline {
        tokio::time::sleep(Duration::from_millis(TAIL_PROBE_DELAY_MS)).await;
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match try_once_bounded(&client, url, remaining).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = e;
                maybe_repin!();
            }
        }
    }
    Err(last)
}

/// Probes the public Funnel health endpoint: five fast attempts, then a
/// one-second slow tail up to [`VERIFY_TOTAL_DEADLINE_SECS`], requiring HTTP
/// 204 plus the `x-mcp-bridge-health: ok` marker on success.
pub async fn verify_public_health(fqdn: &str, capability: &str) -> Result<(), HealthError> {
    let url = health_url(fqdn, capability)?;
    verify_url(&url, fqdn, Duration::from_secs(VERIFY_TOTAL_DEADLINE_SECS)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_health_url() {
        let url = health_url("local-workspace-mcp.example.ts.net", "abc").expect("valid inputs");
        assert_eq!(
            url.as_str(),
            "https://local-workspace-mcp.example.ts.net/abc/health"
        );
    }

    #[test]
    fn rejects_fqdns_that_could_alter_the_url_shape() {
        for bad in [
            "",
            "host/path",
            "https://evil.com",
            "host?q=1",
            "host#f",
            "host with space",
            "host\ttab",
        ] {
            assert!(
                health_url(bad, "abc").is_err(),
                "expected rejection: {bad:?}"
            );
        }
    }

    #[test]
    fn invalid_fqdn_error_never_contains_the_capability() {
        let capability = "super-secret-capability-token";
        let err = health_url("bad/host", capability).unwrap_err();
        assert!(!err.to_string().contains(capability));
    }

    #[test]
    fn retry_delay_schedule_is_fast_and_bounded() {
        assert_eq!(RETRY_DELAYS_MS, [100, 200, 400, 800]);
        assert_eq!(RETRY_DELAYS_MS.iter().sum::<u64>(), 1_500);
    }

    #[test]
    fn doh_parse_keeps_only_global_a_records() {
        let body = r#"{
            "Status": 0,
            "Answer": [
                {"name": "x.ts.net", "type": 1, "data": "103.84.155.153"},
                {"name": "x.ts.net", "type": 1, "data": "192.168.1.1"},
                {"name": "x.ts.net", "type": 1, "data": "127.0.0.1"},
                {"name": "x.ts.net", "type": 1, "data": "100.122.128.89"},
                {"name": "x.ts.net", "type": 28, "data": "2403:2500:400:20::25a"},
                {"name": "x.ts.net", "type": 1, "data": "not-an-ip"}
            ]
        }"#;
        let ips = parse_doh_ipv4(body);
        assert_eq!(ips, vec!["103.84.155.153".parse::<Ipv4Addr>().unwrap()]);
    }

    #[test]
    fn doh_parse_tolerates_garbage_and_missing_answers() {
        assert!(parse_doh_ipv4("not json").is_empty());
        assert!(parse_doh_ipv4(r#"{"Status": 3}"#).is_empty());
        assert!(parse_doh_ipv4(r#"{"Answer": "nope"}"#).is_empty());
    }

    #[test]
    fn global_v4_filter_rejects_internal_and_reserved_ranges() {
        for global in ["103.84.155.153", "8.8.8.8", "1.1.1.1", "203.0.114.1"] {
            assert!(
                is_global_v4(global.parse().unwrap()),
                "should be global: {global}"
            );
        }
        for internal in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "100.122.128.89", // Tailscale CGNAT range
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(
                !is_global_v4(internal.parse().unwrap()),
                "should NOT be global: {internal}"
            );
        }
    }

    /// Spawns a local axum server answering GET `<path>` with `status` and an
    /// optional marker header; returns its base URL.
    async fn spawn_health_server(
        status: axum::http::StatusCode,
        marker: Option<&'static str>,
    ) -> url::Url {
        let handler = move || async move {
            let mut headers = axum::http::HeaderMap::new();
            if let Some(value) = marker {
                headers.insert(HEALTH_MARKER_HEADER, value.parse().unwrap());
            }
            (status, headers)
        };
        let app = axum::Router::new().route("/abc/health", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        url::Url::parse(&format!("http://{addr}/abc/health")).unwrap()
    }

    #[tokio::test]
    async fn accepts_204_with_marker_header() {
        let url = spawn_health_server(axum::http::StatusCode::NO_CONTENT, Some("ok")).await;
        let client = reqwest::Client::new();
        assert!(try_once(&client, &url).await.is_ok());
    }

    #[tokio::test]
    async fn ready_endpoint_is_not_blocked_by_slow_fallback_resolution() {
        let url = spawn_health_server(axum::http::StatusCode::NO_CONTENT, Some("ok")).await;
        let client = reqwest::Client::new();
        let resolver = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Vec::<SocketAddr>::new()
        });

        let result = tokio::time::timeout(
            Duration::from_millis(500),
            first_probe_with_background_resolution(&client, &url, resolver),
        )
        .await
        .expect("ready health probe must not wait for fallback DNS");

        assert!(result.0.is_ok());
        assert!(result.1.is_none());
    }

    #[tokio::test]
    async fn reachable_but_not_ready_endpoint_does_not_wait_for_dns_fallback() {
        let url = spawn_health_server(axum::http::StatusCode::NOT_FOUND, None).await;
        let client = reqwest::Client::new();
        let resolver = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Vec::<SocketAddr>::new()
        });

        let result = tokio::time::timeout(
            Duration::from_millis(500),
            first_probe_with_background_resolution(&client, &url, resolver),
        )
        .await
        .expect("reachable endpoint must not wait for fallback DNS");

        assert!(matches!(
            result.0,
            Err(HealthError::UnexpectedStatus { status: 404 })
        ));
        assert!(result.1.is_none());
    }

    #[tokio::test]
    async fn doh_fallback_returns_first_nonempty_resolver_without_waiting_for_slow_peer() {
        let fast_ip: Ipv4Addr = "103.84.155.153".parse().unwrap();
        let slow = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Vec::<Ipv4Addr>::new()
        };
        let fast = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            vec![fast_ip]
        };

        let got = tokio::time::timeout(Duration::from_millis(500), first_nonempty(slow, fast))
            .await
            .expect("fast DoH resolver should win immediately");
        assert_eq!(got, vec![fast_ip]);
    }

    #[test]
    fn doh_parse_v6_keeps_only_global_aaaa_records() {
        let body = r#"{
            "Status": 0,
            "Answer": [
                {"name": "x.ts.net", "type": 28, "data": "2403:2500:400:20::25a"},
                {"name": "x.ts.net", "type": 28, "data": "fd7a:115c:a1e0::c901:80c2"},
                {"name": "x.ts.net", "type": 28, "data": "::1"},
                {"name": "x.ts.net", "type": 28, "data": "fe80::1"},
                {"name": "x.ts.net", "type": 28, "data": "2001:db8::1"},
                {"name": "x.ts.net", "type": 1, "data": "103.84.155.153"}
            ]
        }"#;
        let ips = parse_doh_ipv6(body);
        assert_eq!(
            ips,
            vec!["2403:2500:400:20::25a".parse::<Ipv6Addr>().unwrap()]
        );
    }

    /// Regression: a Funnel probe over DERP/VPN relays regularly needs >2s for
    /// TLS handshake + HTTP 204. The old 2s timeout aborted healthy probes on
    /// every retry; retries must tolerate multi-second responses.
    #[tokio::test]
    async fn slow_healthy_funnel_probe_past_direct_timeout_succeeds() {
        let handler = || async {
            tokio::time::sleep(Duration::from_millis(3_500)).await;
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(HEALTH_MARKER_HEADER, "ok".parse().unwrap());
            (axum::http::StatusCode::NO_CONTENT, headers)
        };
        let app = axum::Router::new().route("/abc/health", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let url = url::Url::parse(&format!("http://{addr}/abc/health")).unwrap();

        let result = tokio::time::timeout(
            Duration::from_secs(12),
            verify_url(&url, "127.0.0.1", Duration::from_secs(15)),
        )
        .await
        .expect("verification should succeed within retry timeout");
        assert!(result.is_ok(), "expected Online for 3.5s healthy probe, got {result:?}");
    }

    #[tokio::test]
    async fn treats_404_as_unexpected_status_not_success() {
        let url = spawn_health_server(axum::http::StatusCode::NOT_FOUND, None).await;
        let client = reqwest::Client::new();
        match try_once(&client, &url).await.unwrap_err() {
            HealthError::UnexpectedStatus { status } => assert_eq!(status, 404),
            other => panic!("expected UnexpectedStatus, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejects_204_missing_marker_header() {
        let url = spawn_health_server(axum::http::StatusCode::NO_CONTENT, None).await;
        let client = reqwest::Client::new();
        assert!(matches!(
            try_once(&client, &url).await,
            Err(HealthError::InvalidMarker)
        ));
    }

    /// Server that answers 404 until `flip_after_ms` elapses, then the real
    /// 204 + marker — modeling a cold start whose public ingress routes a few
    /// seconds after FunnelListening.
    async fn spawn_flipping_health_server(flip_after_ms: u64) -> url::Url {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let ready = Arc::new(AtomicBool::new(false));
        let flip = ready.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(flip_after_ms)).await;
            flip.store(true, Ordering::Relaxed);
        });
        let handler = move || async move {
            if ready.load(Ordering::Relaxed) {
                let mut headers = axum::http::HeaderMap::new();
                headers.insert(HEALTH_MARKER_HEADER, "ok".parse().unwrap());
                (axum::http::StatusCode::NO_CONTENT, headers)
            } else {
                (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::http::HeaderMap::new(),
                )
            }
        };
        let app = axum::Router::new().route("/abc/health", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        url::Url::parse(&format!("http://{addr}/abc/health")).unwrap()
    }

    /// Regression: the old five-probe budget (~1.5s) expired while public
    /// ingress was still propagating on a cold start, so the first start
    /// failed with HEALTH_VERIFY_FAILED and only a manual Retry succeeded.
    /// The verification must keep probing (slow tail) and go Online on its
    /// own once the endpoint becomes ready.
    #[tokio::test]
    async fn cold_start_ingress_propagation_is_tolerated_without_manual_retry() {
        // Ready at 3s — well past the old 1.5s fast schedule.
        let url = spawn_flipping_health_server(3_000).await;
        let result = tokio::time::timeout(
            Duration::from_secs(15),
            verify_url(&url, "127.0.0.1", Duration::from_secs(20)),
        )
        .await
        .expect("verification must finish inside its own deadline");
        assert!(result.is_ok(), "expected eventual Online, got {result:?}");
    }

    /// The slow tail is bounded: a never-ready endpoint surfaces the last
    /// error only after the full deadline, not after the fast schedule.
    #[tokio::test]
    async fn verification_gives_up_at_deadline_not_at_fast_schedule() {
        let url = spawn_health_server(axum::http::StatusCode::NOT_FOUND, None).await;
        let started = std::time::Instant::now();
        let result = verify_url(&url, "127.0.0.1", Duration::from_secs(2)).await;
        let elapsed = started.elapsed();
        assert!(matches!(
            result,
            Err(HealthError::UnexpectedStatus { status: 404 })
        ));
        // The fast schedule alone finishes in ~1.5s; running past it proves
        // the tail actually extended the window up to the deadline.
        assert!(
            elapsed >= Duration::from_millis(1_900),
            "verification gave up too early: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "deadline not honored: {elapsed:?}"
        );
    }
}
