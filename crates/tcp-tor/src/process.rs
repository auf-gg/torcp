//! Tor child process: start, log pipe, stop, version detection, required-file discovery.
//!
//! Ports from `source/Main.pas` / `source/Functions.pas`:
//!
//! * `StartTor` (Main.pas 5935, process part) → [`TorProcess::start`] / [`TorLaunch`];
//!   `ExecuteProcess` (Functions.pas 1755) and `CreateJob` (Functions.pas 81) → the private
//!   `platform` layer (Windows job object `KILL_ON_JOB_CLOSE` + `CREATE_NO_WINDOW`, assigned
//!   while the child is still suspended; Linux parent-death signal).
//! * `StopTor` (6150) / `RestartTor` (6224) / `ProcessExists(AutoTerminate)` (Functions.pas
//!   1703) → [`TorHandle::kill`] (immediate tree kill, as Delphi) and
//!   [`TorHandle::stop_graceful`] (`SIGNAL HALT` → SIGTERM → kill). The restart *timing*
//!   (`RestartTimer`: wait for exit, then start again) is `wait_exit` + a new `start`.
//! * `TReadPipeThread` (Main.pas 1872–2046) → line reader with [`LogSeverity`], config-error
//!   detection (`Reading config failed`) and halt classification ([`ExitReason`]).
//! * `GetTorVersion` (20117) / `UpdateVersionInfo` (1892) → [`resolve_tor_version`],
//!   [`parse_tor_version`], [`version_from_state`].
//! * `CheckRequiredFiles` (6257), `FindFileStatic`, `GetFileID` → [`check_required_files`],
//!   [`find_file_static`], [`file_id`]; control cookie rewrite check → [`CookieBoundary`].
//!
//! `AutoResolveErrors` / `HandleHalt` (the message boxes and the "stop and show the log"
//! reaction in `TReadPipeThread.HandleHalt`) are UI policy and live in the GUI: it reacts to
//! [`ProcessEvent::ConfigError`] / [`ExitReason::ConfigError`] (`STOP_CONFIG_ERROR`: stop,
//! show the log, message `236`) and [`ExitReason::Halt`] (`STOP_HALT`: message `238` unless
//! auto-resolving). The runtime only classifies the exit.
//!
//! Known limitation (Linux): after a *graceful* tor exit, helpers tor failed to stop (e.g. a
//! pluggable transport) are not killed, since signalling the process group once the leader
//! is reaped could hit a recycled id. A forced kill does take the whole group.
//!
//! Differences from Delphi, on purpose: no stale-pid logic exists in Delphi (the job object
//! alone guarantees cleanup) and none is added — the process is only ever signalled through
//! the owned child handle, never through a remembered pid.

mod files;
mod handle;
mod platform;
mod types;
mod version;

pub use files::{
    CookieBoundary, FileId, RequiredFiles, RequiredFilesCheck, RequiredFilesInput, TorrcAction,
    check_required_files, file_id, find_file_static, find_in_path, find_tor_executable,
    tor_exe_name,
};
pub use handle::{TorHandle, TorProcess};
pub use types::{
    ExitInfo, ExitReason, LogBatch, LogLine, LogSeverity, LogStream, ProcessError, ProcessEvent,
    TorLaunch,
};
pub use version::{
    TorVersionInfo, UNKNOWN_VERSION, VersionSource, parse_tor_version, resolve_tor_version,
    run_tor_version, version_from_state,
};
