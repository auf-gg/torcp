//! Runtime of the exit proxy: shared state, the local SOCKS5 listener, per-client chain tasks,
//! proxy checks and shutdown.
//!
//! Ports `TExitProxyServer`, `TExitProxyConnection`, `TExitProxyChecker`, `Relay`, the
//! `ExitProxySetList/GetList/SetTorSocks/StartServer/StopServer/ServerActive/Connections/Check/
//! GetCheckResult/Shutdown` routines and the `ThreadCount`/`ConnectionCount`/`Stopping`
//! bookkeeping of `ExitProxy.pas`.
//!
//! Threads became tokio tasks. Blocked-thread interruption (the Delphi socket registry) is a
//! `watch` stop signal: every task is raced against it and dropping the task future closes its
//! sockets. Events go to the GUI over a **bounded** channel with `try_send`; the actors never
//! wait for a slow GUI. When the queue is full an overflow flag is raised and a
//! [`ExitProxyEvent::Resync`] is delivered as soon as there is room (the GUI then re-reads
//! [`ExitProxyHandle::check_result`]). The connection counter is a "latest value" `watch`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::exit_ip::exit_ip;
use super::relay::{RELAY_IDLE_TIMEOUT, relay};
use super::socks5::{self, SOCKS_REP_NOT_ALLOWED, SOCKS_REP_SUCCESS};
use super::tunnel::{
    CHECK_TOR_CONNECT_TIMEOUT, TOR_CONNECT_TIMEOUT, TunnelResult, literal_addr, open_tunnel,
};
use super::{
    ExitProxyCheckResult, ExitProxyCheckState, ExitProxyError, ExitProxyFailure, ExitProxyInfo,
    exit_proxy_key, remove_square_brackets,
};
use crate::Waker;

/// `MAX_CONNECTIONS`.
const MAX_CONNECTIONS: usize = 512;
/// `ACCEPT_INTERVAL`: back-off after a failed `accept`.
const ACCEPT_INTERVAL: Duration = Duration::from_millis(200);
/// `SHUTDOWN_TIMEOUT`.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(3_000);
/// Poll interval of the shutdown wait (`Sleep(20)`).
const SHUTDOWN_POLL: Duration = Duration::from_millis(20);

/// Events for the GUI. Always followed by a waker call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitProxyEvent {
    /// A check started or finished (`result.state` tells which).
    CheckChanged {
        key: String,
        result: ExitProxyCheckResult,
    },
    /// The event queue overflowed and events were dropped: re-read the state with
    /// [`ExitProxyHandle::check_result`].
    Resync,
}

struct ServerCtl {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    addr: SocketAddr,
}

struct State {
    list: Vec<ExitProxyInfo>,
    tor_host: String,
    tor_port: u16,
    results: HashMap<String, ExitProxyCheckResult>,
    server: Option<ServerCtl>,
    thread_count: usize,
    connection_count: usize,
}

struct Inner {
    state: Mutex<State>,
    /// `Stopping`.
    stopping: watch::Sender<bool>,
    connections: watch::Sender<usize>,
    events: mpsc::Sender<ExitProxyEvent>,
    overflow: AtomicBool,
    waker: Waker,
    runtime: Handle,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    /// Enqueue without ever blocking, then wake the GUI. A queued `Resync` is followed by its
    /// own wake before the real event is tried; a dropped event sets the overflow flag and the
    /// wake that follows lets the GUI see it through [`ExitProxyHandle::take_overflow`] even if
    /// no further event is ever produced.
    fn emit(&self, event: ExitProxyEvent) {
        if self.overflow.load(Ordering::SeqCst)
            && self.events.try_send(ExitProxyEvent::Resync).is_ok()
        {
            self.overflow.store(false, Ordering::SeqCst);
            (self.waker)();
        }
        if self.events.try_send(event).is_err() {
            self.overflow.store(true, Ordering::SeqCst);
        }
        (self.waker)();
    }
}

/// Accounts one running task (`ThreadCount`, plus `ConnectionCount` for client connections);
/// `ThreadDone` runs on drop, also when the task is cancelled.
struct TaskGuard {
    inner: Arc<Inner>,
    is_connection: bool,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        let count = {
            let mut st = self.inner.lock();
            st.thread_count = st.thread_count.saturating_sub(1);
            if self.is_connection {
                st.connection_count = st.connection_count.saturating_sub(1);
            }
            st.connection_count
        };
        if self.is_connection {
            self.inner.connections.send_replace(count);
            (self.inner.waker)();
        }
    }
}

