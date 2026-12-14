//! Shared HTTP transport utilities for `rostudio-account` and downstream crates.
//!
//! Provides:
//! - [`Ipv4FirstResolver`]: a dual-stack DNS resolver that prioritizes IPv4
//!   endpoints ahead of IPv6 endpoints so broken or black-holed mobile carrier
//!   IPv6 routes do not stall requests, while keeping full IPv6 fallback on
//!   IPv6-only networks.
//! - Mobile-safe connection pool and connect-timeout defaults.
//! - Bounded retry helpers for idempotent requests and stale keep-alive
//!   socket disconnects.
//! - [`probe`]: a phase-by-phase connectivity diagnostic helper.

use std::fmt::Write as _;
use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::Agent;

/// Default TCP/TLS connect timeout.
///
/// Mobile networks and CGNAT path transitions often need extra headroom for
/// initial handshakes compared to desktop links.
#[cfg(target_os = "android")]
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(not(target_os = "android"))]
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default per-host idle connection pool capacity.
///
/// Android carrier NATs and Wi-Fi/cellular handovers frequently half-close
/// idle sockets silently, causing `UnexpectedEof` / `Peer disconnected` on
/// reuse. Disabling idle pooling on Android prevents stale-socket failures
/// while keeping connection reuse enabled on desktop platforms.
#[cfg(target_os = "android")]
pub const MAX_IDLE_CONNECTIONS_PER_HOST: usize = 0;
#[cfg(not(target_os = "android"))]
pub const MAX_IDLE_CONNECTIONS_PER_HOST: usize = 8;

/// Default global idle connection pool capacity across all hosts.
#[cfg(target_os = "android")]
pub const MAX_IDLE_CONNECTIONS: usize = 0;
#[cfg(not(target_os = "android"))]
pub const MAX_IDLE_CONNECTIONS: usize = 24;

/// Maximum number of attempts for automatic idempotent retries
/// (1 initial attempt plus 2 retries).
pub const MAX_ATTEMPTS: usize = 3;

/// Backoff schedule between retries (after attempt 1 and after attempt 2).
pub const RETRY_BACKOFFS: [Duration; 2] = [
    Duration::from_millis(350),
    Duration::from_millis(900),
];

/// Dual-stack `ureq` resolver that resolves hostnames via [`ToSocketAddrs`]
/// and orders IPv4 addresses ahead of IPv6 addresses.
///
/// Relative order within each address family is preserved. If a host only
/// advertises IPv6 records (such as on an IPv6-only / DNS64 network), those
/// IPv6 addresses are returned intact.
#[derive(Debug, Default, Clone, Copy)]
pub struct Ipv4FirstResolver;

impl Resolver for Ipv4FirstResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let authority_target = format_host_port(uri)?;
        let resolved = lookup_with_timeout(authority_target, timeout)?;
        let ip_family = config.ip_family();
        let filtered = ip_family.keep_wanted(resolved);
        let ordered = partition_ipv4_first(filtered);

        let mut addrs = self.empty();
        for addr in ordered {
            if addrs.try_push(addr).is_err() {
                break;
            }
        }

        if addrs.is_empty() {
            Err(ureq::Error::HostNotFound)
        } else {
            Ok(addrs)
        }
    }
}

/// Partitions socket addresses so all IPv4 addresses precede all IPv6
/// addresses while preserving the original relative order within each family.
fn partition_ipv4_first(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut ipv4 = Vec::new();
    let mut ipv6 = Vec::new();
    for addr in addrs {
        if addr.is_ipv4() {
            ipv4.push(addr);
        } else {
            ipv6.push(addr);
        }
    }
    ipv4.extend(ipv6);
    ipv4
}

fn default_port_for_scheme(scheme: Option<&str>) -> Option<u16> {
    match scheme {
        Some(s) if s.eq_ignore_ascii_case("http") => Some(80),
        Some(s) if s.eq_ignore_ascii_case("https") => Some(443),
        Some(s)
            if s.eq_ignore_ascii_case("socks4")
                || s.eq_ignore_ascii_case("socks4a")
                || s.eq_ignore_ascii_case("socks5")
                || s.eq_ignore_ascii_case("socks5h") =>
        {
            Some(1080)
        }
        _ => None,
    }
}

fn format_host_port(uri: &ureq::http::Uri) -> Result<String, ureq::Error> {
    let host = uri
        .host()
        .ok_or_else(|| ureq::Error::BadUri(format!("missing host in URI: {uri}")))?;
    let port = uri
        .port_u16()
        .or_else(|| default_port_for_scheme(uri.scheme_str()))
        .ok_or_else(|| ureq::Error::BadUri(format!("missing port or known scheme in URI: {uri}")))?;
    Ok(format!("{host}:{port}"))
}

