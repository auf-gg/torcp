//! Single-shot probes: `PortTCPIsOpen` (Functions.pas 3113) and `SendPing` / `TPing`
//! (Main.pas 1853).

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use tcp_core::model::Ping;
use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout as with_timeout;

use super::icmp::{self, IcmpOutcome};

/// Ports tried by the TCP-RTT ping fallback when the caller has no port hint.
const FALLBACK_PORTS: [u16; 2] = [443, 80];

/// `PortTCPIsOpen`: `true` when a TCP connection to `host:port` succeeds within `timeout`.
///
/// `host` may be an IP literal or a name (name resolution is included in the timeout). The
/// socket is closed with a zero linger (RST), as `Socket.SetLinger(True, 0)` in Delphi.
pub async fn port_tcp_is_open(host: &str, port: u16, timeout: Duration) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return port_tcp_is_open_addr(ip, port, timeout).await;
    }
    let started = Instant::now();
    let resolved = with_timeout(timeout, lookup_host((host, port))).await;
    let addr = match resolved {
        Ok(Ok(mut it)) => it.next(),
        _ => None,
    };
    match addr {
        Some(addr) => connect_ok(addr, timeout.saturating_sub(started.elapsed())).await,
        None => false,
    }
}

/// [`port_tcp_is_open`] for an already parsed address.
pub async fn port_tcp_is_open_addr(ip: IpAddr, port: u16, timeout: Duration) -> bool {
    connect_ok(SocketAddr::new(ip, port), timeout).await
}

async fn connect_ok(addr: SocketAddr, timeout: Duration) -> bool {
    match with_timeout(timeout, TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            let _ = stream.set_zero_linger();
            true
        }
        _ => false,
    }
}

/// How a [`PingResult`] was measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PingMethod {
    /// ICMP echo round trip.
    Icmp,
    /// TCP handshake round trip (opt-in fallback; includes `ECONNREFUSED` replies). Not
    /// comparable with ICMP values, so callers may want to store/show it differently.
    TcpConnect,
}

/// Behaviour when ICMP cannot be used (no raw/ping-socket permission, IPv6 on Windows...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PingFallback {
    /// Do not measure: the result is [`Ping::None`] with `method == None`. **Default.**
    #[default]
    Disabled,
    /// Measure the TCP handshake RTT. `port_hint` is tried first, then `443` and `80`.
    TcpConnect { port_hint: Option<u16> },
}

/// Outcome of [`send_ping`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingResult {
    /// `Ms(rtt)`, `Dead` (no reply) or `None` (not measured: ICMP unavailable and no fallback).
    pub ping: Ping,
    /// Which mechanism produced `ping`; `None` when nothing could be measured.
    pub method: Option<PingMethod>,
}

/// `SendPing`: round-trip time to `ip`; [`Ping::Dead`] (`PING_DEAD`) when there is no reply
/// within `timeout`.
///
/// ICMP echo is used where available (Windows `IcmpSendEcho2`; Linux unprivileged ICMP
/// datagram socket, which needs `net.ipv4.ping_group_range` to include the user's group).
/// When ICMP is unavailable the behaviour is chosen by `fallback`; by default nothing is
/// measured so a TCP RTT is never silently mixed with ICMP values.
pub async fn send_ping(ip: IpAddr, timeout: Duration, fallback: PingFallback) -> PingResult {
    match icmp::echo(ip, timeout).await {
        IcmpOutcome::Reply(rtt) => PingResult {
            ping: to_ping(rtt),
            method: Some(PingMethod::Icmp),
        },
        IcmpOutcome::NoReply => PingResult {
            ping: Ping::Dead,
            method: Some(PingMethod::Icmp),
        },
        IcmpOutcome::Unavailable => match fallback {
            PingFallback::Disabled => PingResult {
                ping: Ping::None,
                method: None,
            },
            PingFallback::TcpConnect { port_hint } => PingResult {
                ping: tcp_rtt(ip, timeout, port_hint).await,
                method: Some(PingMethod::TcpConnect),
            },
        },
    }
}

fn to_ping(rtt: Duration) -> Ping {
    // `PingTime` is whole milliseconds; the model stores u16, the highest value is kept
    // below `u16::MAX` so it can never be confused with a sentinel.
    Ping::Ms(u16::try_from(rtt.as_millis()).unwrap_or(u16::MAX - 1))
}

/// TCP-handshake RTT: success or `ECONNREFUSED` both mean the host answered.
async fn tcp_rtt(ip: IpAddr, timeout: Duration, hint: Option<u16>) -> Ping {
    let mut ports: Vec<u16> = Vec::with_capacity(3);
    if let Some(p) = hint.filter(|p| *p != 0) {
        ports.push(p);
    }
    for p in FALLBACK_PORTS {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    let deadline = Instant::now() + timeout;
    for port in ports {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let started = Instant::now();
        match with_timeout(left, TcpStream::connect(SocketAddr::new(ip, port))).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_zero_linger();
                return to_ping(started.elapsed());
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                return to_ping(started.elapsed());
            }
            _ => {}
        }
    }
    Ping::Dead
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn open_port_detected() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_tcp_is_open("127.0.0.1", port, Duration::from_secs(2)).await);
    }

    #[tokio::test]
    async fn closed_port_detected() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(!port_tcp_is_open("127.0.0.1", port, Duration::from_secs(2)).await);
    }

    #[tokio::test]
    async fn bracketed_ipv6_literal_is_parsed() {
        if let Ok(l) = TcpListener::bind("[::1]:0").await {
            let port = l.local_addr().unwrap().port();
            assert!(port_tcp_is_open("[::1]", port, Duration::from_secs(2)).await);
        }
    }

    #[tokio::test]
    async fn tcp_fallback_rtt_counts_refused_as_alive() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let p = tcp_rtt(
            "127.0.0.1".parse().unwrap(),
            Duration::from_secs(2),
            Some(port),
        )
        .await;
        assert!(matches!(p, Ping::Ms(_)));
        drop(l);
        // Windows repeats a refused connection for about two seconds before it reports it.
        let p = tcp_rtt(
            "127.0.0.1".parse().unwrap(),
            Duration::from_secs(10),
            Some(port),
        )
        .await;
        assert!(
            matches!(p, Ping::Ms(_)),
            "refused loopback connection is a reply"
        );
    }

    #[tokio::test]
    async fn send_ping_loopback_answers() {
        let ip = "127.0.0.1".parse().unwrap();
        let r = send_ping(
            ip,
            Duration::from_secs(2),
            PingFallback::TcpConnect { port_hint: None },
        )
        .await;
        assert!(matches!(r.ping, Ping::Ms(_)), "{r:?}");
        assert!(r.method.is_some());
    }

    #[tokio::test]
    async fn fallback_is_opt_in() {
        let ip = "127.0.0.1".parse().unwrap();
        let r = send_ping(ip, Duration::from_secs(2), PingFallback::Disabled).await;
        match r.method {
            Some(PingMethod::Icmp) => assert!(matches!(r.ping, Ping::Ms(_))),
            Some(PingMethod::TcpConnect) => panic!("fallback used while disabled"),
            None => assert_eq!(r.ping, Ping::None),
        }
    }

    #[test]
    fn rtt_is_clamped() {
        assert_eq!(to_ping(Duration::from_millis(12)), Ping::Ms(12));
        assert_eq!(to_ping(Duration::from_secs(1000)), Ping::Ms(u16::MAX - 1));
    }
}
