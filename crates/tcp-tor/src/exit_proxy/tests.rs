//! Integration tests with a fake Tor SOCKS port that also plays the exit proxy on the same
//! stream (exactly what the chain looks like on the wire).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tcp_core::model::Ping;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::socks5::{encode_address, recv_exact};
use super::*;

const T: Duration = Duration::from_secs(5);

/// What the fake Tor saw.
#[derive(Debug, Default, Clone)]
struct Seen {
    tor_user: String,
    tor_pass: String,
    /// Raw ATYP + address (without port) of the request to the exit proxy.
    proxy_target: Vec<u8>,
    proxy_user: Option<String>,
    final_target: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Everything succeeds, then echo.
    Ok,
    /// Tor refuses to reach the exit proxy (reply 5).
    TorRefuses,
    /// Exit proxy rejects the credentials.
    BadAuth,
    /// Exit proxy refuses the target (reply 5).
    ProxyRefuses,
    /// Exit proxy requires authentication but the greeting offers none.
    NeedsAuth,
}

async fn read_addr(s: &mut TcpStream) -> Vec<u8> {
    let head = recv_exact(s, 4, T).await.unwrap();
    assert_eq!(&head[..3], &[5, 1, 0]);
    let mut out = vec![head[3]];
    let len = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let l = recv_exact(s, 1, T).await.unwrap()[0];
            out.push(l);
            usize::from(l)
        }
        other => panic!("bad atyp {other}"),
    };
    out.extend(recv_exact(s, len, T).await.unwrap());
    let _port = recv_exact(s, 2, T).await.unwrap();
    out
}

async fn serve_fake(mut s: TcpStream, mode: Mode, seen: Arc<std::sync::Mutex<Seen>>) {
    // Tor side: password auth.
    let g = recv_exact(&mut s, 2, T).await.unwrap();
    recv_exact(&mut s, usize::from(g[1]), T).await.unwrap();
    s.write_all(&[5, 2]).await.unwrap();
    let h = recv_exact(&mut s, 2, T).await.unwrap();
    let user = recv_exact(&mut s, usize::from(h[1]), T).await.unwrap();
    let pl = recv_exact(&mut s, 1, T).await.unwrap()[0];
    let pass = recv_exact(&mut s, usize::from(pl), T).await.unwrap();
    s.write_all(&[1, 0]).await.unwrap();
    {
        let mut g = seen.lock().unwrap();
        g.tor_user = String::from_utf8(user).unwrap();
        g.tor_pass = String::from_utf8(pass).unwrap();
    }
    let target = read_addr(&mut s).await;
    seen.lock().unwrap().proxy_target = target;
    if mode == Mode::TorRefuses {
        s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        return;
    }
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();

    // Exit proxy side.
    let g = recv_exact(&mut s, 2, T).await.unwrap();
    let methods = recv_exact(&mut s, usize::from(g[1]), T).await.unwrap();
    if mode == Mode::NeedsAuth {
        s.write_all(&[5, 2]).await.unwrap();
        return;
    }
    if methods.contains(&2) {
        s.write_all(&[5, 2]).await.unwrap();
        let h = recv_exact(&mut s, 2, T).await.unwrap();
        let user = recv_exact(&mut s, usize::from(h[1]), T).await.unwrap();
        let pl = recv_exact(&mut s, 1, T).await.unwrap()[0];
        recv_exact(&mut s, usize::from(pl), T).await.unwrap();
        seen.lock().unwrap().proxy_user = Some(String::from_utf8(user).unwrap());
        let status = if mode == Mode::BadAuth { 1 } else { 0 };
        s.write_all(&[1, status]).await.unwrap();
        if mode == Mode::BadAuth {
            return;
        }
    } else {
        s.write_all(&[5, 0]).await.unwrap();
    }
    let target = read_addr(&mut s).await;
    seen.lock().unwrap().final_target = target;
    if mode == Mode::ProxyRefuses {
        s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        return;
    }
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let mut buf = [0u8; 1024];
    while let Ok(n) = s.read(&mut buf).await {
        if n == 0 || s.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
}

struct Fake {
    addr: SocketAddr,
    seen: Arc<std::sync::Mutex<Seen>>,
    accepted: Arc<AtomicUsize>,
}

async fn fake_tor(mode: Mode) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Seen::default()));
    let accepted = Arc::new(AtomicUsize::new(0));
    let (s2, a2) = (seen.clone(), accepted.clone());
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            a2.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(serve_fake(s, mode, s2.clone()));
        }
    });
    Fake {
        addr,
        seen,
        accepted,
    }
}

