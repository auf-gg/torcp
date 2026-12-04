//! Private minimal SOCKS5 codec used by the exit proxy chain.
//!
//! Ports `EncodeAddress`, `RecvExact`, `SendData`, `Socks5Negotiate`, `Socks5Connect`
//! (client side), `SendReply` and `AcceptClient` (server side) from `ExitProxy.pas`.
//! A private codec is used instead of `crate::net::socks` because the exit proxy needs the raw
//! reply codes, per-step timeouts, the handshake round-trip time and the exact `EP_ERR_*`
//! classification of every failure.

use std::time::{Duration, Instant};

use tcp_core::model::Ping;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{
    EXIT_PROXY_MAX_FIELD_SIZE, ExitProxyFailure, is_ip6, remove_square_brackets, try_parse_ipv4,
};

pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(30_000);
pub(super) const CLIENT_TIMEOUT: Duration = Duration::from_millis(30_000);
/// Bound for a single write; Delphi used blocking sends, we never wait unbounded.
const SEND_TIMEOUT: Duration = Duration::from_millis(30_000);

pub(super) const SOCKS_VERSION: u8 = 5;
const SOCKS_METHOD_NONE: u8 = 0;
const SOCKS_METHOD_PASSWORD: u8 = 2;
const SOCKS_METHOD_REJECT: u8 = 0xFF;
const SOCKS_CMD_CONNECT: u8 = 1;
const SOCKS_ATYP_IPV4: u8 = 1;
const SOCKS_ATYP_DOMAIN: u8 = 3;
const SOCKS_ATYP_IPV6: u8 = 4;
pub(super) const SOCKS_REP_SUCCESS: u8 = 0;
pub(super) const SOCKS_REP_GENERAL_FAILURE: u8 = 1;
pub(super) const SOCKS_REP_NOT_ALLOWED: u8 = 2;
pub(super) const SOCKS_REP_HOST_UNREACHABLE: u8 = 4;
pub(super) const SOCKS_REP_TTL_EXPIRED: u8 = 6;
const SOCKS_REP_COMMAND_NOT_SUPPORTED: u8 = 7;
const SOCKS_REP_ATYP_NOT_SUPPORTED: u8 = 8;

/// `TRecvStatus` minus `rsOk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecvStatus {
    Timeout,
    Closed,
}

/// `RecvErrorCode`.
fn recv_error_code(status: RecvStatus) -> ExitProxyFailure {
    match status {
        RecvStatus::Timeout => ExitProxyFailure::Timeout,
        RecvStatus::Closed => ExitProxyFailure::BadReply,
    }
}

/// `EncodeAddress`: ATYP + address + big-endian port. IPv4 literals are sent as host names
/// when `ipv4_as_domain` is set (Tor then does not warn about applications that give it only
/// an IP address).
pub(super) fn encode_address(host: &str, port: u16, ipv4_as_domain: bool) -> Vec<u8> {
    let host = remove_square_brackets(host);
    let mut out = Vec::new();
    match try_parse_ipv4(host) {
        Some(ip) if !ipv4_as_domain => {
            out.push(SOCKS_ATYP_IPV4);
            out.extend_from_slice(&ip);
        }
        _ => match host.parse::<std::net::Ipv6Addr>() {
            Ok(ip) if is_ip6(host) => {
                out.push(SOCKS_ATYP_IPV6);
                out.extend_from_slice(&ip.octets());
            }
            _ => {
                let data = &host.as_bytes()[..host.len().min(EXIT_PROXY_MAX_FIELD_SIZE)];
                out.push(SOCKS_ATYP_DOMAIN);
                out.push(data.len() as u8);
                out.extend_from_slice(data);
            }
        },
    }
    out.extend_from_slice(&port.to_be_bytes());
    out
}

/// `RecvExact`: exactly `len` bytes within `timeout`.
pub(super) async fn recv_exact<S: AsyncRead + Unpin>(
    stream: &mut S,
    len: usize,
    timeout: Duration,
) -> Result<Vec<u8>, RecvStatus> {
    let mut buf = vec![0u8; len];
    match tokio::time::timeout(timeout, stream.read_exact(&mut buf)).await {
        Err(_) => Err(RecvStatus::Timeout),
        Ok(Err(_)) => Err(RecvStatus::Closed),
        Ok(Ok(_)) => Ok(buf),
    }
}

