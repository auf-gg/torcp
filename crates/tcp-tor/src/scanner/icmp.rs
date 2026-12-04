//! ICMP echo backends: Linux unprivileged ICMP datagram sockets, Windows `IcmpSendEcho2`.

use std::net::IpAddr;
use std::time::Duration;

/// Result of one echo attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IcmpOutcome {
    /// Echo reply received after this round-trip time.
    Reply(Duration),
    /// ICMP works but the host did not answer in time (or answered with an error).
    NoReply,
    /// ICMP cannot be used here (no permission, unsupported family/platform): use the
    /// TCP-RTT fallback.
    Unavailable,
}

/// Sends one echo request to `ip` and waits at most `timeout`.
pub(super) async fn echo(ip: IpAddr, timeout: Duration) -> IcmpOutcome {
    #[cfg(unix)]
    {
        unix::echo(ip, timeout).await
    }
    #[cfg(windows)]
    {
        windows::echo(ip, timeout).await
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (ip, timeout);
        IcmpOutcome::Unavailable
    }
}

/// Internet checksum (RFC 1071) of an ICMP message.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let (pairs, rest) = data.as_chunks::<2>();
    for c in pairs {
        sum += u32::from(u16::from_be_bytes(*c));
    }
    if let [last] = rest {
        sum += u32::from(*last) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(unix)]
mod unix {
    use std::io;
    use std::mem;
    use std::net::IpAddr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    use super::{IcmpOutcome, checksum};

    /// Latched when a socket could not be created for permission reasons, so later pings go
    /// straight to the fallback without a syscall per target.
    static DENIED: AtomicBool = AtomicBool::new(false);

    const PAYLOAD: &[u8; 16] = b"TorControlPanel!";

    pub(super) async fn echo(ip: IpAddr, timeout: Duration) -> IcmpOutcome {
        if DENIED.load(Ordering::Relaxed) {
            return IcmpOutcome::Unavailable;
        }
        let fd = match open_socket(ip) {
            Ok(fd) => fd,
            Err(e) => {
                if matches!(
                    e.raw_os_error(),
                    Some(libc::EACCES | libc::EPERM | libc::EPROTONOSUPPORT | libc::EAFNOSUPPORT)
                ) {
                    DENIED.store(true, Ordering::Relaxed);
                }
                return IcmpOutcome::Unavailable;
            }
        };
        // SAFETY: `fd` is an owned, open, non-blocking socket that nothing else registers or
        // closes; ownership moves into the AsyncFd.
        let Ok(afd) = (unsafe { AsyncFd::register(fd) }) else {
            return IcmpOutcome::Unavailable;
        };
        match tokio::time::timeout(timeout, exchange(&afd, ip)).await {
            Ok(Ok(rtt)) => IcmpOutcome::Reply(rtt),
            Ok(Err(e)) if is_unavailable(&e) => IcmpOutcome::Unavailable,
            _ => IcmpOutcome::NoReply,
        }
    }

    /// Errors that mean "this host cannot be pinged with ICMP here" rather than "no answer".
    fn is_unavailable(e: &io::Error) -> bool {
        matches!(
            e.raw_os_error(),
            Some(libc::EACCES | libc::EPERM | libc::EAFNOSUPPORT)
        )
    }