/// Resolves when the stop signal is (or was) raised or its sender is gone.
async fn wait_stop(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await.map(|_| ());
}

/// Held by every handle clone (but not by the tasks): when the last clone is dropped the stop
/// signal is raised, so the listener, connections and checks end even without an explicit
/// [`ExitProxyHandle::shutdown`].
struct LastHandleGuard(Arc<Inner>);

impl Drop for LastHandleGuard {
    fn drop(&mut self) {
        self.0.stopping.send_replace(true);
        if let Some(ctl) = self.0.lock().server.take() {
            let _ = ctl.stop.send(true);
            ctl.task.abort();
        }
    }
}

/// Cloneable handle to the exit proxy (the Delphi unit-level API). Cheap to clone; all clones
/// share one state.
///
/// Lifecycle: call [`shutdown`](Self::shutdown) (async, waits up to 3 s for the tasks) when
/// the program exits. As a safety net, dropping the last clone also raises the stop signal and
/// aborts the listener, so nothing keeps running forever; it just does not wait.
///
/// Events: the queue is bounded and never blocks the actors. If an event was dropped because
/// the queue was full, [`take_overflow`](Self::take_overflow) returns `true`; the GUI should
/// call it on every frame / wake and, when it returns `true`, re-read
/// [`check_result`](Self::check_result) for every listed proxy. This is guaranteed to be
/// observable even when the dropped event was the last one ever produced.
#[derive(Clone)]
pub struct ExitProxyHandle {
    inner: Arc<Inner>,
    _guard: Arc<LastHandleGuard>,
}

impl ExitProxyHandle {
    /// Creates the exit proxy. `events` is a bounded channel (events are dropped, with a
    /// [`ExitProxyEvent::Resync`] marker, when it is full); `waker` is called after every
    /// enqueue; `runtime` runs all tasks. Defaults: Tor SOCKS `127.0.0.1:9050`, no proxies.
    pub fn new(events: mpsc::Sender<ExitProxyEvent>, waker: Waker, runtime: Handle) -> Self {
        let (stopping, _) = watch::channel(false);
        let (connections, _) = watch::channel(0usize);
        let state = State {
            list: Vec::new(),
            tor_host: "127.0.0.1".to_string(),
            tor_port: 9050,
            results: HashMap::new(),
            server: None,
            thread_count: 0,
            connection_count: 0,
        };
        let inner = Arc::new(Inner {
            state: Mutex::new(state),
            stopping,
            connections,
            events,
            overflow: AtomicBool::new(false),
            waker,
            runtime,
        });
        Self {
            _guard: Arc::new(LastHandleGuard(inner.clone())),
            inner,
        }
    }

    /// Returns whether events were dropped (queue full) since the last call, and clears the
    /// flag. When `true`, re-read the state with [`check_result`](Self::check_result).
    pub fn take_overflow(&self) -> bool {
        self.inner.overflow.swap(false, Ordering::SeqCst)
    }

    /// `ExitProxySetList`.
    pub fn set_list(&self, list: Vec<ExitProxyInfo>) {
        self.inner.lock().list = list;
    }

    /// `ExitProxyGetList`.
    pub fn list(&self) -> Vec<ExitProxyInfo> {
        self.inner.lock().list.clone()
    }

    /// `ExitProxySetTorSocks`: where the Tor SOCKS port is. Must be an IP literal or
    /// `localhost`; anything else makes every chain fail with `TorUnavailable` (no DNS lookup).
    pub fn set_tor_socks(&self, host: &str, port: u16) {
        let mut st = self.inner.lock();
        st.tor_host = remove_square_brackets(host).to_string();
        st.tor_port = port;
    }