/// `SendBytes`.
pub(super) async fn send_bytes<S: AsyncWrite + Unpin>(stream: &mut S, data: &[u8]) -> bool {
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, stream.write_all(data)).await,
        Ok(Ok(()))
    )
}

/// Outcome of [`negotiate`]: success when `error == ExitProxyFailure::None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Negotiated {
    pub error: ExitProxyFailure,
    /// Greeting round-trip time (`Ping::None` when the reply was not received).
    pub ping: Ping,
}

fn elapsed_ping(start: Instant) -> Ping {
    let ms = start.elapsed().as_millis().min(u128::from(u16::MAX));
    Ping::Ms(ms as u16)
}

fn truncated(s: &str) -> &[u8] {
    &s.as_bytes()[..s.len().min(EXIT_PROXY_MAX_FIELD_SIZE)]
}

/// `Socks5Negotiate`: method selection plus RFC 1929 user/password when `user` is not empty.
pub(super) async fn negotiate<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    user: &str,
    password: &str,
) -> Negotiated {
    let fail = |error, ping| Negotiated { error, ping };
    let user = truncated(user);
    let password = truncated(password);
    let use_auth = !user.is_empty();

    let greeting: &[u8] = if use_auth {
        &[SOCKS_VERSION, 2, SOCKS_METHOD_NONE, SOCKS_METHOD_PASSWORD]
    } else {
        &[SOCKS_VERSION, 1, SOCKS_METHOD_NONE]
    };
    let start = Instant::now();
    if !send_bytes(stream, greeting).await {
        return fail(ExitProxyFailure::BadReply, Ping::None);
    }
    let data = match recv_exact(stream, 2, HANDSHAKE_TIMEOUT).await {
        Ok(d) => d,
        Err(status) => return fail(recv_error_code(status), Ping::None),
    };
    let ping = elapsed_ping(start);
    if data[0] != SOCKS_VERSION {
        return fail(ExitProxyFailure::BadReply, ping);
    }
    match data[1] {
        SOCKS_METHOD_NONE => {}
        SOCKS_METHOD_PASSWORD => {
            if !use_auth {
                return fail(ExitProxyFailure::AuthRequired, ping);
            }
            let mut req = vec![1, user.len() as u8];
            req.extend_from_slice(user);
            req.push(password.len() as u8);
            req.extend_from_slice(password);
            if !send_bytes(stream, &req).await {
                return fail(ExitProxyFailure::BadReply, ping);
            }
            match recv_exact(stream, 2, HANDSHAKE_TIMEOUT).await {
                Ok(reply) if reply[0] != 1 => return fail(ExitProxyFailure::BadReply, ping),
                Ok(reply) if reply[1] == 0 => {}
                Ok(_) => return fail(ExitProxyFailure::AuthFailed, ping),
                Err(status) => return fail(recv_error_code(status), ping),
            }
        }
        _ => return fail(ExitProxyFailure::AuthRequired, ping),
    }
    fail(ExitProxyFailure::None, ping)
}

/// Outcome of [`connect`]: the request succeeded at protocol level when `error == None`
/// (the `reply` may still be a refusal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ConnectReply {
    pub error: ExitProxyFailure,
    pub reply: u8,
}

