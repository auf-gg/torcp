# Runtime integration

All modules use `tcp_core::model` for shared domain records. No model changes are required.
`Waker = Arc<dyn Fn() + Send + Sync>` is called by the producer immediately after delivery.
Call task-starting methods within the GUI's Tokio runtime (or its `enter()` guard).
Await network/process operations in spawned tasks, not on the GUI thread.
Synchronous filesystem discovery and interface enumeration belong in `spawn_blocking`.

## Process

```rust,ignore
TorProcess::start(
    launch: TorLaunch,
    events: mpsc::Sender<ProcessEvent>,
    waker: Waker,
) -> impl Future<Output = Result<TorHandle, ProcessError>>

TorLaunch::new(exe: PathBuf, config_file: PathBuf) -> TorLaunch
// Public options: working_dir, extra_args, log_capacity, stop_grace.
```

`TorHandle` is cloneable. Its methods:

- `pid() -> u32` (informational only), `started_at() -> SystemTime`, `is_running() -> bool`.
- `set_connected(bool)`, `exit_info() -> Option<ExitInfo>`.
- `drain_logs() -> LogBatch { lines: Vec<LogLine>, dropped: u64 }`, `take_overflow() -> bool`.
- `async wait_exit(Duration) -> Option<ExitInfo>`.
- `async kill() -> Result<ExitInfo, ProcessError>`.
- `async stop_graceful(|| async { control.signal("HALT").await.is_ok() })`.

`ProcessEvent`: `Started { pid }`, `LogsAvailable`, `ConfigError`, `Exited(ExitInfo)`.
`ExitReason`: `Requested`, `ConfigError`, `Halt`, `Unexpected`.
Logs use an oldest-dropping bounded ring; lifecycle events use bounded `mpsc::try_send`.
Dropping the last handle kills the owned child/process group.

`resolve_tor_version(exe, state_file, stored_file_id, timeout).await` returns
`TorVersionInfo { version, source, file_id }`.
`check_required_files(&RequiredFilesInput)` returns located GeoIP files and
`TorrcAction::{Set { key, value }, Delete(key)}` for the owner to apply.
Executable discovery checks supplied directories, then optionally PATH.

## Controller

```rust,ignore
ControlConfig::cookie(address: SocketAddr, cookie_file: PathBuf) -> ControlConfig
ControlClient::connect(config: ControlConfig, waker: Waker)
    -> impl Future<Output = Result<(ControlHandle, mpsc::Receiver<Event>), ControlError>>
```

Connection-refused is retried within `config.timeout`. Cookie authentication **only** uses
SAFECOOKIE, reading the caller's profile cookie path, not PROTOCOLINFO's advertised path.
Authentication is `Cookie(PathBuf)`, `Password(String)`, or explicitly `None`. Debug redacts
secrets. Non-loopback addresses require `allow_non_loopback = true`.

Before starting tor, capture `process::CookieBoundary` if a previous cookie may exist.
Set `config.cookie_not_before = Some(tor.started_at())` and, on restart,
`config.previous_cookie = old_control.cookie_identity().cloned()`. Cookie reads verify size,
mtime/identity and replacement races. `take_ownership` defaults true: authentication is followed
by `TAKEOWNERSHIP` and `RESETCONF __OwningControllerProcess`.

`ControlHandle` is cloneable:

- `async command(impl Into<String>) -> Result<codec::Reply, ControlError>`; one command only.
- `async signal(&str)`, `async new_identity()` (shared ten-second NEWNYM rate gate).
- `async change_circuit(id)` closes that circuit, matching Delphi rather than NEWNYM.
- `async close_circuit(id, if_unused)`, `async close_stream(id, reason)`.
- `async close_streams(&[String]) -> Result<(), ControlError>`.
- `async destroy_exit_circuits(&CircuitState) -> Result<(), ControlError>`.
- `async get_info(&[&str]) -> Result<Vec<InfoValue>, ControlError>`.
- `async onion_info() -> Result<Vec<InfoValue>, ControlError>`.
- `async snapshot() -> Result<ControlSnapshot, ControlError>`.
- `updates() -> watch::Receiver<ControlUpdates>`, `drain_logs() -> Vec<TorEvent>`.
- `cookie_identity() -> Option<&CookieIdentity>`.

`Event`: `Connected`, `Tor(TorEvent)`, `LogsAvailable`, `Disconnected(String)`.
One actor owns the socket, matches replies in order and handles interleaved events.
Timeouts close the connection, never reuse a late response for the following request.

`ControlUpdates` coalesces latest BW/bootstrap events and preserves accumulated session bytes.
On `resync_needed`, request `snapshot()` and apply `CircuitState::replace_snapshot(&snapshot)`.
Also drain logs: they have their own bounded oldest-dropping ring. Never await GUI consumption
inside the controller.

`TorEvent` includes circuits, minor/purpose/HS-state changes, streams, BW, circuit/stream BW,
client/bootstrap and server status, consensus/descriptors, logs and unknown events.
`InfoValue` includes version/address/fingerprint/entry guards, country-code and onion lists.
Unknown circuit purposes map to `CircuitPurpose::Unknown`/`CircuitFlags::OTHER`.

`CircuitState::apply(&TorEvent) -> Changes` maintains circuits/streams, counters and conflux.
`Changes` identifies the user-stream exit candidate, closed exit and directory-fetch candidate;
the GUI applies relay lookup and exit-display policy. `DirFetchPolicy` supplies bridge/cache
facts to `check_dir_fetch`. `select_streams`/`close_streams` take `StreamSelection::{All,
Targets(set), Ids(set)}`.