    /// `ExitProxyStartServer`: (re)starts the local SOCKS5 listener and returns its address.
    /// `host` must be an IP literal or `localhost`.
    pub async fn start_server(&self, host: &str, port: u16) -> Result<SocketAddr, ExitProxyError> {
        self.stop_server().await;
        if self.inner.is_stopping() {
            return Err(ExitProxyError::Stopping);
        }
        let shown = format!("{host}:{port}");
        let addr = literal_addr(host, port).ok_or_else(|| ExitProxyError::Bind {
            addr: shown.clone(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "listen address must be an IP literal",
            ),
        })?;
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|source| ExitProxyError::Bind {
                addr: shown,
                source,
            })?;
        let local = listener.local_addr().unwrap_or(addr);
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = self
            .inner
            .runtime
            .spawn(accept_loop(self.inner.clone(), listener, stop_rx));
        let mut st = self.inner.lock();
        if self.inner.is_stopping() {
            drop(st);
            let _ = stop_tx.send(true);
            task.abort();
            return Err(ExitProxyError::Stopping);
        }
        st.server = Some(ServerCtl {
            stop: stop_tx,
            task,
            addr: local,
        });
        Ok(local)
    }

    /// `ExitProxyStopServer`: stops accepting; connections already established keep running
    /// until they end or [`shutdown`](Self::shutdown).
    pub async fn stop_server(&self) {
        let ctl = self.inner.lock().server.take();
        if let Some(ctl) = ctl {
            let _ = ctl.stop.send(true);
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, ctl.task).await;
        }
    }

    /// `ExitProxyServerActive`.
    pub fn server_active(&self) -> bool {
        self.inner.lock().server.is_some()
    }

    /// Bound address of the running listener.
    pub fn server_addr(&self) -> Option<SocketAddr> {
        self.inner.lock().server.as_ref().map(|s| s.addr)
    }

    /// `ExitProxyConnections`.
    pub fn connections(&self) -> usize {
        self.inner.lock().connection_count
    }

    /// Latest-value view of [`connections`](Self::connections); the waker is called on change.
    pub fn watch_connections(&self) -> watch::Receiver<usize> {
        self.inner.connections.subscribe()
    }

    /// `ExitProxyCheck`: checks `info` through Tor by connecting to `test_host:test_port` and
    /// asks that host for the exit address (`https://test_host/api/ip`).
    /// No-op while shutting down or when that proxy is already being checked. Progress is
    /// reported with [`ExitProxyEvent::CheckChanged`].
    pub fn check(&self, info: &ExitProxyInfo, test_host: &str, test_port: u16) {
        let key = exit_proxy_key(info);
        let (tor_host, tor_port) = {
            let mut st = self.inner.lock();
            if self.inner.is_stopping() {
                return;
            }
            if st
                .results
                .get(&key)
                .is_some_and(|r| r.state == ExitProxyCheckState::Checking)
            {
                return;
            }
            st.results.insert(
                key.clone(),
                ExitProxyCheckResult {
                    state: ExitProxyCheckState::Checking,
                    ..ExitProxyCheckResult::default()
                },
            );
            st.thread_count += 1;
            (st.tor_host.clone(), st.tor_port)
        };
        let guard = TaskGuard {
            inner: self.inner.clone(),
            is_connection: false,
        };
        self.inner.emit(ExitProxyEvent::CheckChanged {
            key: key.clone(),
            result: ExitProxyCheckResult {
                state: ExitProxyCheckState::Checking,
                ..ExitProxyCheckResult::default()
            },
        });
        let inner = self.inner.clone();
        let info = info.clone();
        let test_host = test_host.to_string();
        self.inner.runtime.spawn(async move {
            run_check(
                inner, guard, key, info, tor_host, tor_port, test_host, test_port,
            )
            .await;
        });
    }

    /// `ExitProxyGetCheckResult`.
    pub fn check_result(&self, key: &str) -> Option<ExitProxyCheckResult> {
        self.inner.lock().results.get(key).copied()
    }

    /// `ExitProxyShutdown`: stops the listener, cancels every connection and check and waits up
    /// to 3 s for them to finish. The handle cannot be used to start work afterwards.
    pub async fn shutdown(&self) {
        self.stop_server().await;
        self.inner.stopping.send_replace(true);
        let deadline = tokio::time::Instant::now() + SHUTDOWN_TIMEOUT;
        loop {
            if self.inner.lock().thread_count == 0 || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(SHUTDOWN_POLL).await;
        }
    }
}

