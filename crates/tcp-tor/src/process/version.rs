//! `GetTorVersion` (Main.pas 20117) and `TReadPipeThread.UpdateVersionInfo` (Main.pas 1892):
//! determine the tor version from the `state` file cache or by running `tor --version`.

use std::path::Path;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use super::files::{FileId, file_id};
use super::platform::{CommandSpec, spawn_confined};
use super::types::ProcessError;

/// Version stored when it cannot be determined (`TorVersion := '0.0.0.0'`).
pub const UNKNOWN_VERSION: &str = "0.0.0.0";

/// Upper bound of `tor --version` output we are willing to read.
const MAX_VERSION_OUTPUT: u64 = 64 * 1024;
/// Largest `state` file read for the cached version.
const MAX_STATE_FILE: u64 = 16 * 1024 * 1024;

/// `ValidAddress(SeparateLeft(Version, '-')) = atIPv4`: four decimal groups of 0..=255.
fn is_dotted_quad(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|v| v <= 255)
        })
}

/// `UpdateVersionInfo`: extracts `0.4.8.10` (or `0.4.9.1-alpha-dev`) from the first line of
/// `tor --version` (`Tor version 0.4.8.10.` / `Tor version 0.4.8.10 (git-abc).`).
pub fn parse_tor_version(output: &str) -> Option<String> {
    let first = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let (_, after) = first.split_once("Tor version ")?;
    let version = after
        .trim_matches('.')
        .split(' ')
        .next()
        .unwrap_or("")
        .trim_matches('.');
    let numeric = version.split('-').next().unwrap_or("");
    is_dotted_quad(numeric).then(|| version.to_string())
}