fn lookup_with_timeout(
    target: String,
    timeout: NextTimeout,
) -> Result<std::vec::IntoIter<SocketAddr>, ureq::Error> {
    if timeout.after.is_not_happening() {
        return Ok(target.to_socket_addrs()?);
    }

    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = tx.send(target.to_socket_addrs());
    });

    match rx.recv_timeout(*timeout.after) {
        Ok(Ok(addrs)) => Ok(addrs),
        Ok(Err(io_err)) => Err(ureq::Error::Io(io_err)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(ureq::Error::Timeout(timeout.reason)),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(ureq::Error::HostNotFound),
    }
}

/// Builds a [`ureq::Agent`] from `config` using [`Ipv4FirstResolver`] and
/// `ureq`'s default transport connector.
pub fn agent(config: Config) -> Agent {
    Agent::with_parts(config, DefaultConnector::default(), Ipv4FirstResolver)
}

/// Builds a baseline [`Config`] populated with mobile-safe connect timeouts,
/// connection pool limits, and the crate user-agent string.
pub fn default_config() -> Config {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .timeout_resolve(Some(Duration::from_secs(15)))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .max_idle_connections_per_host(MAX_IDLE_CONNECTIONS_PER_HOST)
        .max_idle_connections(MAX_IDLE_CONNECTIONS)
        .user_agent(concat!("rostudio/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Returns the retry backoff duration for a zero-based retry index, clamping
/// to the final entry in [`RETRY_BACKOFFS`].
pub fn retry_backoff(retry_index: usize) -> Duration {
    RETRY_BACKOFFS
        .get(retry_index)
        .copied()
        .unwrap_or(RETRY_BACKOFFS[RETRY_BACKOFFS.len() - 1])
}

/// Returns `true` if the HTTP method is safe to retry automatically on
/// transient network or server failures.
pub fn is_idempotent_method(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET")
        || method.eq_ignore_ascii_case("HEAD")
        || method.eq_ignore_ascii_case("OPTIONS")
        || method.eq_ignore_ascii_case("TRACE")
}

/// Returns `true` for HTTP status codes that indicate a transient condition
/// (`408 Request Timeout`, `429 Too Many Requests`, and `5xx` server errors).
pub fn is_transient_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

fn is_dropped_socket_kind(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

fn mentions_peer_disconnect(err: &io::Error) -> bool {
    err.to_string()
        .to_ascii_lowercase()
        .contains("peer disconnected")
}

/// Returns `true` when an [`io::Error`] represents a transient socket or
/// transport failure.
pub fn is_transient_io_error(err: &io::Error) -> bool {
    let kind_is_transient = is_dropped_socket_kind(err.kind())
        || matches!(
            err.kind(),
            io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted
                | io::ErrorKind::WouldBlock
                | io::ErrorKind::NotConnected
                | io::ErrorKind::ConnectionRefused
        );
    kind_is_transient || mentions_peer_disconnect(err)
}

/// Returns `true` when a [`ureq::Error`] indicates a dropped or half-closed
/// socket where a single immediate reconnect is safe even for non-idempotent
/// requests.
pub fn is_stale_socket_disconnect(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::Io(io_err) => {
            is_dropped_socket_kind(io_err.kind()) || mentions_peer_disconnect(io_err)
        }
        _ => false,
    }
}

/// Returns `true` when a [`ureq::Error`] represents a transient DNS, socket,
/// TLS handshake, timeout, or retryable HTTP status failure.
pub fn is_transient_ureq_error(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound
        | ureq::Error::Tls(_)
        | ureq::Error::BodyStalled => true,
        ureq::Error::StatusCode(code) => is_transient_status(*code),
        ureq::Error::Decompress(_, io_err) => is_transient_io_error(io_err),
        ureq::Error::Rustls(tls_err) => {
            let text = tls_err.to_string().to_ascii_lowercase();
            !text.contains("certificate")
        }
        _ => false,
    }
}

/// Runs an idempotent operation up to [`MAX_ATTEMPTS`] times, retrying on
/// transient [`ureq::Error`] values or transient HTTP status codes reported
/// by `status_of`.
pub fn retry_idempotent<T, F, P>(
    deadline: Option<Instant>,
    op: F,
    status_of: P,
) -> Result<T, ureq::Error>
where
    F: FnMut(usize) -> Result<T, ureq::Error>,
    P: FnMut(&T) -> Option<u16>,
{
    retry_idempotent_with_sleep(MAX_ATTEMPTS, deadline, op, status_of, thread::sleep)
}

/// Injectable-sleep core of [`retry_idempotent`] for deterministic testing.
pub fn retry_idempotent_with_sleep<T, F, P, S>(
    max_attempts: usize,
    deadline: Option<Instant>,
    mut op: F,
    mut status_of: P,
    mut sleep: S,
) -> Result<T, ureq::Error>
where
    F: FnMut(usize) -> Result<T, ureq::Error>,
    P: FnMut(&T) -> Option<u16>,
    S: FnMut(Duration),
{
    let limit = max_attempts.max(1);
    for attempt in 0..limit {
        let has_more_attempts = attempt + 1 < limit;
        match op(attempt) {
            Ok(value) => {
                let transient = status_of(&value).is_some_and(is_transient_status);
                if !has_more_attempts || !transient || !wait_for_retry(attempt, deadline, &mut sleep)
                {
                    return Ok(value);
                }
            }
            Err(err) => {
                let transient = is_transient_ureq_error(&err);
                if !has_more_attempts || !transient || !wait_for_retry(attempt, deadline, &mut sleep)
                {
                    return Err(err);
                }
            }
        }
    }
    unreachable!("retry loop always returns on the final attempt")
}

/// Runs a non-idempotent operation, retrying at most once and only when it
/// fails with a stale-socket disconnect ([`is_stale_socket_disconnect`]).
pub fn retry_stale_socket<T, F>(deadline: Option<Instant>, op: F) -> Result<T, ureq::Error>
where
    F: FnMut(usize) -> Result<T, ureq::Error>,
{
    retry_stale_socket_with_sleep(2, deadline, op, thread::sleep)
}

/// Injectable-sleep core of [`retry_stale_socket`] for deterministic testing.
pub fn retry_stale_socket_with_sleep<T, F, S>(
    max_attempts: usize,
    deadline: Option<Instant>,
    mut op: F,
    mut sleep: S,
) -> Result<T, ureq::Error>
where
    F: FnMut(usize) -> Result<T, ureq::Error>,
    S: FnMut(Duration),
{
    let limit = max_attempts.max(1);
    for attempt in 0..limit {
        let has_more_attempts = attempt + 1 < limit;
        match op(attempt) {
            Ok(value) => return Ok(value),
            Err(err) => {
                let disconnected = is_stale_socket_disconnect(&err);
                if !has_more_attempts
                    || !disconnected
                    || !wait_for_retry(attempt, deadline, &mut sleep)
                {
                    return Err(err);
                }
            }
        }
    }
    unreachable!("retry loop always returns on the final attempt")
}

fn wait_for_retry<S: FnMut(Duration)>(
    attempt: usize,
    deadline: Option<Instant>,
    sleep: &mut S,
) -> bool {
    let mut delay = retry_backoff(attempt);
    if let Some(limit) = deadline {
        let remaining = limit.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        delay = delay.min(remaining);
    }
    sleep(delay);
    true
}

/// Runs a phase-by-phase connectivity check against `url` (DNS lookup,
/// 5-second IPv4 and IPv6 TCP connect probes, and an HTTP(S) GET using
/// [`agent`]) and formats a single-line latency report for diagnostics.
pub fn probe(url: &str) -> Result<String, String> {
    let uri: ureq::http::Uri = url.parse().map_err(|e| format!("{url}: {e}"))?;
    let host = uri
        .host()
        .ok_or_else(|| format!("{url}: missing host"))?
        .to_string();
    let port = uri
        .port_u16()
        .or_else(|| default_port_for_scheme(uri.scheme_str()))
        .unwrap_or(443);

    let mut report = format!("{host}:");

    let dns_start = Instant::now();
    let resolved: Vec<SocketAddr> = match format!("{host}:{port}").to_socket_addrs() {
        Ok(iter) => iter.collect(),
        Err(err) => {
            return Err(format!(
                "{host}: DNS failed after {} ms: {err}",
                dns_start.elapsed().as_millis()
            ));
        }
    };

    let v4_count = resolved.iter().filter(|a| a.is_ipv4()).count();
    let v6_count = resolved.iter().filter(|a| a.is_ipv6()).count();
    let v6_first_note = if resolved.first().is_some_and(SocketAddr::is_ipv6) {
        ", IPv6 listed first"
    } else {
        ""
    };
    let _ = write!(
        report,
        " DNS {} ms ({v4_count} IPv4, {v6_count} IPv6{v6_first_note})",
        dns_start.elapsed().as_millis(),
    );

    let sample_v4 = resolved.iter().find(|a| a.is_ipv4()).copied();
    let sample_v6 = resolved.iter().find(|a| a.is_ipv6()).copied();
    for (family, target) in [("IPv4", sample_v4), ("IPv6", sample_v6)] {
        let Some(addr) = target else {
            continue;
        };
        let tcp_start = Instant::now();
        match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
            Ok(_) => {
                let _ = write!(
                    report,
                    "; {family} TCP connect {} ms",
                    tcp_start.elapsed().as_millis()
                );
            }
            Err(err) => {
                let _ = write!(
                    report,
                    "; {family} TCP connect FAILED after {} ms ({err})",
                    tcp_start.elapsed().as_millis()
                );
            }
        }
    }

    let req_start = Instant::now();
    match agent(default_config()).get(url).call() {
        Ok(mut response) => {
            let headers_ms = req_start.elapsed().as_millis();
            let status = response.status().as_u16();
            let byte_len = response
                .body_mut()
                .read_to_vec()
                .map(|body| body.len())
                .unwrap_or(0);
            let _ = write!(
                report,
                "; HTTPS GET {status}: headers in {headers_ms} ms, {byte_len} bytes in {} ms",
                req_start.elapsed().as_millis()
            );
            Ok(report)
        }
        Err(err) => Err(format!(
            "{report}; HTTPS GET FAILED after {} ms: {err}",
            req_start.elapsed().as_millis()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn v4(octet: u8, port: u16) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, octet)), port)
    }

    fn v6(last: u16, port: u16) -> SocketAddr {
        SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, last)),
            port,
        )
    }

    #[test]
    fn ipv4_addresses_ordered_before_ipv6() {
        let input = vec![v6(1, 443), v4(10, 443), v6(2, 443), v4(20, 443), v6(3, 443)];
        let ordered = partition_ipv4_first(input);
        assert_eq!(
            ordered,
            vec![v4(10, 443), v4(20, 443), v6(1, 443), v6(2, 443), v6(3, 443)]
        );
    }

    #[test]
    fn ipv6_only_address_lists_are_preserved() {
        let input = vec![v6(1, 443), v6(2, 443), v6(3, 443)];
        let ordered = partition_ipv4_first(input.clone());
        assert_eq!(ordered, input);
    }

    #[test]
    fn resolver_orders_localhost_v4_before_v6() {
        let resolver = Ipv4FirstResolver;
        let config = Agent::config_builder().build();
        let uri: ureq::http::Uri = "http://localhost:80".parse().unwrap();
        let addrs = resolver
            .resolve(&uri, &config, NextTimeout::default())
            .unwrap();
        assert!(!addrs.is_empty());

        let last_v4 = addrs.iter().rposition(SocketAddr::is_ipv4);
        let first_v6 = addrs.iter().position(SocketAddr::is_ipv6);
        if let (Some(v4_idx), Some(v6_idx)) = (last_v4, first_v6) {
            assert!(v4_idx < v6_idx, "expected IPv4 before IPv6: {addrs:?}");
        }
    }

    #[test]
    fn resolver_preserves_ipv6_literal() {
        let resolver = Ipv4FirstResolver;
        let config = Agent::config_builder().build();
        let uri: ureq::http::Uri = "http://[::1]:8080/health".parse().unwrap();
        let addrs = resolver
            .resolve(&uri, &config, NextTimeout::default())
            .unwrap();
        assert_eq!(addrs.len(), 1);
        assert_eq!(
            addrs[0],
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8080)
        );
    }

    #[test]
    fn agent_construction_succeeds() {
        let _default_agent = agent(default_config());
        let _custom_agent = agent(
            Agent::config_builder()
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .build(),
        );
    }

    #[test]
    fn idempotent_method_and_transient_status_classification() {
        for method in ["GET", "get", "HEAD", "Options", "TRACE"] {
            assert!(
                is_idempotent_method(method),
                "expected {method} to be idempotent"
            );
        }
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            assert!(
                !is_idempotent_method(method),
                "expected {method} not to be idempotent"
            );
        }

        for status in [408, 429, 500, 502, 503, 504, 599] {
            assert!(
                is_transient_status(status),
                "expected {status} to be transient"
            );
        }
        for status in [200, 204, 301, 302, 400, 401, 403, 404, 405, 422] {
            assert!(
                !is_transient_status(status),
                "expected {status} not to be transient"
            );
        }
    }

    #[test]
    fn transient_and_stale_socket_error_classification() {
        let peer_disconnected = ureq::Error::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Peer disconnected",
        ));
        let conn_reset = ureq::Error::Io(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "connection reset by peer",
        ));
        let broken_pipe = ureq::Error::Io(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "broken pipe",
        ));

        assert!(is_transient_ureq_error(&peer_disconnected));
        assert!(is_transient_ureq_error(&conn_reset));
        assert!(is_transient_ureq_error(&broken_pipe));
        assert!(is_transient_ureq_error(&ureq::Error::ConnectionFailed));
        assert!(is_transient_ureq_error(&ureq::Error::HostNotFound));
        assert!(is_transient_ureq_error(&ureq::Error::Timeout(
            ureq::Timeout::Connect
        )));
        assert!(is_transient_ureq_error(&ureq::Error::StatusCode(408)));
        assert!(is_transient_ureq_error(&ureq::Error::StatusCode(429)));
        assert!(is_transient_ureq_error(&ureq::Error::StatusCode(503)));

        assert!(!is_transient_ureq_error(&ureq::Error::StatusCode(401)));
        assert!(!is_transient_ureq_error(&ureq::Error::StatusCode(403)));
        assert!(!is_transient_ureq_error(&ureq::Error::StatusCode(404)));
        assert!(!is_transient_ureq_error(&ureq::Error::BadUri("bad".into())));
        assert!(!is_transient_ureq_error(&ureq::Error::TooManyRedirects));

        assert!(is_stale_socket_disconnect(&peer_disconnected));
        assert!(is_stale_socket_disconnect(&conn_reset));
        assert!(is_stale_socket_disconnect(&broken_pipe));
        assert!(!is_stale_socket_disconnect(&ureq::Error::Timeout(
            ureq::Timeout::Global
        )));
        assert!(!is_stale_socket_disconnect(&ureq::Error::StatusCode(503)));
        assert!(!is_stale_socket_disconnect(&ureq::Error::HostNotFound));
    }

    #[test]
    fn retry_idempotent_backs_off_and_recovers() {
        let mut recorded_sleeps = Vec::new();
        let mut attempts = 0usize;
        let outcome = retry_idempotent_with_sleep(
            MAX_ATTEMPTS,
            None,
            |attempt| {
                attempts += 1;
                match attempt {
                    0 => Err(ureq::Error::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Peer disconnected",
                    ))),
                    1 => Ok((503u16, "busy")),
                    _ => Ok((200u16, "ok")),
                }
            },
            |(status, _)| Some(*status),
            |delay| recorded_sleeps.push(delay),
        )
        .unwrap();

        assert_eq!(outcome, (200, "ok"));
        assert_eq!(attempts, 3);
        assert_eq!(
            recorded_sleeps,
            vec![Duration::from_millis(350), Duration::from_millis(900)]
        );
    }

    #[test]
    fn retry_idempotent_skips_auth_and_not_found() {
        for status in [401u16, 403, 404] {
            let mut recorded_sleeps = Vec::new();
            let mut attempts = 0usize;
            let outcome = retry_idempotent_with_sleep(
                MAX_ATTEMPTS,
                None,
                |_| {
                    attempts += 1;
                    Ok((status, "denied"))
                },
                |(s, _)| Some(*s),
                |delay| recorded_sleeps.push(delay),
            )
            .unwrap();
            assert_eq!(outcome, (status, "denied"));
            assert_eq!(attempts, 1);
            assert!(recorded_sleeps.is_empty());
        }
    }

    #[test]
    fn retry_stale_socket_only_retries_disconnects() {
        let mut recorded_sleeps = Vec::new();
        let mut attempts = 0usize;
        let recovered = retry_stale_socket_with_sleep(
            2,
            None,
            |attempt| {
                attempts += 1;
                if attempt == 0 {
                    Err(ureq::Error::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Peer disconnected",
                    )))
                } else {
                    Ok("sent")
                }
            },
            |delay| recorded_sleeps.push(delay),
        )
        .unwrap();
        assert_eq!(recovered, "sent");
        assert_eq!(attempts, 2);
        assert_eq!(recorded_sleeps, vec![Duration::from_millis(350)]);

        let mut timeout_sleeps = Vec::new();
        let mut timeout_attempts = 0usize;
        let err = retry_stale_socket_with_sleep(
            2,
            None,
            |_| -> Result<&str, ureq::Error> {
                timeout_attempts += 1;
                Err(ureq::Error::Timeout(ureq::Timeout::RecvResponse))
            },
            |delay| timeout_sleeps.push(delay),
        );
        assert!(err.is_err());
        assert_eq!(timeout_attempts, 1);
        assert!(timeout_sleeps.is_empty());
    }

    #[test]
    #[ignore = "needs the network"]
    fn probe_live_endpoint() {
        let report =
            probe("https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64")
                .unwrap();
        assert!(
            report.contains("DNS") && report.contains("HTTPS GET 200"),
            "{report}"
        );
    }
}