fn handle() -> (
    ExitProxyHandle,
    mpsc::Receiver<ExitProxyEvent>,
    Arc<AtomicUsize>,
) {
    let (tx, rx) = mpsc::channel(16);
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let waker: crate::Waker = Arc::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    (
        ExitProxyHandle::new(tx, waker, tokio::runtime::Handle::current()),
        rx,
        wakes,
    )
}

fn proxy(host: &str, user: &str) -> ExitProxyInfo {
    ExitProxyInfo {
        host: host.into(),
        port: 1080,
        user: user.into(),
        password: if user.is_empty() {
            String::new()
        } else {
            "pw".into()
        },
        active: true,
    }
}

async fn next_finished(rx: &mut mpsc::Receiver<ExitProxyEvent>) -> ExitProxyCheckResult {
    loop {
        match tokio::time::timeout(T, rx.recv()).await.unwrap().unwrap() {
            ExitProxyEvent::CheckChanged { result, .. }
                if result.state != ExitProxyCheckState::Checking =>
            {
                return result;
            }
            _ => {}
        }
    }
}

async fn socks_client(addr: SocketAddr, host: &str, port: u16) -> (TcpStream, u8) {
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(&[5, 1, 0]).await.unwrap();
    assert_eq!(recv_exact(&mut c, 2, T).await.unwrap(), vec![5, 0]);
    let mut req = vec![5, 1, 0];
    req.extend(encode_address(host, port, false));
    c.write_all(&req).await.unwrap();
    let rep = recv_exact(&mut c, 10, T).await.unwrap();
    (c, rep[1])
}

#[tokio::test]
async fn check_ok_goes_through_tor_with_isolation_and_domain_names() {
    let fake = fake_tor(Mode::Ok).await;
    let (h, mut rx, wakes) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    // A name that cannot be resolved anywhere: any local DNS lookup would fail the check.
    let p = proxy("exit-proxy.invalid", "alice");
    h.check(&p, "check.invalid", 443);
    let r = next_finished(&mut rx).await;
    assert_eq!(r.state, ExitProxyCheckState::Ok);
    assert_eq!(r.error, ExitProxyFailure::None);
    assert!(matches!(r.ping, Ping::Ms(_)));
    assert_eq!(h.check_result(&exit_proxy_key(&p)), Some(r));
    assert!(
        wakes.load(Ordering::SeqCst) >= 2,
        "waker called after each event"
    );

    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.tor_user, "TorControlPanel-ExitProxy");
    assert_eq!(seen.tor_pass, exit_proxy_key(&p));
    // Host names reach Tor / the proxy as ATYP 3 domain names (no local resolution).
    let mut expect = vec![3, 18];
    expect.extend(b"exit-proxy.invalid");
    assert_eq!(seen.proxy_target, expect);
    let mut expect = vec![3, 13];
    expect.extend(b"check.invalid");
    assert_eq!(seen.final_target, expect);
    assert_eq!(seen.proxy_user.as_deref(), Some("alice"));
}

#[tokio::test]
async fn ipv4_proxy_address_is_sent_to_tor_as_domain() {
    let fake = fake_tor(Mode::Ok).await;
    let (h, mut rx, _) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    h.check(&proxy("203.0.113.7", ""), "93.184.216.34", 443);
    assert_eq!(next_finished(&mut rx).await.state, ExitProxyCheckState::Ok);
    let seen = fake.seen.lock().unwrap().clone();
    let mut expect = vec![3, 11];
    expect.extend(b"203.0.113.7");
    assert_eq!(seen.proxy_target, expect);
    // The final target literal IP is sent as IPv4 (not resolved, not a name).
    assert_eq!(seen.final_target, vec![1, 93, 184, 216, 34]);
}

#[tokio::test]
async fn check_failure_classification() {
    let cases = [
        (Mode::TorRefuses, ExitProxyFailure::TorConnect, 5u8),
        (Mode::BadAuth, ExitProxyFailure::AuthFailed, 0),
        (Mode::ProxyRefuses, ExitProxyFailure::ProxyConnect, 5),
        (Mode::NeedsAuth, ExitProxyFailure::AuthRequired, 0),
    ];
    for (mode, error, code) in cases {
        let fake = fake_tor(mode).await;
        let (h, mut rx, _) = handle();
        h.set_tor_socks("127.0.0.1", fake.addr.port());
        let user = if mode == Mode::BadAuth { "u" } else { "" };
        h.check(&proxy("p.example", user), "t.example", 443);
        let r = next_finished(&mut rx).await;
        assert_eq!(r.state, ExitProxyCheckState::Fail);
        assert_eq!((r.error, r.code), (error, code), "mode error {error:?}");
    }
}

