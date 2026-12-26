//! File discovery and identity: `FindFileStatic` (Functions.pas 302), `CheckRequiredFiles`
//! (Main.pas 6257), `GetFileID` (Functions.pas 4912) and the control-cookie freshness check
//! of `TControlThread.AuthStageReady` (Main.pas 3163, via `LastAuthCookieDate`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Platform file name of the tor binary (`tor.exe` in Delphi).
pub fn tor_exe_name() -> &'static str {
    if cfg!(windows) { "tor.exe" } else { "tor" }
}

/// `FindFileStatic`: first directory of `dirs` containing a regular file `name`.
///
/// **Blocking file-system access:** run it via `tokio::task::spawn_blocking` from async code.
pub fn find_file_static(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// Searches the `PATH` environment variable for `name` (packaged tor on Linux).
///
/// **Blocking file-system access:** run it via `tokio::task::spawn_blocking` from async code.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Finds the tor binary: configured `TorDirs` first, then (optionally) `PATH`.
///
/// **Blocking file-system access:** run it via `tokio::task::spawn_blocking` from async code.
pub fn find_tor_executable(tor_dirs: &[PathBuf], search_path: bool) -> Option<PathBuf> {
    find_file_static(tor_exe_name(), tor_dirs).or_else(|| {
        if search_path {
            find_in_path(tor_exe_name())
        } else {
            None
        }
    })
}

/// Result of `GetFileID`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileId {
    /// Opaque identity string (`"-1"` for a missing file). Stored in the settings
    /// (`TorFileID`, `GeoIPv4FileID`) to detect that a file changed.
    pub data: String,
    /// `ExecSupport`: the file is an executable this OS can run.
    pub exec_support: bool,
}

/// Executable facts read from the file header (`GetPeData`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ExeInfo {
    pub bits: Option<u8>,
    pub is_dll: bool,
    pub checksum: u32,
}