/// `GetTorVersion`, state-file branch: the `TorVersion Tor <version> (...)` line of tor's
/// `state` file (last occurrence wins; the version is the third word).
pub fn version_from_state(state: &str) -> Option<String> {
    state.lines().rev().find_map(|l| {
        if !l.get(..11)?.eq_ignore_ascii_case("TorVersion ") {
            return None;
        }
        let v = l.split(' ').nth(2)?.trim();
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// Where a resolved version came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionSource {
    /// Taken from the `state` file because the stored `TorFileID` still matches the binary.
    StateCache,
    /// `tor --version` was executed.
    Executed,
    /// Could not be determined; version is [`UNKNOWN_VERSION`].
    Failed,
}

/// Result of [`resolve_tor_version`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorVersionInfo {
    pub version: String,
    pub source: VersionSource,
    /// New `TorFileID` to persist (`GetFileID(TorExeFile, True, TorVersion)`), when known.
    pub file_id: Option<FileId>,
}

/// Reads `r` to EOF, keeping at most [`MAX_VERSION_OUTPUT`] bytes and discarding the rest,
/// so a chatty child can never block on a full pipe nor make us allocate without bound.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut r: R) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return out,
            Ok(n) => {
                let room = (MAX_VERSION_OUTPUT as usize).saturating_sub(out.len());
                out.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
}

/// Runs `tor --version` confined (hidden window, killed with the panel) and parses it.
/// stdout and stderr are read concurrently (each capped at 64 KiB, the excess drained) and the
/// whole run is bounded by `timeout`. stdout is preferred; stderr is used only if stdout is empty.
pub async fn run_tor_version(exe: &Path, timeout: Duration) -> Result<String, ProcessError> {
    let args = [std::ffi::OsString::from("--version")];
    let (mut child, guard) = spawn_confined(&CommandSpec {
        exe,
        args: &args,
        working_dir: None,
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read = async {
        let out = async {
            match stdout {
                Some(s) => read_capped(s).await,
                None => Vec::new(),
            }
        };
        let err = async {
            match stderr {
                Some(s) => read_capped(s).await,
                None => Vec::new(),
            }
        };
        let (out, err) = tokio::join!(out, err);
        if out.is_empty() { err } else { out }
    };
    let result = tokio::time::timeout(timeout, read).await;
    guard.kill_tree(&mut child);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let Ok(out) = result else {
        return Err(ProcessError::Version(format!(
            "timed out after {timeout:?}"
        )));
    };
    parse_tor_version(&String::from_utf8_lossy(&out))
        .ok_or_else(|| ProcessError::Version("unrecognised output".to_string()))
}

/// Async wrapper: [`file_id`] does blocking file I/O, so it runs on the blocking pool.
async fn file_id_async(path: &Path, extra: &str) -> FileId {
    let (p, e) = (path.to_path_buf(), extra.to_string());
    tokio::task::spawn_blocking(move || file_id(&p, &e))
        .await
        .unwrap_or(FileId {
            data: "-1".to_string(),
            exec_support: false,
        })
}

/// Reads a text file asynchronously, at most `limit` bytes.
async fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let f = tokio::fs::File::open(path).await.ok()?;
    let mut out = Vec::new();
    f.take(limit).read_to_end(&mut out).await.ok()?;
    Some(out)
}

/// `GetTorVersion`: resolves the version of `exe`.
///
/// * If `state_file` has a `TorVersion` and `stored_file_id` (the persisted `TorFileID`)
///   equals the identity of the binary computed with that version, the cached version is used
///   without running anything.
/// * Otherwise, when the binary is executable on this OS, `tor --version` is run.
/// * On any failure the version is [`UNKNOWN_VERSION`] with [`VersionSource::Failed`].
pub async fn resolve_tor_version(
    exe: &Path,
    state_file: Option<&Path>,
    stored_file_id: &str,
    timeout: Duration,
) -> TorVersionInfo {
    let failed = TorVersionInfo {
        version: UNKNOWN_VERSION.to_string(),
        source: VersionSource::Failed,
        file_id: None,
    };
    if !tokio::fs::metadata(exe).await.is_ok_and(|m| m.is_file()) {
        return failed;
    }
    let cached = match state_file {
        Some(p) => read_bounded(p, MAX_STATE_FILE).await,
        None => None,
    }
    .and_then(|b| version_from_state(&String::from_utf8_lossy(&b)));
    let mut data = file_id_async(exe, "").await;
    if let Some(v) = cached {
        data = file_id_async(exe, &v).await;
        if data.data == stored_file_id {
            return TorVersionInfo {
                version: v,
                source: VersionSource::StateCache,
                file_id: Some(data),
            };
        }
    }
    if !data.exec_support {
        return failed;
    }
    match run_tor_version(exe, timeout).await {
        Ok(v) => {
            let id = file_id_async(exe, &v).await;
            TorVersionInfo {
                version: v,
                source: VersionSource::Executed,
                file_id: Some(id),
            }
        }
        Err(_) => failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(
            parse_tor_version("Tor version 0.4.8.10.\n"),
            Some("0.4.8.10".into())
        );
        assert_eq!(
            parse_tor_version("Tor version 0.4.8.10 (git-abcdef0123).\nTor is running on Linux"),
            Some("0.4.8.10".into())
        );
        assert_eq!(
            parse_tor_version("\r\nTor version 0.4.9.1-alpha-dev.\r\n"),
            Some("0.4.9.1-alpha-dev".into())
        );
        assert_eq!(parse_tor_version("Tor version abc."), None);
        assert_eq!(parse_tor_version("Tor version 0.4.8.\n"), None);
        assert_eq!(parse_tor_version("Tor version 0.4.8.300"), None);
        assert_eq!(parse_tor_version("something else"), None);
        assert_eq!(parse_tor_version(""), None);
    }

    #[test]
    fn state_file_version() {
        let s = "Version 1\nTorVersion Tor 0.4.7.1 (git-aa)\nLastWritten x\nTorVersion Tor 0.4.8.10 (git-bb)\nfoo";
        assert_eq!(version_from_state(s), Some("0.4.8.10".into()));
        assert_eq!(
            version_from_state("torversion Tor 0.4.8.10"),
            Some("0.4.8.10".into())
        );
        assert_eq!(version_from_state("TorVersion Tor"), None);
        assert_eq!(version_from_state("Nothing here"), None);
    }

    #[cfg(unix)]
    mod unix {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        fn fake(dir: &Path, body: &str) -> std::path::PathBuf {
            std::fs::create_dir_all(dir).unwrap();
            let p = dir.join("tor");
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        }

        fn dir(tag: &str) -> std::path::PathBuf {
            std::env::temp_dir().join(format!("tcp-tor-ver-{tag}-{}", std::process::id()))
        }

        #[tokio::test]
        async fn executes_and_then_uses_cache() {
            let d = dir("exec");
            let exe = fake(&d, "echo 'Tor version 0.4.8.10 (git-x).'");
            let info = resolve_tor_version(&exe, None, "", Duration::from_secs(5)).await;
            assert_eq!(info.version, "0.4.8.10");
            assert_eq!(info.source, VersionSource::Executed);
            let id = info.file_id.unwrap().data;

            let state = d.join("state");
            std::fs::write(&state, "TorVersion Tor 0.4.8.10 (git-x)\n").unwrap();
            let again = resolve_tor_version(&exe, Some(&state), &id, Duration::from_secs(5)).await;
            assert_eq!(again.source, VersionSource::StateCache);
            // Binary changed → id mismatch → executed again.
            std::fs::write(&exe, "#!/bin/sh\necho 'Tor version 0.4.9.1.'\n").unwrap();
            let third = resolve_tor_version(&exe, Some(&state), &id, Duration::from_secs(5)).await;
            assert_eq!(
                (third.source, third.version.as_str()),
                (VersionSource::Executed, "0.4.9.1")
            );
        }

        #[tokio::test]
        async fn garbage_output_fails() {
            let d = dir("bad");
            let exe = fake(&d, "echo hello");
            let info = resolve_tor_version(&exe, None, "", Duration::from_secs(5)).await;
            assert_eq!(info.version, UNKNOWN_VERSION);
            assert_eq!(info.source, VersionSource::Failed);
        }

        #[tokio::test]
        async fn hanging_binary_times_out() {
            let d = dir("hang");
            let exe = fake(&d, "sleep 30");
            let t = std::time::Instant::now();
            let info = resolve_tor_version(&exe, None, "", Duration::from_millis(300)).await;
            assert_eq!(info.source, VersionSource::Failed);
            assert!(t.elapsed() < Duration::from_secs(10));
        }

        #[tokio::test]
        async fn excessive_stderr_does_not_deadlock() {
            let d = dir("stderr");
            let exe = fake(
                &d,
                "head -c 300000 /dev/zero | tr '\\0' 'e' >&2\necho 'Tor version 0.4.8.10.'",
            );
            let v = run_tor_version(&exe, Duration::from_secs(10))
                .await
                .unwrap();
            assert_eq!(v, "0.4.8.10");
        }

        #[tokio::test]
        async fn stderr_used_when_stdout_empty() {
            let d = dir("errfallback");
            let exe = fake(&d, "echo 'Tor version 0.4.7.1.' >&2");
            assert_eq!(
                run_tor_version(&exe, Duration::from_secs(5)).await.unwrap(),
                "0.4.7.1"
            );
        }

        #[tokio::test]
        async fn missing_binary_fails() {
            let info = resolve_tor_version(
                Path::new("/nonexistent/tor"),
                None,
                "",
                Duration::from_secs(1),
            )
            .await;
            assert_eq!(info.source, VersionSource::Failed);
        }
    }
}