/// `Socks5Connect`: sends CONNECT for the encoded `target` and consumes the whole reply.
pub(super) async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    target: &[u8],
    timeout: Duration,
) -> ConnectReply {
    let mut res = ConnectReply {
        error: ExitProxyFailure::BadReply,
        reply: SOCKS_REP_GENERAL_FAILURE,
    };
    let mut req = vec![SOCKS_VERSION, SOCKS_CMD_CONNECT, 0];
    req.extend_from_slice(target);
    if !send_bytes(stream, &req).await {
        return res;
    }
    let head = match recv_exact(stream, 4, timeout).await {
        Ok(h) => h,
        Err(status) => {
            res.error = recv_error_code(status);
            if status == RecvStatus::Timeout {
                res.reply = SOCKS_REP_TTL_EXPIRED;
            }
            return res;
        }
    };
    // Fail closed: the reserved byte must be zero (Delphi did not check it).
    if head[0] != SOCKS_VERSION || head[2] != 0 {
        return res;
    }
    res.reply = head[1];
    let len = match head[3] {
        SOCKS_ATYP_IPV4 => 4,
        SOCKS_ATYP_IPV6 => 16,
        SOCKS_ATYP_DOMAIN => match recv_exact(stream, 1, HANDSHAKE_TIMEOUT).await {
            // A zero-length domain in a reply is malformed (fail closed).
            Ok(l) if l[0] != 0 => usize::from(l[0]),
            Ok(_) => return res,
            Err(status) => {
                res.error = recv_error_code(status);
                return res;
            }
        },
        _ => return res,
    };
    if let Err(status) = recv_exact(stream, len + 2, HANDSHAKE_TIMEOUT).await {
        res.error = recv_error_code(status);
        return res;
    }
    res.error = ExitProxyFailure::None;
    res
}

/// `SendReply`: a reply with a zero IPv4 bind address.
pub(super) async fn send_reply<S: AsyncWrite + Unpin>(stream: &mut S, reply: u8) -> bool {
    let data = [SOCKS_VERSION, reply, 0, SOCKS_ATYP_IPV4, 0, 0, 0, 0, 0, 0];
    send_bytes(stream, &data).await
}