/// Parses a PE (Windows) or ELF header. Unknown formats yield the default (no bits).
pub(super) fn inspect_header(h: &[u8]) -> ExeInfo {
    let u16at = |o: usize| h.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32at = |o: usize| {
        h.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if h.starts_with(b"MZ") {
        let Some(pe) = u32at(0x3c).map(|v| v as usize) else {
            return ExeInfo::default();
        };
        if h.get(pe..pe + 4) != Some(b"PE\0\0") {
            return ExeInfo::default();
        }
        let characteristics = u16at(pe + 22).unwrap_or(0);
        let opt = pe + 24;
        let bits = match u16at(opt) {
            Some(0x10b) => Some(32),
            Some(0x20b) => Some(64),
            _ => None,
        };
        return ExeInfo {
            bits,
            is_dll: characteristics & 0x2000 != 0,
            checksum: u32at(opt + 64).unwrap_or(0),
        };
    }
    if h.starts_with(b"\x7fELF") {
        let bits = match h.get(4) {
            Some(1) => Some(32),
            Some(2) => Some(64),
            _ => None,
        };
        return ExeInfo {
            bits,
            is_dll: false,
            checksum: 0,
        };
    }
    ExeInfo::default()
}

fn unix_secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn fnv1a32(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in data {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// `GetFileID`: identity of `path` from size, modification/creation time, executable header
/// checksum and `extra` (the tor version for `tor`). The last-access time Delphi mixes in is
/// intentionally left out: reading the file would change the id.
///
/// **Blocking file-system access:** run it via `tokio::task::spawn_blocking` from async code.
pub fn file_id(path: &Path, extra: &str) -> FileId {
    let missing = FileId {
        data: "-1".to_string(),
        exec_support: false,
    };
    let Ok(meta) = std::fs::metadata(path) else {
        return missing;
    };
    if !meta.is_file() {
        return missing;
    }
    let mut head = [0u8; 4096];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let info = inspect_header(&head[..n]);
    let host_bits: u8 = if cfg!(target_pointer_width = "64") {
        64
    } else {
        32
    };
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    let exec_support = executable && !info.is_dll && info.bits.is_none_or(|b| b <= host_bits);
    let key = format!(
        "{}{}{}{}{}",
        meta.len(),
        unix_secs(meta.modified()),
        unix_secs(meta.created()),
        info.checksum,
        extra
    );
    FileId {
        data: format!("{:08X}", fnv1a32(key.as_bytes())),
        exec_support,
    }
}

/// A change to apply to the torrc (`SetTorConfig` / `DeleteTorConfig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TorrcAction {
    Set { key: &'static str, value: String },
    Delete(&'static str),
}

/// Inputs of [`check_required_files`].
#[derive(Debug, Clone)]
pub struct RequiredFilesInput<'a> {
    /// `GeoIpDirs` (static search directories; include `/usr/share/tor` on Linux).
    pub geoip_dirs: &'a [PathBuf],
    /// Result of the previous check (`GeoIPv4File` / `GeoIPv6File` before the call).
    pub previous: &'a RequiredFiles,
    /// `AutoSave`: also produce the torrc updates.
    pub auto_save: bool,
    /// `UserDir` (tor `DataDirectory`).
    pub data_dir: &'a Path,
    /// `OnionAuthDir`.
    pub onion_auth_dir: &'a Path,
}

/// Located GeoIP files (`GeoIPv4File` / `GeoIPv6File`, `GeoIPv4Exists` / `GeoIPv6Exists`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequiredFiles {
    pub geoip_v4: Option<PathBuf>,
    pub geoip_v6: Option<PathBuf>,
}

/// Outcome of [`check_required_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredFilesCheck {
    pub files: RequiredFiles,
    /// Delphi's return value: a GeoIP path that was known before changed or disappeared.
    pub path_changed: bool,
    /// torrc updates for `AutoSave` (empty otherwise).
    pub torrc_actions: Vec<TorrcAction>,
}

fn strip_trailing_sep(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.trim_end_matches(['/', '\\']).to_string()
}

/// `CheckRequiredFiles`: locate the GeoIP files and (with `auto_save`) compute the torrc
/// entries that point tor at them.
///
/// **Blocking file-system access:** run it via `tokio::task::spawn_blocking` from async code.
pub fn check_required_files(input: &RequiredFilesInput<'_>) -> RequiredFilesCheck {
    let files = RequiredFiles {
        geoip_v4: find_file_static("geoip", input.geoip_dirs),
        geoip_v6: find_file_static("geoip6", input.geoip_dirs),
    };
    let changed =
        |before: &Option<PathBuf>, now: &Option<PathBuf>| before.is_some() && before != now;
    let path_changed = changed(&input.previous.geoip_v4, &files.geoip_v4)
        || changed(&input.previous.geoip_v6, &files.geoip_v6);

    let mut torrc_actions = Vec::new();
    if input.auto_save {
        torrc_actions.push(TorrcAction::Set {
            key: "DataDirectory",
            value: strip_trailing_sep(input.data_dir),
        });
        torrc_actions.push(TorrcAction::Set {
            key: "ClientOnionAuthDir",
            value: strip_trailing_sep(input.onion_auth_dir),
        });
        for (key, file) in [
            ("GeoIPFile", &files.geoip_v4),
            ("GeoIPv6File", &files.geoip_v6),
        ] {
            match file {
                Some(p) => torrc_actions.push(TorrcAction::Set {
                    key,
                    value: p.to_string_lossy().into_owned(),
                }),
                None => torrc_actions.push(TorrcAction::Delete(key)),
            }
        }
        torrc_actions.push(TorrcAction::Delete("DisableNetwork"));
    }
    RequiredFilesCheck {
        files,
        path_changed,
        torrc_actions,
    }
}

/// Identity of the control cookie file captured **before** tor starts
/// (`FileAge(UserDir + 'control_auth_cookie', LastAuthCookieDate)`): tor rewrites the cookie on
/// every start, so a cookie whose identity differs from the boundary belongs to the new run.
/// Compares modification time, length and (Unix) inode/device — tor replaces the file
/// atomically, which changes the inode even when the timestamp resolution is coarse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieBoundary {
    path: PathBuf,
    before: Option<CookieIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CookieIdentity {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    ino: (u64, u64),
}

fn cookie_identity(path: &Path) -> Option<CookieIdentity> {
    let m = std::fs::metadata(path).ok()?;
    m.is_file().then(|| identity_of(&m))
}

fn identity_of(m: &std::fs::Metadata) -> CookieIdentity {
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    };
    CookieIdentity {
        modified: m.modified().ok(),
        len: m.len(),
        #[cfg(unix)]
        ino,
    }
}

