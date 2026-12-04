//! `TControlThread`, `SendCommand`, `ChangeCircuit`, and circuit/stream commands in Main.pas.
//!
//! One actor owns the socket, serializes commands and demultiplexes asynchronous events.
//! SAFECOOKIE replaces Delphi's raw COOKIE authentication to authenticate the server too.

pub mod codec;
mod events;
mod maintenance;
mod state;

pub use events::*;
pub use maintenance::*;
pub use state::*;

use std::{
    collections::VecDeque,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use codec::{ControlCodec, Reply};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    time::{Instant, timeout},
};

use crate::Waker;

const SERVER_KEY: &[u8] = b"Tor safe cookie authentication server-to-controller hash";
const CLIENT_KEY: &[u8] = b"Tor safe cookie authentication controller-to-server hash";
const LOG_CAPACITY: usize = 512;

#[derive(thiserror::Error, Debug)]
pub enum ControlError {
    #[error("control I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("control protocol: {0}")]
    Protocol(#[from] codec::CodecError),
    #[error("control operation timed out")]
    Timeout,
    #[error("control connection closed")]
    Disconnected,
    #[error("non-loopback control address requires explicit permission")]
    NonLoopback,
    #[error("invalid control command or parameter")]
    InvalidCommand,
    #[error("tor rejected command (status {0})")]
    Rejected(u16),
    #[error("cookie must be exactly 32 bytes and fresh for this tor instance")]
    InvalidCookie,
    #[error("requested authentication method is not advertised")]
    AuthenticationUnavailable,
    #[error("SAFECOOKIE server authentication failed")]
    ServerAuthenticationFailed,
    #[error("NEWNYM rate limited for {0:?}")]
    RateLimited(Duration),
}

/// The profile's own CookieAuthFile is mandatory; never trust an advertised path.
#[derive(Clone)]
pub enum Authentication {
    Cookie(PathBuf),
    Password(String),
    /// Explicit opt-in only: never automatically downgrade to NULL authentication.
    None,
}

impl std::fmt::Debug for Authentication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cookie(_) => "Cookie([redacted])",
            Self::Password(_) => "Password([redacted])",
            Self::None => "None",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieIdentity {
    pub modified: SystemTime,
    pub created: Option<SystemTime>,
    #[cfg(unix)]
    pub device: u64,
    #[cfg(unix)]
    pub inode: u64,
}

impl CookieIdentity {
    fn from_metadata(metadata: &std::fs::Metadata) -> Result<Self, ControlError> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            modified: metadata.modified()?,
            created: metadata.created().ok(),
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct ControlConfig {
    pub address: SocketAddr,
    pub allow_non_loopback: bool,
    pub authentication: Authentication,
    pub timeout: Duration,
    pub idle_timeout: Duration,
    pub events: Vec<String>,
    /// Set before spawning tor to reject a cookie left by an earlier instance.
    pub cookie_not_before: Option<SystemTime>,
    pub previous_cookie: Option<CookieIdentity>,
    pub take_ownership: bool,
}

impl ControlConfig {
    pub fn cookie(address: SocketAddr, path: PathBuf) -> Self {
        Self {
            address,
            allow_non_loopback: false,
            authentication: Authentication::Cookie(path),
            timeout: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(300),
            events: control_events(false, false, false),
            cookie_not_before: None,
            previous_cookie: None,
            take_ownership: true,
        }
    }
}

/// `GetControlEvents`; additional consensus/log events can be requested explicitly.
pub fn control_events(server: bool, circuit_traffic: bool, stream_traffic: bool) -> Vec<String> {
    let mut events = ["BW", "CIRC", "CIRC_MINOR", "STREAM", "STATUS_CLIENT"]
        .map(str::to_owned)
        .to_vec();
    for (enabled, name) in [
        (server, "STATUS_SERVER"),
        (circuit_traffic, "CIRC_BW"),
        (stream_traffic, "STREAM_BW"),
    ] {
        if enabled {
            events.push(name.to_owned());
        }
    }
    events
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected,
    Tor(TorEvent),
    /// Call `drain_logs`; its bounded ring drops oldest log lines under pressure.
    LogsAvailable,
    Disconnected(String),
}

/// High-rate data is coalesced independently from discrete circuit/stream events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlUpdates {
    pub bandwidth: Option<TorEvent>,
    /// Accumulated before coalescing, so a sleeping/minimized GUI loses no session bytes.
    pub session_read: u64,
    pub session_written: u64,
    pub bootstrap: Option<TorEvent>,
    pub resync_needed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlSnapshot {
    pub circuit_status: String,
    pub stream_status: String,
}

struct Request {
    command: String,
    response: oneshot::Sender<Result<Reply, ControlError>>,
}

#[derive(Clone)]
pub struct ControlHandle {
    sender: mpsc::Sender<Request>,
    newnym: Arc<tokio::sync::Mutex<Option<Instant>>>,
    updates: watch::Receiver<ControlUpdates>,
    logs: Arc<Mutex<VecDeque<TorEvent>>>,
    cookie_identity: Option<CookieIdentity>,
}

struct Delivery {
    events: mpsc::Sender<Event>,
    updates: watch::Sender<ControlUpdates>,
    logs: Arc<Mutex<VecDeque<TorEvent>>>,
    waker: Waker,
}

impl Delivery {
    fn discrete(&self, event: Event) {
        if self.events.try_send(event).is_err() {
            self.updates.send_modify(|state| state.resync_needed = true);
        }
        (self.waker)();
    }