/// `AcceptClient`: server-side handshake (no-auth only, CONNECT only). Returns the encoded
/// target (ATYP + address + port) to be forwarded, or `None` after the connection was
/// refused / failed (the appropriate error reply has already been sent when the protocol
/// calls for one).
pub(super) async fn accept_client<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
) -> Option<Vec<u8>> {
    let head = recv_exact(stream, 2, CLIENT_TIMEOUT).await.ok()?;
    if head[0] != SOCKS_VERSION || head[1] == 0 {
        return None;
    }
    let methods = recv_exact(stream, usize::from(head[1]), CLIENT_TIMEOUT)
        .await
        .ok()?;
    let no_auth = methods.contains(&SOCKS_METHOD_NONE);
    let choice = if no_auth {
        SOCKS_METHOD_NONE
    } else {
        SOCKS_METHOD_REJECT
    };
    if !send_bytes(stream, &[SOCKS_VERSION, choice]).await || !no_auth {
        return None;
    }

    let req = recv_exact(stream, 4, CLIENT_TIMEOUT).await.ok()?;
    // Fail closed: the reserved byte must be zero (Delphi did not check it).
    if req[0] != SOCKS_VERSION || req[2] != 0 {
        return None;
    }
    let command = req[1];
    let atyp = req[3];
    let mut target = vec![atyp];
    let len = match atyp {
        SOCKS_ATYP_IPV4 => 4,
        SOCKS_ATYP_IPV6 => 16,
        SOCKS_ATYP_DOMAIN => {
            let l = recv_exact(stream, 1, CLIENT_TIMEOUT).await.ok()?[0];
            if l == 0 {
                return None;
            }
            target.push(l);
            usize::from(l)
        }
        _ => {
            send_reply(stream, SOCKS_REP_ATYP_NOT_SUPPORTED).await;
            return None;
        }
    };
    let rest = recv_exact(stream, len + 2, CLIENT_TIMEOUT).await.ok()?;
    target.extend_from_slice(&rest);
    if command != SOCKS_CMD_CONNECT {
        send_reply(stream, SOCKS_REP_COMMAND_NOT_SUPPORTED).await;
        return None;
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn invalid_auth_version_is_not_success() {
        let (mut client, mut server) = duplex(128);
        let upstream = tokio::spawn(async move {
            assert_eq!(
                recv_exact(&mut server, 4, HANDSHAKE_TIMEOUT).await,
                Ok(vec![5, 2, 0, 2])
            );
            server.write_all(&[5, 2]).await.unwrap();
            assert_eq!(
                recv_exact(&mut server, 6, HANDSHAKE_TIMEOUT).await,
                Ok(vec![1, 1, b'u', 2, b'p', b'w'])
            );
            server.write_all(&[5, 0]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut client, "u", "pw").await.error,
            ExitProxyFailure::BadReply
        );
        upstream.await.unwrap();
    }

    #[test]
    fn encode_ipv4_ipv6_domain() {
        assert_eq!(
            encode_address("1.2.3.4", 0x0102, false),
            vec![1, 1, 2, 3, 4, 1, 2]
        );
        let d = encode_address("1.2.3.4", 80, true);
        assert_eq!(&d[..2], &[3, 7]);
        assert_eq!(&d[2..9], b"1.2.3.4");
        let v6 = encode_address("[::1]", 443, true);
        assert_eq!(v6[0], 4);
        assert_eq!(v6.len(), 1 + 16 + 2);
        assert_eq!(v6[16], 1);
        let long = "a".repeat(300);
        let d = encode_address(&long, 1, false);
        assert_eq!(d[1], 255);
        assert_eq!(d.len(), 2 + 255 + 2);
    }

    #[tokio::test]
    async fn negotiate_none_and_ping() {
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let g = recv_exact(&mut s, 3, Duration::from_secs(1)).await.unwrap();
            assert_eq!(g, vec![5, 1, 0]);
            s.write_all(&[5, 0]).await.unwrap();
        });
        let r = negotiate(&mut c, "", "").await;
        assert_eq!(r.error, ExitProxyFailure::None);
        assert!(matches!(r.ping, Ping::Ms(_)));
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn negotiate_auth_paths() {
        // success
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let g = recv_exact(&mut s, 4, Duration::from_secs(1)).await.unwrap();
            assert_eq!(g, vec![5, 2, 0, 2]);
            s.write_all(&[5, 2]).await.unwrap();
            let a = recv_exact(&mut s, 3 + 1 + 2, Duration::from_secs(1))
                .await
                .unwrap();
            assert_eq!(a, vec![1, 1, b'u', 2, b'p', b'w']);
            s.write_all(&[1, 0]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut c, "u", "pw").await.error,
            ExitProxyFailure::None
        );
        srv.await.unwrap();

        // rejected credentials
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 4, Duration::from_secs(1)).await.unwrap();
            s.write_all(&[5, 2]).await.unwrap();
            let _ = recv_exact(&mut s, 6, Duration::from_secs(1)).await.unwrap();
            s.write_all(&[1, 1]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut c, "u", "pw").await.error,
            ExitProxyFailure::AuthFailed
        );
        srv.await.unwrap();

        // server wants password but none configured
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3, Duration::from_secs(1)).await.unwrap();
            s.write_all(&[5, 2]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut c, "", "").await.error,
            ExitProxyFailure::AuthRequired
        );
        srv.await.unwrap();

        // no acceptable method
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3, Duration::from_secs(1)).await.unwrap();
            s.write_all(&[5, 0xFF]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut c, "", "").await.error,
            ExitProxyFailure::AuthRequired
        );
        srv.await.unwrap();

        // wrong version and closed connection
        let (mut c, mut s) = duplex(64);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3, Duration::from_secs(1)).await.unwrap();
            s.write_all(&[4, 0]).await.unwrap();
        });
        assert_eq!(
            negotiate(&mut c, "", "").await.error,
            ExitProxyFailure::BadReply
        );
        srv.await.unwrap();
        let (mut c, s) = duplex(64);
        drop(s);
        let r = negotiate(&mut c, "", "").await;
        assert_eq!(r.error, ExitProxyFailure::BadReply);
        assert_eq!(r.ping, Ping::None);
    }

    #[tokio::test]
    async fn connect_reads_whole_reply_and_reports_timeout() {
        let (mut c, mut s) = duplex(256);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3 + 1 + 1 + 3 + 2, Duration::from_secs(1))
                .await
                .unwrap();
            s.write_all(&[5, 5, 0, 3, 2, b'a', b'b', 0, 80])
                .await
                .unwrap();
        });
        let t = encode_address("abc", 80, false);
        let r = connect(&mut c, &t, Duration::from_secs(1)).await;
        assert_eq!(
            r,
            ConnectReply {
                error: ExitProxyFailure::None,
                reply: 5
            }
        );
        srv.await.unwrap();

        let (mut c, _s) = duplex(256);
        let r = connect(&mut c, &t, Duration::from_millis(50)).await;
        assert_eq!(r.error, ExitProxyFailure::Timeout);
        assert_eq!(r.reply, SOCKS_REP_TTL_EXPIRED);
    }

    #[tokio::test]
    async fn malformed_reserved_byte_and_empty_domain_are_rejected() {
        let t = encode_address("abc", 80, false);
        // reply with RSV != 0
        let (mut c, mut s) = duplex(256);
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3 + t.len(), Duration::from_secs(1))
                .await
                .unwrap();
            s.write_all(&[5, 0, 1, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        });
        let t = encode_address("abc", 80, false);
        let r = connect(&mut c, &t, Duration::from_secs(1)).await;
        assert_eq!(r.error, ExitProxyFailure::BadReply);
        srv.await.unwrap();

        // reply with a zero-length domain
        let (mut c, mut s) = duplex(256);
        let t2 = t.clone();
        let srv = tokio::spawn(async move {
            let _ = recv_exact(&mut s, 3 + t2.len(), Duration::from_secs(1))
                .await
                .unwrap();
            s.write_all(&[5, 0, 0, 3, 0, 0, 80]).await.unwrap();
        });
        let r = connect(&mut c, &t, Duration::from_secs(1)).await;
        assert_eq!(r.error, ExitProxyFailure::BadReply);
        srv.await.unwrap();

        // client request with RSV != 0
        let (mut c, mut s) = duplex(256);
        let cli = tokio::spawn(async move {
            c.write_all(&[5, 1, 0]).await.unwrap();
            let _ = recv_exact(&mut c, 2, Duration::from_secs(1)).await.unwrap();
            c.write_all(&[5, 1, 7, 1, 1, 2, 3, 4, 0, 80]).await.unwrap();
        });
        assert!(accept_client(&mut s).await.is_none());
        cli.await.unwrap();
    }

    #[tokio::test]
    async fn accept_client_parses_connect_and_rejects_bind() {
        let (mut c, mut s) = duplex(256);
        let cli = tokio::spawn(async move {
            c.write_all(&[5, 2, 2, 0]).await.unwrap();
            assert_eq!(
                recv_exact(&mut c, 2, Duration::from_secs(1)).await.unwrap(),
                vec![5, 0]
            );
            c.write_all(&[5, 1, 0, 3, 3, b'a', b'.', b'b', 1, 187])
                .await
                .unwrap();
        });
        let t = accept_client(&mut s).await.unwrap();
        assert_eq!(t, vec![3, 3, b'a', b'.', b'b', 1, 187]);
        cli.await.unwrap();

        let (mut c, mut s) = duplex(256);
        let cli = tokio::spawn(async move {
            c.write_all(&[5, 1, 0]).await.unwrap();
            let _ = recv_exact(&mut c, 2, Duration::from_secs(1)).await.unwrap();
            c.write_all(&[5, 2, 0, 1, 1, 2, 3, 4, 0, 80]).await.unwrap();
            let r = recv_exact(&mut c, 10, Duration::from_secs(1))
                .await
                .unwrap();
            assert_eq!(r[1], SOCKS_REP_COMMAND_NOT_SUPPORTED);
        });
        assert!(accept_client(&mut s).await.is_none());
        cli.await.unwrap();

        // no "no authentication" method offered
        let (mut c, mut s) = duplex(256);
        let cli = tokio::spawn(async move {
            c.write_all(&[5, 1, 2]).await.unwrap();
            let r = recv_exact(&mut c, 2, Duration::from_secs(1)).await.unwrap();
            assert_eq!(r, vec![5, 0xFF]);
        });
        assert!(accept_client(&mut s).await.is_none());
        cli.await.unwrap();

        // unsupported address type
        let (mut c, mut s) = duplex(256);
        let cli = tokio::spawn(async move {
            c.write_all(&[5, 1, 0]).await.unwrap();
            let _ = recv_exact(&mut c, 2, Duration::from_secs(1)).await.unwrap();
            c.write_all(&[5, 1, 0, 9]).await.unwrap();
            let r = recv_exact(&mut c, 10, Duration::from_secs(1))
                .await
                .unwrap();
            assert_eq!(r[1], SOCKS_REP_ATYP_NOT_SUPPORTED);
        });
        assert!(accept_client(&mut s).await.is_none());
        cli.await.unwrap();
    }
}