impl CookieBoundary {
    /// Captures the current identity (call right before starting tor).
    pub fn capture(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let before = cookie_identity(&path);
        Self { path, before }
    }

    /// `true` once a cookie that differs from the captured one exists. Re-read the file after
    /// this returns `true`, on every start.
    pub fn is_fresh(&self) -> bool {
        match (cookie_identity(&self.path), &self.before) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(now), Some(before)) => now != *before,
        }
    }

    /// Polls [`Self::is_fresh`] every 50 ms; `false` on timeout.
    pub async fn wait_fresh(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.is_fresh() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Reads the 32-byte cookie, only if it is fresh.
    ///
    /// The read is bounded (at most 33 bytes are read), the content must be exactly
    /// [`COOKIE_LEN`] bytes, and the file identity (checked through the open handle) must be
    /// the same before and after the read and equal to the path's current identity, so a
    /// concurrent replacement is detected and reported as an error (caller retries).
    /// Callers hex-encode the bytes (`FileGetString(..., True)`).
    pub fn read_fresh(&self) -> std::io::Result<Vec<u8>> {
        use std::io::{Error, ErrorKind};
        if !self.is_fresh() {
            return Err(Error::new(
                ErrorKind::NotFound,
                "control cookie not rewritten by the new tor run yet",
            ));
        }
        let mut file = std::fs::File::open(&self.path)?;
        let before = identity_of(&file.metadata()?);
        let mut buf = Vec::with_capacity(COOKIE_LEN + 1);
        (&mut file)
            .take(COOKIE_LEN as u64 + 1)
            .read_to_end(&mut buf)?;
        let after = identity_of(&file.metadata()?);
        if before != after || cookie_identity(&self.path).as_ref() != Some(&after) {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "control cookie changed while reading",
            ));
        }
        if buf.len() != COOKIE_LEN {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("control cookie must be {COOKIE_LEN} bytes"),
            ));
        }
        Ok(buf)
    }
}