`reset_guards(state_file, GuardType::{All,Bridges,Restricted,Default}, tor_stopped).await`
atomically removes selected `Guard` records. It refuses a false `tor_stopped` precondition.

## Scanner

```rust,ignore
start_scan(
    config: ScanConfig,
    targets: Vec<ScanTarget>,
    events: mpsc::Sender<ScanEvent>,
    waker: Waker,
) -> Result<ScannerHandle, ScanError>
```

Single passes accept `ScanType::Ping`/`Alive`. `Both` is driven as two passes by
`ScanSchedule::{begin,on_pass_finished}`. `ScanConfig` provides concurrency, portion/pause,
attempts/delays, network timeouts and `PingFallback`.

`ScannerHandle`: `cancel`, `is_cancelled`, `is_finished`, `progress() -> watch::Receiver<ScanProgress>`,
`take_overflow`, `results_snapshot`. Dropping the last handle cancels.
`ScanEvent`: `Started { total }`, `Result(ScanResult)`, `Finished(ScanSummary)`.
Results carry `PingResult { ping: model::Ping, method: Option<PingMethod> }` or `model::PortState`.
`PingMethod` distinguishes `Icmp` from `TcpConnect`. TCP fallback is opt-in; unavailable ICMP
otherwise means not measured. Replay `results_snapshot` after overflow.

Prepared target selection helpers (`ScanTargetList`, `needs_scan`) and timestamp scheduling
(`ScanSchedule`, `ScanDates`, `auto_scan_purpose`) are pure and do not depend on the relay DB.

## Exit proxy

```rust,ignore
ExitProxyHandle::new(
    events: mpsc::Sender<ExitProxyEvent>, waker: Waker, runtime: tokio::runtime::Handle,
) -> ExitProxyHandle
```

Cloneable handle methods: `set_list`, `list`, `set_tor_socks`,
`async start_server(host,port) -> Result<SocketAddr,ExitProxyError>`,
`async stop_server`, `server_active`, `server_addr`, `connections`, `watch_connections`,
`check(&ExitProxyInfo,test_host,test_port)`, `check_result(key)`, `take_overflow`,
`async shutdown`. A successful check also asks `https://<test_host>/api/ip` for the exit
address (`ExitProxyCheckResult::ip`). Last-handle drop cancels connections/checks/listener.

`ExitProxyEvent`: `CheckChanged { key, result }`, `Resync`. Check `take_overflow` every wake,
including when the final event could have been dropped; re-read `check_result` for each entry.
Connection count uses `watch`. Checks and all traffic go through Tor only; no direct fallback.
Hostnames use SOCKS domain addresses without local resolution. Established relays have a
five-minute idle timeout. `EP_ERR_*` numeric codes are preserved.

List parsing/formatting/editing/check orchestration is exported from `exit_proxy`:
`parse_exit_proxy`, `str_to_exit_proxy`, `exit_proxy_to_str`, `exit_proxy_key`,
`load_exit_proxies`, `exit_proxies_to_strings`, `check_proxies`, `ExitProxyFields`.
UI labels accept translation/time-format closures.

## Network helpers

`NetHandle::new(waker) -> (NetHandle, mpsc::Receiver<NetEvent>)`; cloneable, ambient runtime.
Methods start background work: `send_data_through_proxy(CheckProxy,String)`,
`query_dns_external_address()`, `init_port_forwarding(PortForwardingRequest)`,
`remove_upnp_entries(Vec<u16>)`. `take_overflow()` means repeat a dropped low-rate query.
`NetEvent`: `CheckFinished`, `DnsExternalAddress`, `PortForwarding`, `UpnpRemoved`.

`net::socks::{connect,negotiate,connect_target,resolve}` are bounded SOCKS5 operations.
`resolve` uses Tor's RESOLVE extension. Credentials have redacted Debug.
`net::http::use_socks` ports Delphi's proxy-choice rule. Default check URL comes from the
caller/settings (`https://check.torproject.org`). Delphi learns the exit from the resulting
STREAM event, not a response body.

`plan_server_info`/`dns_completion` port the address-refresh state machine. The explicit
OpenDNS query deliberately bypasses Tor, matching Delphi's own-address discovery.
UPnP uses `igd-next`; interfaces use `if-addrs`.

## Boundaries and known deviations

- Start/stop/restart GUI policy, torrc application, required-port checks, auto-resolve prompts,
  log-file persistence, UPnP/exit-chain startup ordering and hidden-service torrc editing remain
  the GUI/settings owner's responsibility. Runtime owns networking/processes, not settings.
- HTTPS check URLs open a Tor tunnel but do not send TLS/HEAD; this still creates the stream
  needed for exit detection. Plain HTTP sends HEAD and parses a bounded status header.
- SAFECOOKIE, quoted-password escaping, ownership, bounded delivery, strict malformed-frame
  checks and idle timeouts deliberately strengthen Delphi's protocol handling.
- Purpose changes update every purpose (not just conflux); repeated BUILT events retain
  counters. Stream accounting is idempotent/saturating rather than allowing underflow.
- Linux graceful-exit helpers that tor itself fails to stop are not killed after its PID is
  reaped (avoids signaling a recycled PID). Forced kill targets the owned process group.
- Windows ICMP is IPv4 only; IPv6 reports unavailable unless TCP fallback is explicitly enabled.
- Runtime file IDs use FNV-1a without last-access time; no Delphi settings/cache migration.
- `TODO(integrate)`: directory-fetch target parsing with foundation net/bridge helpers;
  guard-reset atomic writer with `tcp_core::paths::atomic_write` after the foundation merge.
- Windows code and real Tor/UPnP gateways require platform/hardware verification.
