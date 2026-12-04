//! Port of `TDNSSendThread.Execute` (Main.pas) and the DNS part of
//! `TTcp.GetDNSExternalAddress`: ask OpenDNS for `myip.opendns.com` (A record) at
//! `resolver1.opendns.com`, which answers with the caller's external IPv4 address.
//!
//! Like Synapse's `TDNSSend` the resolver host name itself is resolved with the system
//! resolver and the query goes over plain UDP (this deliberately bypasses Tor: the point is
//! the machine's own address). Deviation: if the system resolver cannot resolve
//! `resolver1.opendns.com`, the well-known address `208.67.222.222` is used.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use rand::RngExt;
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::timeout;

pub const RESOLVER_HOST: &str = "resolver1.opendns.com";
pub const QUERY_NAME: &str = "myip.opendns.com";
const RESOLVER_FALLBACK: Ipv4Addr = Ipv4Addr::new(208, 67, 222, 222);
/// Largest datagram accepted (classic UDP DNS limit plus EDNS-free headroom).
const MAX_DATAGRAM: usize = 4096;

/// DNS lookup failure.
#[derive(Debug, thiserror::Error)]
pub enum DnsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("DNS request timed out")]
    Timeout,
    #[error("malformed DNS response")]
    BadResponse,
    #[error("DNS server returned error code {0}")]
    Rcode(u8),
    #[error("invalid DNS name")]
    InvalidName,
}

/// Builds a recursive A/IN query packet.
pub fn build_query(id: u16, name: &str) -> Result<Vec<u8>, DnsError> {
    let mut p = Vec::with_capacity(32 + name.len());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD, QDCOUNT=1
    for label in name.trim_end_matches('.').split('.') {
        let b = label.as_bytes();
        if b.is_empty() || b.len() > 63 {
            return Err(DnsError::InvalidName);
        }
        p.push(b.len() as u8);
        p.extend_from_slice(b);
    }
    p.push(0);
    p.extend_from_slice(&[0, 1, 0, 1]); // QTYPE A, QCLASS IN
    if p.len() > 512 {
        return Err(DnsError::InvalidName);
    }
    Ok(p)
}

/// Skips a (possibly compressed) name; returns the offset after it.
fn skip_name(buf: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *buf.get(pos)?;
        if len & 0xC0 == 0xC0 {
            buf.get(pos + 1)?;
            return Some(pos + 2);
        }
        if len & 0xC0 != 0 {
            return None;
        }
        pos += 1;
        if len == 0 {
            return Some(pos);
        }
        pos += len as usize;
    }
}

/// Parses a response and returns every A record address. Checks the transaction id.
pub fn parse_response(id: u16, buf: &[u8]) -> Result<Vec<Ipv4Addr>, DnsError> {
    let be16 =
        |o: usize| -> Option<u16> { Some(u16::from_be_bytes([*buf.get(o)?, *buf.get(o + 1)?])) };
    let bad = || DnsError::BadResponse;
    if be16(0).ok_or_else(bad)? != id {
        return Err(DnsError::BadResponse);
    }
    let flags = be16(2).ok_or_else(bad)?;
    if flags & 0x8000 == 0 {
        return Err(DnsError::BadResponse);
    }
    let rcode = (flags & 0x000F) as u8;
    if rcode != 0 {
        return Err(DnsError::Rcode(rcode));
    }
    let qd = be16(4).ok_or_else(bad)?;
    let an = be16(6).ok_or_else(bad)?;
    let mut pos = 12;
    for _ in 0..qd {
        pos = skip_name(buf, pos).ok_or_else(bad)? + 4;
    }
    let mut out = Vec::new();
    for _ in 0..an {
        pos = skip_name(buf, pos).ok_or_else(bad)?;
        let rtype = be16(pos).ok_or_else(bad)?;
        let rdlen = be16(pos + 8).ok_or_else(bad)? as usize;
        pos += 10;
        let data = buf.get(pos..pos + rdlen).ok_or_else(bad)?;
        if rtype == 1 && rdlen == 4 {
            out.push(Ipv4Addr::new(data[0], data[1], data[2], data[3]));
        }
        pos += rdlen;
    }
    Ok(out)
}