/// `TExitProxyServer.Execute`.
async fn accept_loop(inner: Arc<Inner>, listener: TcpListener, mut stop: watch::Receiver<bool>) {
    let mut stopping = inner.stopping.subscribe();
    loop {
        let accepted = tokio::select! {
            () = wait_stop(&mut stop) => break,
            () = wait_stop(&mut stopping) => break,
            r = listener.accept() => r,
        };
        let stream = match accepted {
            Ok((stream, _)) => stream,
            Err(_) => {
                tokio::time::sleep(ACCEPT_INTERVAL).await;
                continue;
            }
        };
        let (proxy, tor_host, tor_port, count) = {
            let mut st = inner.lock();
            let proxy = st.list.iter().find(|p| p.active).cloned();
            let allowed = !inner.is_stopping() && st.connection_count < MAX_CONNECTIONS;
            if !allowed {
                (None, String::new(), 0, None)
            } else {
                st.connection_count += 1;
                st.thread_count += 1;
                (
                    proxy,
                    st.tor_host.clone(),
                    st.tor_port,
                    Some(st.connection_count),
                )
            }
        };
        let Some(count) = count else {
            drop(stream); // over the limit or stopping: close immediately
            continue;
        };
        inner.connections.send_replace(count);
        (inner.waker)();
        let guard = TaskGuard {
            inner: inner.clone(),
            is_connection: true,
        };
        let conn_inner = inner.clone();
        inner.runtime.spawn(async move {
            run_connection(conn_inner, guard, stream, proxy, tor_host, tor_port).await;
        });
    }
}

/// `TExitProxyConnection.Execute`.
async fn run_connection(
    inner: Arc<Inner>,
    guard: TaskGuard,
    client: TcpStream,
    proxy: Option<ExitProxyInfo>,
    tor_host: String,
    tor_port: u16,
) {
    let mut stopping = inner.stopping.subscribe();
    tokio::select! {
        () = wait_stop(&mut stopping) => {}
        () = serve_client(client, proxy, &tor_host, tor_port) => {}
    }
    drop(guard);
}

async fn serve_client(
    mut client: TcpStream,
    proxy: Option<ExitProxyInfo>,
    tor_host: &str,
    tor_port: u16,
) {
    let Some(target) = socks5::accept_client(&mut client).await else {
        return;
    };
    // No active proxy: refuse, never connect directly.
    let Some(proxy) = proxy else {
        socks5::send_reply(&mut client, SOCKS_REP_NOT_ALLOWED).await;
        return;
    };
    let upstream = match open_tunnel(tor_host, tor_port, &proxy, &target, TOR_CONNECT_TIMEOUT).await
    {
        Ok((stream, _)) => stream,
        Err(res) => {
            socks5::send_reply(&mut client, res.reply).await;
            return;
        }
    };
    if !socks5::send_reply(&mut client, SOCKS_REP_SUCCESS).await {
        return;
    }
    relay(client, upstream, RELAY_IDLE_TIMEOUT).await;
}

/// `TExitProxyChecker.Execute`.
#[allow(clippy::too_many_arguments)]
async fn run_check(
    inner: Arc<Inner>,
    guard: TaskGuard,
    key: String,
    info: ExitProxyInfo,
    tor_host: String,
    tor_port: u16,
    test_host: String,
    test_port: u16,
) {
    let mut stopping = inner.stopping.subscribe();
    let target = socks5::encode_address(&test_host, test_port, false);
    let check = async {
        match open_tunnel(&tor_host, tor_port, &info, &target, CHECK_TOR_CONNECT_TIMEOUT).await {
            Ok((stream, res)) => (res, exit_ip(stream, &test_host).await),
            Err(res) => (res, None),
        }
    };
    let (res, ip) = tokio::select! {
        () = wait_stop(&mut stopping) => (TunnelResult::unavailable(), None),
        r = check => r,
    };
    let result = ExitProxyCheckResult {
        state: if res.error == ExitProxyFailure::None {
            ExitProxyCheckState::Ok
        } else {
            ExitProxyCheckState::Fail
        },
        ping: res.ping,
        error: res.error,
        code: res.code,
        ip,
    };
    inner.lock().results.insert(key.clone(), result);
    drop(guard);
    inner.emit(ExitProxyEvent::CheckChanged { key, result });
}