    fn open_socket(ip: IpAddr) -> io::Result<OwnedFd> {
        let (domain, proto) = match ip {
            IpAddr::V4(_) => (libc::AF_INET, libc::IPPROTO_ICMP),
            IpAddr::V6(_) => (libc::AF_INET6, libc::IPPROTO_ICMPV6),
        };
        // SAFETY: plain socket(2) call; the returned descriptor is owned immediately.
        let raw = unsafe {
            libc::socket(
                domain,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                proto,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a freshly created, valid descriptor not owned by anything else.
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }

    fn build_request(v6: bool, seq: u16) -> Vec<u8> {
        let mut p = Vec::with_capacity(8 + PAYLOAD.len());
        p.push(if v6 { 128 } else { 8 });
        p.push(0);
        p.extend_from_slice(&[0, 0]); // checksum (the kernel recomputes it for ping sockets)
        p.extend_from_slice(&[0, 0]); // identifier (overwritten by the kernel)
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(PAYLOAD);
        if !v6 {
            let c = checksum(&p).to_be_bytes();
            p[2] = c[0];
            p[3] = c[1];
        }
        p
    }

    /// Parses a datagram received on a ping socket (no IP header); `true` for an echo reply
    /// with the expected sequence number.
    pub(super) fn is_reply(v6: bool, data: &[u8], seq: u16) -> bool {
        let want = if v6 { 129 } else { 0 };
        data.len() >= 8
            && data[0] == want
            && data[1] == 0
            && u16::from_be_bytes([data[6], data[7]]) == seq
    }

    fn send_to(fd: &OwnedFd, ip: IpAddr, packet: &[u8]) -> io::Result<()> {
        // SAFETY: the sockaddr structs are zero-initialised, fully set for their family and
        // passed with their exact sizes; `packet` outlives the call.
        let n = unsafe {
            match ip {
                IpAddr::V4(v4) => {
                    let mut sa: libc::sockaddr_in = mem::zeroed();
                    sa.sin_family = libc::AF_INET as libc::sa_family_t;
                    sa.sin_addr.s_addr = u32::from_ne_bytes(v4.octets());
                    libc::sendto(
                        fd.as_raw_fd(),
                        packet.as_ptr().cast(),
                        packet.len(),
                        0,
                        (&raw const sa).cast(),
                        mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                    )
                }
                IpAddr::V6(v6) => {
                    let mut sa: libc::sockaddr_in6 = mem::zeroed();
                    sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                    sa.sin6_addr.s6_addr = v6.octets();
                    libc::sendto(
                        fd.as_raw_fd(),
                        packet.as_ptr().cast(),
                        packet.len(),
                        0,
                        (&raw const sa).cast(),
                        mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                    )
                }
            }
        };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn recv(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: `buf` is a valid writable slice of the given length.
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    async fn exchange(afd: &AsyncFd<OwnedFd>, ip: IpAddr) -> io::Result<Duration> {
        let v6 = ip.is_ipv6();
        let seq = (std::process::id() as u16) ^ (Instant::now().elapsed().subsec_nanos() as u16);
        let packet = build_request(v6, seq);
        let started = Instant::now();
        afd.async_io(Interest::WRITABLE, |fd| send_to(fd, ip, &packet))
            .await?;
        let mut buf = [0u8; 1500];
        loop {
            let n = afd
                .async_io(Interest::READABLE, |fd| recv(fd, &mut buf))
                .await?;
            if is_reply(v6, &buf[..n], seq) {
                return Ok(started.elapsed());
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn request_layout() {
            let p = build_request(false, 0x1234);
            assert_eq!(p[0], 8);
            assert_eq!(&p[6..8], &[0x12, 0x34]);
            assert_eq!(checksum(&p), 0, "valid checksum folds to zero");
            assert_eq!(build_request(true, 1)[0], 128);
        }

        #[test]
        fn reply_matching() {
            let mut r = vec![0, 0, 0, 0, 0, 7, 0x12, 0x34];
            assert!(is_reply(false, &r, 0x1234));
            assert!(!is_reply(false, &r, 0x1235));
            r[0] = 3; // destination unreachable
            assert!(!is_reply(false, &r, 0x1234));
            r[0] = 129;
            assert!(is_reply(true, &r, 0x1234));
            assert!(!is_reply(false, &r[..4], 0));
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::net::IpAddr;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, IP_SUCCESS, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2,
    };

    use super::IcmpOutcome;

    const PAYLOAD: &[u8; 16] = b"TorControlPanel!";

    pub(super) async fn echo(ip: IpAddr, timeout: Duration) -> IcmpOutcome {
        let IpAddr::V4(v4) = ip else {
            return IcmpOutcome::Unavailable;
        };
        // `IcmpSendEcho2` without an event/APC is synchronous: run it off the async workers.
        // The call is bounded by `timeout` (plus scheduling slack).
        let ms = u32::try_from(timeout.as_millis())
            .unwrap_or(u32::MAX)
            .max(1);
        match tokio::task::spawn_blocking(move || blocking_echo(v4.octets(), ms)).await {
            Ok(o) => o,
            Err(_) => IcmpOutcome::NoReply,
        }
    }

    fn blocking_echo(octets: [u8; 4], timeout_ms: u32) -> IcmpOutcome {
        // SAFETY: IcmpCreateFile has no preconditions; the handle is closed below.
        let handle = unsafe { IcmpCreateFile() };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return IcmpOutcome::Unavailable;
        }
        // Reply buffer: ICMP_ECHO_REPLY + payload + 8 bytes of ICMP error data (+ slack),
        // 8-byte aligned.
        let size = std::mem::size_of::<ICMP_ECHO_REPLY>() + PAYLOAD.len() + 8 + 64;
        let mut reply = vec![0u64; size.div_ceil(8)];
        let started = Instant::now();
        // SAFETY: `reply` is writable for `size` bytes; the request buffer is valid for the
        // call; null event/APC/options make the call synchronous.
        let count = unsafe {
            IcmpSendEcho2(
                handle,
                std::ptr::null_mut(),
                None,
                std::ptr::null(),
                u32::from_ne_bytes(octets),
                PAYLOAD.as_ptr().cast(),
                PAYLOAD.len() as u16,
                std::ptr::null(),
                reply.as_mut_ptr().cast(),
                (reply.len() * 8) as u32,
                timeout_ms,
            )
        };
        let outcome = if count > 0 {
            // SAFETY: the buffer is 8-byte aligned, large enough, and was initialised by the
            // successful call above.
            let r = unsafe { &*(reply.as_ptr().cast::<ICMP_ECHO_REPLY>()) };
            if r.Status == IP_SUCCESS {
                IcmpOutcome::Reply(
                    Duration::from_millis(u64::from(r.RoundTripTime)).max(Duration::ZERO),
                )
            } else {
                IcmpOutcome::NoReply
            }
        } else {
            let _ = started;
            IcmpOutcome::NoReply
        };
        // SAFETY: `handle` came from IcmpCreateFile and is closed exactly once.
        unsafe { IcmpCloseHandle(handle) };
        outcome
    }
}
