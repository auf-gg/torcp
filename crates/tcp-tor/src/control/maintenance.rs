//! `TTcp.ResetGuards` (Main.pas 20755): remove selected guard records while tor is stopped.
//!
//! This is not `SIGNAL NEWNYM` or `DROPGUARDS`: Delphi edits tor's state file on shutdown,
//! preserving all other state. Writes must be atomic and preserve private file permissions.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const MAX_STATE_SIZE: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardType {
    All,
    Bridges,
    Restricted,
    Default,
}

#[derive(Debug, thiserror::Error)]
pub enum GuardResetError {
    #[error("tor must be stopped before resetting persisted guards")]
    TorRunning,
    #[error("tor state file exceeds size limit")]
    TooLarge,
    #[error("guard reset I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("guard reset worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
}

/// Call only after the tor child has exited; otherwise tor can overwrite the result.
pub async fn reset_guards(
    state_file: impl AsRef<Path>,
    kind: GuardType,
    tor_stopped: bool,
) -> Result<usize, GuardResetError> {
    if !tor_stopped {
        return Err(GuardResetError::TorRunning);
    }
    let path = state_file.as_ref().to_owned();
    tokio::task::spawn_blocking(move || {
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_STATE_SIZE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_STATE_SIZE {
            return Err(GuardResetError::TooLarge);
        }
        let (filtered, count) = filter_guards(&bytes, kind);
        if count > 0 {
            atomic_write(&path, &filtered)?;
        }
        Ok(count)
    })
    .await?
}

fn filter_guards(bytes: &[u8], kind: GuardType) -> (Vec<u8>, usize) {
    let mut result = Vec::with_capacity(bytes.len());
    let mut removed = 0;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let mut words = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|word| !word.is_empty());
        let guard = words.next() == Some(b"Guard".as_slice());
        let selected = kind == GuardType::All
            || words.any(|word| {
                word == match kind {
                    GuardType::All => b"".as_slice(),
                    GuardType::Bridges => b"in=bridges".as_slice(),
                    GuardType::Restricted => b"in=restricted".as_slice(),
                    GuardType::Default => b"in=default".as_slice(),
                }
            });
        if guard && selected {
            removed += 1;
        } else {
            result.extend_from_slice(line);
        }
    }
    (result, removed)
}

// TODO(integrate): replace with tcp_core::paths::atomic_write after the foundation merge.
fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(
        ".tcp-guard-reset-{}-{:016x}.tmp",
        std::process::id(),
        rand::random::<u64>()
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.set_permissions(fs::metadata(path)?.permissions())?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(not(windows))]
        fs::rename(&temp, path)?;
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            };
            let source: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
            let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: Both pointers refer to live, NUL-terminated UTF-16 paths.
            if unsafe {
                MoveFileExW(
                    source.as_ptr(),
                    destination.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_guard_records_only_and_other_bytes_unchanged() {
        let input = b"#state\xff\r\nGuard in=bridges rsa_id=A\r\nGuard in=default rsa_id=B\nGuard in=restricted rsa_id=C\nGuard bridge=1\nGuardFraction 1\n";
        let (filtered, count) = filter_guards(input, GuardType::Bridges);
        assert_eq!(count, 1);
        assert_eq!(filtered, b"#state\xff\r\nGuard in=default rsa_id=B\nGuard in=restricted rsa_id=C\nGuard bridge=1\nGuardFraction 1\n");
        let (filtered, count) = filter_guards(input, GuardType::All);
        assert_eq!(count, 4);
        assert_eq!(filtered, b"#state\xff\r\nGuardFraction 1\n");
    }

    #[tokio::test]
    async fn reset_is_stopped_only_and_atomic() -> Result<(), GuardResetError> {
        let path =
            std::path::PathBuf::from(format!("/tmp/opencode/tcp-state-{}", rand::random::<u64>()));
        tokio::fs::write(&path, b"Guard in=default rsa_id=A\nOtherLine unchanged\n").await?;
        assert!(matches!(
            reset_guards(&path, GuardType::All, false).await,
            Err(GuardResetError::TorRunning)
        ));
        assert_eq!(reset_guards(&path, GuardType::Default, true).await?, 1);
        assert_eq!(tokio::fs::read(&path).await?, b"OtherLine unchanged\n");
        tokio::fs::remove_file(path).await?;
        Ok(())
    }
}