/// Length of tor's control cookie.
pub const COOKIE_LEN: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tcp-tor-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pe_header_parsing() {
        let mut h = vec![0u8; 512];
        h[0] = b'M';
        h[1] = b'Z';
        h[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        h[0x80..0x84].copy_from_slice(b"PE\0\0");
        h[0x80 + 22..0x80 + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // DLL
        h[0x80 + 24..0x80 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
        h[0x80 + 24 + 64..0x80 + 24 + 68].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        let i = inspect_header(&h);
        assert_eq!(
            i,
            ExeInfo {
                bits: Some(64),
                is_dll: true,
                checksum: 0xdead_beef
            }
        );
        h[0x80 + 22] = 0x02; // clear DLL bit
        h[0x80 + 23] = 0x01;
        assert!(!inspect_header(&h).is_dll);
        assert_eq!(inspect_header(b"MZ"), ExeInfo::default());
    }

    #[test]
    fn elf_header_parsing() {
        assert_eq!(inspect_header(b"\x7fELF\x02\x01").bits, Some(64));
        assert_eq!(inspect_header(b"\x7fELF\x01\x01").bits, Some(32));
        assert_eq!(inspect_header(b"#!/bin/sh").bits, None);
    }

    #[test]
    fn find_file_static_order() {
        let a = tmp("ffs-a");
        let b = tmp("ffs-b");
        std::fs::write(b.join("geoip"), "x").unwrap();
        assert_eq!(
            find_file_static("geoip", &[a.clone(), b.clone()]),
            Some(b.join("geoip"))
        );
        std::fs::write(a.join("geoip"), "x").unwrap();
        assert_eq!(
            find_file_static("geoip", &[a.clone(), b]),
            Some(a.join("geoip"))
        );
        assert_eq!(find_file_static("nothing", &[a]), None);
    }

    #[test]
    fn file_id_changes_with_content_and_extra() {
        let d = tmp("fid");
        let p = d.join("tor");
        assert_eq!(
            file_id(&p, ""),
            FileId {
                data: "-1".into(),
                exec_support: false
            }
        );
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        let a = file_id(&p, "");
        let b = file_id(&p, "0.4.8.10");
        assert_ne!(a.data, b.data);
        assert_eq!(a.data, file_id(&p, "").data, "stable");
        std::fs::write(&p, "#!/bin/sh\necho more\n").unwrap();
        assert_ne!(a.data, file_id(&p, "").data);
    }

    #[cfg(unix)]
    #[test]
    fn exec_support_needs_exec_bit() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("exec");
        let p = d.join("tor");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!file_id(&p, "").exec_support);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(file_id(&p, "").exec_support);
    }

    #[test]
    fn required_files_actions_and_change_detection() {
        let d = tmp("req");
        std::fs::write(d.join("geoip"), "x").unwrap();
        let dirs = [d.clone()];
        let prev = RequiredFiles {
            geoip_v4: Some(PathBuf::from("/old/geoip")),
            geoip_v6: None,
        };
        let r = check_required_files(&RequiredFilesInput {
            geoip_dirs: &dirs,
            previous: &prev,
            auto_save: true,
            data_dir: Path::new("/data/"),
            onion_auth_dir: Path::new("/data/onion-auth/"),
        });
        assert!(r.path_changed);
        assert_eq!(r.files.geoip_v4, Some(d.join("geoip")));
        assert_eq!(r.files.geoip_v6, None);
        assert!(r.torrc_actions.contains(&TorrcAction::Set {
            key: "DataDirectory",
            value: "/data".into()
        }));
        assert!(
            r.torrc_actions
                .contains(&TorrcAction::Delete("GeoIPv6File"))
        );
        assert!(
            r.torrc_actions
                .contains(&TorrcAction::Delete("DisableNetwork"))
        );
        let r2 = check_required_files(&RequiredFilesInput {
            geoip_dirs: &dirs,
            previous: &RequiredFiles::default(),
            auto_save: false,
            data_dir: Path::new("/data"),
            onion_auth_dir: Path::new("/x"),
        });
        assert!(!r2.path_changed && r2.torrc_actions.is_empty());
    }

    #[tokio::test]
    async fn cookie_boundary_detects_rewrite() {
        let d = tmp("cookie");
        let p = d.join("control_auth_cookie");
        std::fs::write(&p, [1u8; 32]).unwrap();
        let b = CookieBoundary::capture(&p);
        assert!(!b.is_fresh());
        assert!(b.read_fresh().is_err());
        // tor replaces the file atomically (new inode), possibly with the same mtime tick.
        // Windows compares no inode, so the clock (16 ms per tick) has to move on.
        #[cfg(windows)]
        tokio::time::sleep(Duration::from_millis(50)).await;
        let tmpf = d.join("control_auth_cookie.tmp");
        std::fs::write(&tmpf, [2u8; 32]).unwrap();
        std::fs::rename(&tmpf, &p).unwrap();
        assert!(b.wait_fresh(Duration::from_secs(2)).await);
        assert_eq!(b.read_fresh().unwrap(), vec![2u8; 32]);
    }

    #[test]
    fn cookie_read_enforces_exact_length() {
        let d = tmp("cookie3");
        let p = d.join("control_auth_cookie");
        let b = CookieBoundary::capture(&p);
        for bad in [vec![1u8; 31], vec![1u8; 33], vec![1u8; 4096]] {
            std::fs::write(&p, &bad).unwrap();
            let e = b.read_fresh().unwrap_err();
            assert_eq!(
                e.kind(),
                std::io::ErrorKind::InvalidData,
                "len {}",
                bad.len()
            );
        }
        std::fs::write(&p, [7u8; 32]).unwrap();
        assert_eq!(b.read_fresh().unwrap(), vec![7u8; 32]);
    }

    #[tokio::test]
    async fn cookie_boundary_without_previous_file() {
        let d = tmp("cookie2");
        let p = d.join("control_auth_cookie");
        let b = CookieBoundary::capture(&p);
        assert!(!b.is_fresh());
        assert!(!b.wait_fresh(Duration::from_millis(120)).await);
        std::fs::write(&p, [3u8; 32]).unwrap();
        assert!(b.is_fresh());
    }
}