/// Sends one A query for `name` to `server` and returns the A records.
pub async fn query_a(
    server: SocketAddr,
    name: &str,
    limit: Duration,
) -> Result<Vec<Ipv4Addr>, DnsError> {
    let id: u16 = rand::rng().random();
    let packet = build_query(id, name)?;
    let bind: SocketAddr = if server.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        ([0u16; 8], 0).into()
    };
    let sock = UdpSocket::bind(bind).await?;
    sock.connect(server).await?;
    let work = async {
        sock.send(&packet).await?;
        let mut buf = vec![0u8; MAX_DATAGRAM];
        loop {
            let n = sock.recv(&mut buf).await?;
            match parse_response(id, &buf[..n]) {
                // Ignore datagrams with a foreign transaction id (spoof/late), keep waiting.
                Err(DnsError::BadResponse) => continue,
                other => return Ok::<_, DnsError>(other),
            }
        }
    };
    match timeout(limit, work).await {
        Ok(r) => r?,
        Err(_) => Err(DnsError::Timeout),
    }
}

/// `GetDNSExternalAddress` network part. Returns the text Delphi stored in `ServerIPv4`
/// (`Trim(ls.Text)`: answers joined by line breaks; empty when there were none).
pub async fn get_external_address(limit: Duration) -> Result<String, DnsError> {
    let server = match timeout(limit, lookup_host((RESOLVER_HOST, 53))).await {
        Ok(Ok(mut it)) => it.find(|a| a.is_ipv4()),
        _ => None,
    }
    .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(RESOLVER_FALLBACK), 53));
    let ips = query_a(server, QUERY_NAME, limit).await?;
    Ok(ips
        .iter()
        .map(Ipv4Addr::to_string)
        .collect::<Vec<_>>()
        .join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(id: u16, ip: [u8; 4]) -> Vec<u8> {
        let mut r = build_query(id, QUERY_NAME).unwrap();
        r[2] = 0x81;
        r[3] = 0x80;
        r[7] = 1; // ANCOUNT
        r.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        r.extend_from_slice(&ip);
        r
    }

    #[test]
    fn query_layout() {
        let q = build_query(0x1234, "a.bc").unwrap();
        assert_eq!(&q[..4], &[0x12, 0x34, 1, 0]);
        assert_eq!(&q[12..], &[1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]);
        assert!(build_query(1, "a..b").is_err());
        assert!(build_query(1, &"x".repeat(64)).is_err());
    }

    #[test]
    fn parses_answer_with_compression() {
        let r = answer(7, [1, 2, 3, 4]);
        assert_eq!(
            parse_response(7, &r).unwrap(),
            vec![Ipv4Addr::new(1, 2, 3, 4)]
        );
        assert!(matches!(parse_response(8, &r), Err(DnsError::BadResponse)));
    }

    #[test]
    fn rejects_garbage_and_errors() {
        assert!(parse_response(1, &[]).is_err());
        assert!(
            parse_response(1, &[0, 1, 0x81, 0x80, 0, 1, 0xFF, 0xFF, 0, 0, 0, 0, 0xC0]).is_err()
        );
        let mut r = answer(7, [1, 2, 3, 4]);
        r[3] = 0x83;
        assert!(matches!(parse_response(7, &r), Err(DnsError::Rcode(3))));
        let mut r = answer(7, [1, 2, 3, 4]);
        r.truncate(r.len() - 2);
        assert!(parse_response(7, &r).is_err());
    }

    #[tokio::test]
    async fn query_against_fake_server() {
        let srv = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let (n, from) = srv.recv_from(&mut buf).await.unwrap();
            let id = u16::from_be_bytes([buf[0], buf[1]]);
            assert!(n > 12);
            // a bogus datagram first, then the real one
            srv.send_to(&answer(id.wrapping_add(1), [9, 9, 9, 9]), from)
                .await
                .unwrap();
            srv.send_to(&answer(id, [5, 6, 7, 8]), from).await.unwrap();
        });
        let r = query_a(addr, QUERY_NAME, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(r, vec![Ipv4Addr::new(5, 6, 7, 8)]);
    }

    #[tokio::test]
    async fn query_times_out() {
        let srv = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        let e = query_a(addr, QUERY_NAME, Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(matches!(e, DnsError::Timeout));
    }
}