#[tokio::test]
async fn tor_down_fails_closed_without_touching_the_proxy() {
    // A port nobody listens on.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = l.local_addr().unwrap().port();
    drop(l);
    // A would-be "direct" proxy listener: it must never be contacted.
    let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_port = direct.local_addr().unwrap().port();
    let (h, mut rx, _) = handle();
    h.set_tor_socks("127.0.0.1", dead);
    let mut p = proxy("127.0.0.1", "");
    p.port = direct_port;
    h.check(&p, "t.example", 443);
    let r = next_finished(&mut rx).await;
    assert_eq!(r.state, ExitProxyCheckState::Fail);
    assert_eq!(r.error, ExitProxyFailure::TorUnavailable);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), direct.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn hostname_tor_address_is_refused_not_resolved() {
    let (h, mut rx, _) = handle();
    h.set_tor_socks("tor.invalid", 9050);
    h.check(&proxy("p.example", ""), "t.example", 443);
    let r = next_finished(&mut rx).await;
    assert_eq!(r.error, ExitProxyFailure::TorUnavailable);
    assert!(h.start_server("listen.invalid", 0).await.is_err());
}

#[tokio::test]
async fn duplicate_check_is_ignored_while_checking() {
    let (h, mut rx, _) = handle();
    // Tor "accepts" but never answers: the check stays pending.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.set_tor_socks("127.0.0.1", silent.local_addr().unwrap().port());
    let p = proxy("p.example", "");
    h.check(&p, "t.example", 443);
    h.check(&p, "t.example", 443);
    let key = exit_proxy_key(&p);
    assert_eq!(
        h.check_result(&key).unwrap().state,
        ExitProxyCheckState::Checking
    );
    let mut checking = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, ExitProxyEvent::CheckChanged { .. }) {
            checking += 1;
        }
    }
    assert_eq!(checking, 1);
    tokio::time::timeout(Duration::from_secs(5), h.shutdown())
        .await
        .unwrap();
    // The cancelled check is recorded as a failure, never as success.
    assert_eq!(
        h.check_result(&key).unwrap().state,
        ExitProxyCheckState::Fail
    );
}