    fn tor(&self, reply: &Reply) -> Result<(), ControlError> {
        let event = parse_event(reply)?;
        let name = reply.lines.first().map_or("", |line| line.text.as_str());
        if name.starts_with("BW ") {
            self.updates.send_modify(|state| {
                if let TorEvent::Bandwidth { read, written } = &event {
                    state.session_read = state.session_read.saturating_add(*read);
                    state.session_written = state.session_written.saturating_add(*written);
                }
                state.bandwidth = Some(event);
            });
            (self.waker)();
        } else if name.starts_with("STATUS_CLIENT ") && name.contains(" BOOTSTRAP ") {
            self.updates
                .send_modify(|state| state.bootstrap = Some(event));
            (self.waker)();
        } else if ["DEBUG ", "INFO ", "NOTICE ", "WARN ", "ERR "]
            .iter()
            .any(|level| name.starts_with(level))
        {
            if let Ok(mut logs) = self.logs.lock() {
                if logs.len() == LOG_CAPACITY {
                    logs.pop_front();
                    self.updates.send_modify(|state| state.resync_needed = true);
                }
                logs.push_back(event);
            }
            self.discrete(Event::LogsAvailable);
        } else {
            self.discrete(Event::Tor(event));
        }
        Ok(())
    }
}

pub struct ControlClient;

impl ControlClient {
    /// Run on the GUI's tokio runtime, never block the caller's UI thread.
    pub async fn connect(
        config: ControlConfig,
        waker: Waker,
    ) -> Result<(ControlHandle, mpsc::Receiver<Event>), ControlError> {
        if !config.address.ip().is_loopback() && !config.allow_non_loopback {
            return Err(ControlError::NonLoopback);
        }
        for name in &config.events {
            validate_atom(name)?;
        }
        // StartTor starts the controller before the listener is necessarily ready.
        let stream = timeout(config.timeout, async {
            loop {
                match TcpStream::connect(config.address).await {
                    Ok(stream) => return Ok::<_, std::io::Error>(stream),
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .map_err(|_| ControlError::Timeout)??;
        let mut codec = ControlCodec::new(stream, config.idle_timeout);
        let (events, events_rx) = mpsc::channel(1024);
        let (updates, updates_rx) = watch::channel(ControlUpdates::default());
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let delivery = Delivery {
            events,
            updates,
            logs: logs.clone(),
            waker,
        };
        let info = ProtocolInfo::parse(
            &exchange(&mut codec, "PROTOCOLINFO 1", config.timeout, &delivery).await?,
        )?;
        let cookie_identity = authenticate(&mut codec, &config, &info, &delivery).await?;
        if config.take_ownership {
            exchange(&mut codec, "TAKEOWNERSHIP", config.timeout, &delivery).await?;
            exchange(
                &mut codec,
                "RESETCONF __OwningControllerProcess",
                config.timeout,
                &delivery,
            )
            .await?;
        }
        exchange(
            &mut codec,
            &format!("SETEVENTS {}", config.events.join(" ")),
            config.timeout,
            &delivery,
        )
        .await?;
        let (sender, requests) = mpsc::channel(64);
        let handle = ControlHandle {
            sender,
            newnym: Arc::new(tokio::sync::Mutex::new(None)),
            updates: updates_rx,
            logs,
            cookie_identity,
        };
        delivery.discrete(Event::Connected);
        tokio::spawn(run_actor(codec, requests, delivery, config.timeout));
        Ok((handle, events_rx))
    }
}

async fn run_actor(
    mut codec: ControlCodec<TcpStream>,
    mut requests: mpsc::Receiver<Request>,
    delivery: Delivery,
    operation_timeout: Duration,
) {
    let mut pending: Option<Request> = None;
    let mut deadline = Instant::now() + operation_timeout;
    let failure = loop {
        tokio::select! {
            request = requests.recv(), if pending.is_none() => {
                let Some(request) = request else { break ControlError::Disconnected };
                if request.command == "GETINFO circuit-status stream-status" {
                    delivery.updates.send_modify(|state| state.resync_needed = false);
                    (delivery.waker)();
                }
                let result = timeout(operation_timeout, codec.write_command(&request.command)).await;
                match result {
                    Ok(Ok(())) => {
                        pending = Some(request);
                        deadline = Instant::now() + operation_timeout;
                    }
                    other => {
                        let error = match other {
                            Ok(Err(error)) => ControlError::Protocol(error),
                            _ => ControlError::Timeout,
                        };
                        let message = error.to_string();
                        let _ = request.response.send(Err(error));
                        break ControlError::Io(std::io::Error::other(message));
                    }
                }
            }
            reply = codec.read_message() => {
                match reply {
                    Ok(reply) if reply.code == 650 => {
                        if let Err(error) = delivery.tor(&reply) {
                            break error;
                        }
                    }
                    Ok(reply) => {
                        let Some(request) = pending.take() else { break ControlError::Disconnected };
                        if request.command == "GETINFO circuit-status stream-status"
                            && (!(200..300).contains(&reply.code) || snapshot_from_reply(&reply).is_err())
                        {
                            delivery.updates.send_modify(|state| state.resync_needed = true);
                            (delivery.waker)();
                        }
                        let _ = request.response.send(check_reply(reply));
                    }
                    Err(error) => break ControlError::Protocol(error),
                }
            }
            _ = tokio::time::sleep_until(deadline), if pending.is_some() => {
                break ControlError::Timeout;
            }
            // All handles were dropped, even if a request is in progress.
            _ = delivery.events.closed() => break ControlError::Disconnected,
        }
    };
    if let Some(request) = pending {
        let _ = request.response.send(Err(ControlError::Disconnected));
    }
    delivery.discrete(Event::Disconnected(failure.to_string()));
    // Dropping the owning control connection also terminates tor after TAKEOWNERSHIP.
}

async fn exchange(
    codec: &mut ControlCodec<TcpStream>,
    command: &str,
    operation_timeout: Duration,
    delivery: &Delivery,
) -> Result<Reply, ControlError> {
    timeout(operation_timeout, async {
        codec.write_command(command).await?;
        loop {
            let reply = codec.read_message().await?;
            if reply.code == 650 {
                delivery.tor(&reply)?;
            } else {
                return check_reply(reply);
            }
        }
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

fn check_reply(reply: Reply) -> Result<Reply, ControlError> {
    if (200..300).contains(&reply.code) {
        Ok(reply)
    } else {
        Err(ControlError::Rejected(reply.code))
    }
}

async fn authenticate(
    codec: &mut ControlCodec<TcpStream>,
    config: &ControlConfig,
    info: &ProtocolInfo,
    delivery: &Delivery,
) -> Result<Option<CookieIdentity>, ControlError> {
    let advertised = |name| info.methods.iter().any(|method| method == name);
    match &config.authentication {
        Authentication::Cookie(path) => {
            if !advertised("SAFECOOKIE") {
                return Err(ControlError::AuthenticationUnavailable);
            }
            let (cookie, identity) = read_cookie(path, config).await?;
            let client_nonce: [u8; 32] = rand::random();
            let challenge = exchange(
                codec,
                &format!("AUTHCHALLENGE SAFECOOKIE {}", hex::encode(client_nonce)),
                config.timeout,
                delivery,
            )
            .await?;
            let mut server_hash = None;
            let mut server_nonce = None;
            for line in &challenge.lines {
                for word in codec::words(&line.text)? {
                    if let Some(value) = word.strip_prefix("SERVERHASH=") {
                        server_hash = Some(decode_nonce(value)?);
                    }
                    if let Some(value) = word.strip_prefix("SERVERNONCE=") {
                        server_nonce = Some(decode_nonce(value)?);
                    }
                }
            }
            let server_nonce = server_nonce.ok_or(ControlError::ServerAuthenticationFailed)?;
            let server_hash = server_hash.ok_or(ControlError::ServerAuthenticationFailed)?;
            let server_mac = authentication_mac(SERVER_KEY, &cookie, &client_nonce, &server_nonce)?;
            if server_mac.verify_slice(&server_hash).is_err() {
                return Err(ControlError::ServerAuthenticationFailed);
            }
            // Re-open the expected profile path to reject replacement during authentication.
            if read_cookie(path, config).await? != (cookie, identity.clone()) {
                return Err(ControlError::InvalidCookie);
            }
            let client_mac = authentication_mac(CLIENT_KEY, &cookie, &client_nonce, &server_nonce)?;
            exchange(
                codec,
                &format!(
                    "AUTHENTICATE {}",
                    hex::encode(client_mac.finalize().into_bytes())
                ),
                config.timeout,
                delivery,
            )
            .await?;
            Ok(Some(identity))
        }
        Authentication::Password(password) => {
            if !advertised("HASHEDPASSWORD") {
                return Err(ControlError::AuthenticationUnavailable);
            }
            exchange(
                codec,
                &format!("AUTHENTICATE {}", codec::quote(password)),
                config.timeout,
                delivery,
            )
            .await?;
            Ok(None)
        }
        Authentication::None => {
            if !advertised("NULL") {
                return Err(ControlError::AuthenticationUnavailable);
            }
            exchange(codec, "AUTHENTICATE", config.timeout, delivery).await?;
            Ok(None)
        }
    }
}

fn decode_nonce(value: &str) -> Result<[u8; 32], ControlError> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes)
        .map_err(|_| ControlError::ServerAuthenticationFailed)?;
    Ok(bytes)
}

fn authentication_mac(
    key: &[u8],
    cookie: &[u8; 32],
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
) -> Result<Hmac<Sha256>, ControlError> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| ControlError::ServerAuthenticationFailed)?;
    mac.update(cookie);
    mac.update(client_nonce);
    mac.update(server_nonce);
    Ok(mac)
}

async fn read_cookie(
    path: &Path,
    config: &ControlConfig,
) -> Result<([u8; 32], CookieIdentity), ControlError> {
    use tokio::io::AsyncReadExt;
    timeout(config.timeout, async {
        let mut file = tokio::fs::File::open(path).await?;
        let before = file.metadata().await?;
        let identity = CookieIdentity::from_metadata(&before)?;
        if !before.is_file()
            || before.len() != 32
            || config
                .cookie_not_before
                .is_some_and(|time| identity.modified < time)
            || config.previous_cookie.as_ref() == Some(&identity)
        {
            return Err(ControlError::InvalidCookie);
        }
        let mut cookie = [0; 32];
        file.read_exact(&mut cookie).await?;
        if CookieIdentity::from_metadata(&file.metadata().await?)? != identity
            || CookieIdentity::from_metadata(&tokio::fs::metadata(path).await?)? != identity
        {
            return Err(ControlError::InvalidCookie);
        }
        Ok((cookie, identity))
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

impl ControlHandle {
    pub fn updates(&self) -> watch::Receiver<ControlUpdates> {
        self.updates.clone()
    }

    pub fn cookie_identity(&self) -> Option<&CookieIdentity> {
        self.cookie_identity.as_ref()
    }

    pub fn drain_logs(&self) -> Vec<TorEvent> {
        self.logs
            .lock()
            .map(|mut logs| logs.drain(..).collect())
            .unwrap_or_default()
    }

    pub async fn command(&self, command: impl Into<String>) -> Result<Reply, ControlError> {
        let command = command.into();
        if command.is_empty()
            || command.len() > codec::MAX_LINE - 2
            || command.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
        {
            return Err(ControlError::InvalidCommand);
        }
        let (response, receiver) = oneshot::channel();
        self.sender
            .send(Request { command, response })
            .await
            .map_err(|_| ControlError::Disconnected)?;
        receiver.await.map_err(|_| ControlError::Disconnected)?
    }

    pub async fn signal(&self, signal: &str) -> Result<Reply, ControlError> {
        validate_atom(signal)?;
        self.command(format!("SIGNAL {signal}")).await
    }

    /// Tor enforces ten seconds between NEWNYM signals; clones share this gate.
    pub async fn new_identity(&self) -> Result<Reply, ControlError> {
        let mut last = self.newnym.lock().await;
        if let Some(last) = *last {
            let remaining = Duration::from_secs(10).saturating_sub(last.elapsed());
            if !remaining.is_zero() {
                return Err(ControlError::RateLimited(remaining));
            }
        }
        let reply = self.signal("NEWNYM").await?;
        *last = Some(Instant::now());
        Ok(reply)
    }

    /// Delphi's ChangeCircuit closes the active circuit instead of signaling NEWNYM.
    pub async fn change_circuit(&self, id: &str) -> Result<Reply, ControlError> {
        self.close_circuit(id, false).await
    }

    pub async fn close_circuit(&self, id: &str, if_unused: bool) -> Result<Reply, ControlError> {
        validate_id(id)?;
        self.command(format!(
            "CLOSECIRCUIT {id}{}",
            if if_unused { " IfUnused" } else { "" }
        ))
        .await
    }

    pub async fn close_stream(&self, id: &str, reason: u8) -> Result<Reply, ControlError> {
        validate_id(id)?;
        self.command(format!("CLOSESTREAM {id} {reason}")).await
    }

    pub async fn close_streams(&self, ids: &[String]) -> Result<(), ControlError> {
        for id in ids {
            self.close_stream(id, 1).await?;
        }
        Ok(())
    }

    pub async fn destroy_exit_circuits(&self, state: &CircuitState) -> Result<(), ControlError> {
        for (id, circuit) in &state.circuits {
            if !circuit
                .build_flags
                .contains(tcp_core::model::BuildFlags::INTERNAL)
            {
                self.close_circuit(id, false).await?;
            }
        }
        Ok(())
    }

    pub async fn get_info(&self, keys: &[&str]) -> Result<Vec<InfoValue>, ControlError> {
        for key in keys {
            validate_atom(key)?;
        }
        let reply = self.command(format!("GETINFO {}", keys.join(" "))).await?;
        Ok(parse_info(&reply))
    }

    pub async fn onion_info(&self) -> Result<Vec<InfoValue>, ControlError> {
        self.get_info(&["onions/current", "onions/detached"]).await
    }

    /// Re-read authoritative circuit/stream state after `updates().resync_needed`.
    pub async fn snapshot(&self) -> Result<ControlSnapshot, ControlError> {
        let reply = self.command("GETINFO circuit-status stream-status").await?;
        snapshot_from_reply(&reply)
    }
}

fn snapshot_from_reply(reply: &Reply) -> Result<ControlSnapshot, ControlError> {
    let mut circuits = None;
    let mut streams = None;
    for line in &reply.lines {
        if let Some(value) = line.text.strip_prefix("circuit-status=") {
            circuits = Some(line.data.clone().unwrap_or_else(|| value.to_owned()));
        } else if let Some(value) = line.text.strip_prefix("stream-status=") {
            streams = Some(line.data.clone().unwrap_or_else(|| value.to_owned()));
        }
    }
    Ok(ControlSnapshot {
        circuit_status: circuits.ok_or(codec::CodecError::Malformed("missing circuit-status"))?,
        stream_status: streams.ok_or(codec::CodecError::Malformed("missing stream-status"))?,
    })
}

fn validate_atom(value: &str) -> Result<(), ControlError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
    {
        Err(ControlError::InvalidCommand)
    } else {
        Ok(())
    }
}

fn validate_id(value: &str) -> Result<(), ControlError> {
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(ControlError::InvalidCommand)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolInfo {
    pub methods: Vec<String>,
    pub cookie_file: Option<PathBuf>,
    pub tor_version: Option<String>,
}

impl ProtocolInfo {
    pub fn parse(reply: &Reply) -> Result<Self, codec::CodecError> {
        let mut info = Self {
            methods: Vec::new(),
            cookie_file: None,
            tor_version: None,
        };
        for line in &reply.lines {
            for word in codec::words(&line.text)?.iter().skip(1) {
                if let Some(value) = word.strip_prefix("METHODS=") {
                    info.methods = value.split(',').map(str::to_owned).collect();
                } else if let Some(value) = word.strip_prefix("COOKIEFILE=") {
                    info.cookie_file = Some(value.into());
                } else if let Some(value) = word.strip_prefix("Tor=") {
                    info.tor_version = Some(value.to_owned());
                }
            }
        }
        Ok(info)
    }
}

#[cfg(test)]
mod tests;