#[tokio::test]
async fn server_chains_client_through_tor_and_relays() {
    let fake = fake_tor(Mode::Ok).await;
    let (h, _rx, _) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    h.set_list(vec![proxy("p.invalid", "bob")]);
    let addr = h.start_server("127.0.0.1", 0).await.unwrap();
    assert!(h.server_active());
    assert_eq!(h.server_addr(), Some(addr));

    let (mut c, rep) = socks_client(addr, "dest.invalid", 8080).await;
    assert_eq!(rep, 0);
    c.write_all(b"hello").await.unwrap();
    let mut buf = [0u8; 5];
    tokio::time::timeout(T, c.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"hello");
    assert_eq!(h.connections(), 1);
    assert_eq!(*h.watch_connections().borrow(), 1);
    let seen = fake.seen.lock().unwrap().clone();
    let mut expect = vec![3, 12];
    expect.extend(b"dest.invalid");
    assert_eq!(seen.final_target, expect);

    drop(c);
    for _ in 0..100 {
        if h.connections() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(h.connections(), 0);
    h.shutdown().await;
    assert!(!h.server_active());
    assert!(matches!(
        h.start_server("127.0.0.1", 0).await,
        Err(ExitProxyError::Stopping)
    ));
}

#[tokio::test]
async fn server_without_active_proxy_refuses_and_never_connects_out() {
    let fake = fake_tor(Mode::Ok).await;
    let (h, _rx, _) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    let mut p = proxy("p.invalid", "");
    p.active = false;
    h.set_list(vec![p]);
    let addr = h.start_server("127.0.0.1", 0).await.unwrap();
    let (_c, rep) = socks_client(addr, "dest.invalid", 80).await;
    assert_eq!(rep, 2, "not allowed");
    assert_eq!(
        fake.accepted.load(Ordering::SeqCst),
        0,
        "Tor was not even contacted"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn server_reports_tor_failure_to_client_with_no_fallback() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = l.local_addr().unwrap().port();
    drop(l);
    let (h, _rx, _) = handle();
    h.set_tor_socks("127.0.0.1", dead);
    h.set_list(vec![proxy("p.invalid", "")]);
    let addr = h.start_server("127.0.0.1", 0).await.unwrap();
    let (mut c, rep) = socks_client(addr, "dest.invalid", 80).await;
    assert_eq!(rep, 1, "general failure, connection closed");
    let mut b = [0u8; 1];
    assert_eq!(
        tokio::time::timeout(T, c.read(&mut b))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    h.shutdown().await;
}

#[tokio::test]
async fn tor_refusal_maps_to_host_unreachable_for_client() {
    let fake = fake_tor(Mode::TorRefuses).await;
    let (h, _rx, _) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    h.set_list(vec![proxy("p.invalid", "")]);
    let addr = h.start_server("127.0.0.1", 0).await.unwrap();
    let (_c, rep) = socks_client(addr, "dest.invalid", 80).await;
    assert_eq!(rep, 4);
    h.shutdown().await;
}

#[tokio::test]
async fn event_queue_overflow_never_blocks_and_requests_resync() {
    let (tx, mut rx) = mpsc::channel(1);
    let waker: crate::Waker = Arc::new(|| {});
    let h = ExitProxyHandle::new(tx, waker, tokio::runtime::Handle::current());
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.set_tor_socks("127.0.0.1", silent.local_addr().unwrap().port());
    // Two different proxies => two "Checking" events into a queue of one: second is dropped.
    h.check(&proxy("a.example", ""), "t", 443);
    h.check(&proxy("b.example", ""), "t", 443);
    assert!(matches!(
        rx.recv().await,
        Some(ExitProxyEvent::CheckChanged { .. })
    ));
    // Cancelling the checks produces more events; a Resync must surface.
    tokio::time::timeout(Duration::from_secs(5), h.shutdown())
        .await
        .unwrap();
    let mut resync = false;
    while let Ok(ev) = rx.try_recv() {
        resync |= ev == ExitProxyEvent::Resync;
    }
    assert!(resync, "overflow must be signalled with Resync");
}

#[tokio::test]
async fn take_overflow_reports_a_dropped_last_event_and_wakes() {
    let (tx, mut rx) = mpsc::channel(1);
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let waker: crate::Waker = Arc::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let h = ExitProxyHandle::new(tx, waker, tokio::runtime::Handle::current());
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.set_tor_socks("127.0.0.1", silent.local_addr().unwrap().port());
    assert!(!h.take_overflow());
    h.check(&proxy("a.example", ""), "t", 443);
    let before = wakes.load(Ordering::SeqCst);
    h.check(&proxy("b.example", ""), "t", 443); // queue full: this event is dropped
    assert!(
        wakes.load(Ordering::SeqCst) > before,
        "waker called even for a dropped event"
    );
    assert!(
        h.take_overflow(),
        "the GUI learns about the loss without any later event"
    );
    assert!(!h.take_overflow(), "flag is cleared by take");
    let _ = rx.recv().await;
}

#[tokio::test]
async fn dropping_last_handle_stops_listener_and_connections() {
    let fake = fake_tor(Mode::Ok).await;
    let (h, _rx, _) = handle();
    h.set_tor_socks("127.0.0.1", fake.addr.port());
    h.set_list(vec![proxy("p.invalid", "")]);
    let addr = h.start_server("127.0.0.1", 0).await.unwrap();
    let h2 = h.clone();
    let (mut c, rep) = socks_client(addr, "dest.invalid", 80).await;
    assert_eq!(rep, 0);
    drop(h);
    // A clone is still alive: everything keeps working.
    c.write_all(b"a").await.unwrap();
    let mut b = [0u8; 1];
    tokio::time::timeout(T, c.read_exact(&mut b))
        .await
        .unwrap()
        .unwrap();
    drop(h2);
    // Last clone gone: the established connection is cut and the port is released.
    assert_eq!(
        tokio::time::timeout(T, c.read(&mut b))
            .await
            .unwrap()
            .unwrap_or(0),
        0
    );
    let mut closed = false;
    for _ in 0..100 {
        if TcpStream::connect(addr).await.is_err() {
            closed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        closed,
        "listener must be released after the last handle drop"
    );
}
