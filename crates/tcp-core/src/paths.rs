//! Profile paths/locking from `TorControlPanel.dpr`/`FormCreate`; `GetRealDir`, `FindFileStatic`, `IsDirectoryWritable`.

use directories::ProjectDirs;
use fs4::FileExt;
use std::collections::HashMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PathError {
    #[error("invalid profile name: {0}")]
    InvalidProfile(String),
    #[error("no per-user configuration directory")]
    NoUserDirectory,
    #[error("another instance is already using this profile")]
    ProfileLocked,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub profile: String,
    pub program_file: PathBuf,
    pub program_dir: PathBuf,
    pub user_dir: PathBuf,
    pub portable: bool,
    pub themes_dir: PathBuf,
    pub services_dir: PathBuf,
    pub onion_auth_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub tor_data_dir: PathBuf,
    pub settings_file: PathBuf,
    pub settings_backup_file: PathBuf,
    pub torrc_file: PathBuf,
    pub consensus_file: PathBuf,
    pub full_consensus_file: PathBuf,
    pub descriptors_file: PathBuf,
    pub new_descriptors_file: PathBuf,
    pub microdescriptors_file: PathBuf,
    pub tor_state_file: PathBuf,
    pub control_auth_cookie_file: PathBuf,
    pub control_port_file: PathBuf,
    pub network_cache_file: PathBuf,
    pub bridges_cache_file: PathBuf,
    pub lang_file: PathBuf,
    pub defaults_file: PathBuf,
    pub lock_file: PathBuf,
}

pub fn profile_from_args(
    args: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<String, PathError> {
    let mut profile = "User".to_string();
    for arg in args {
        if let Some(value) = arg
            .as_ref()
            .strip_prefix("--profile=")
            .or_else(|| arg.as_ref().strip_prefix("-profile="))
        {
            profile = value.into();
        }
    }
    validate_profile(&profile)?;
    Ok(profile)
}

pub fn validate_profile(profile: &str) -> Result<(), PathError> {
    if profile.is_empty()
        || profile == "."
        || profile == ".."
        || profile
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        || profile.ends_with(['.', ' '])
    {
        Err(PathError::InvalidProfile(profile.into()))
    } else {
        Ok(())
    }
}

impl Paths {
    pub fn resolve() -> Result<Self, PathError> {
        let profile = profile_from_args(env::args().skip(1))?;
        let project =
            ProjectDirs::from("", "", "TorControlPanel").ok_or(PathError::NoUserDirectory)?;
        Self::for_profile(&env::current_exe()?, &profile, project.config_dir())
    }

    /// Select portable storage only if the per-user profile does not already exist.
    pub fn for_profile(
        program_file: &Path,
        profile: &str,
        per_user_root: &Path,
    ) -> Result<Self, PathError> {
        validate_profile(profile)?;
        let program_dir = program_file.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "executable has no parent")
        })?;
        let per_user = per_user_root.join(profile);
        let own = program_dir.join("Data").join(profile);
        // The Windows installer writes to a folder of the user, which is writable as well.
        let installed = program_dir.join("uninstall.exe").is_file();
        let portable = !per_user.is_dir() && (own.is_dir() || !installed) && is_directory_writable(program_dir);
        let user_dir = if portable {
            own
        } else {
            per_user
        };
        fs::create_dir_all(&user_dir)?;
        let mut paths = Self::from_dirs(program_file, &user_dir, profile)?;
        paths.portable = portable;
        Ok(paths)
    }

    pub fn from_dirs(
        program_file: &Path,
        user_dir: &Path,
        profile: &str,
    ) -> Result<Self, PathError> {
        validate_profile(profile)?;
        let program_dir = program_file.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "executable has no parent")
        })?;
        let tor = user_dir.join("tor");
        Ok(Self {
            profile: profile.into(),
            program_file: program_file.into(),
            program_dir: program_dir.into(),
            user_dir: user_dir.into(),
            portable: false,
            themes_dir: program_dir.join("Skins"),
            services_dir: user_dir.join("services"),
            onion_auth_dir: user_dir.join("onion-auth"),
            logs_dir: user_dir.join("logs"),
            settings_file: user_dir.join("settings.toml"),
            settings_backup_file: user_dir.join("settings.toml.backup"),
            torrc_file: user_dir.join("torrc"),
            consensus_file: tor.join("cached-microdesc-consensus"),
            full_consensus_file: tor.join("cached-consensus"),
            descriptors_file: tor.join("cached-descriptors"),
            new_descriptors_file: tor.join("cached-descriptors.new"),
            microdescriptors_file: tor.join("cached-microdescs"),
            tor_state_file: tor.join("state"),
            control_auth_cookie_file: tor.join("control_auth_cookie"),
            control_port_file: tor.join("control-port"),
            tor_data_dir: tor,
            network_cache_file: user_dir.join("network-cache.toml"),
            bridges_cache_file: user_dir.join("bridges-cache.toml"),
            lang_file: program_dir.join("Translations.toml"),
            defaults_file: program_dir.join("Defaults.toml"),
            lock_file: user_dir.join("lock.tcp"),
        })
    }

    pub fn create_directories(&self) -> io::Result<()> {
        for dir in [
            &self.user_dir,
            &self.tor_data_dir,
            &self.services_dir,
            &self.onion_auth_dir,
            &self.logs_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn lock_profile(&self) -> Result<ProfileLock, PathError> {
        ProfileLock::acquire(&self.lock_file)
    }

    pub fn get_real_dir(&self, directory: &str) -> PathBuf {
        get_real_dir(directory, &self.program_dir, &self.user_dir)
    }

    pub fn find_file_static(&self, file_name: &str, directories: &[&str]) -> Option<PathBuf> {
        directories
            .iter()
            .map(|dir| self.get_real_dir(dir).join(file_name))
            .find(|path| path.is_file())
    }

    pub fn find_tor(&self) -> Option<PathBuf> {
        let name = if cfg!(windows) { "tor.exe" } else { "tor" };
        self.find_file_static(name, &crate::consts::TOR_DIRS)
            .or_else(|| find_in_path(name))
    }

    pub fn find_transport(&self, file_name: &str) -> Option<PathBuf> {
        self.find_file_static(file_name, &crate::consts::TRANSPORT_DIRS)
            .or_else(|| find_in_path(file_name))
    }

    pub fn find_geoip(&self, file_name: &str) -> Option<PathBuf> {
        self.find_file_static(file_name, &crate::consts::GEO_IP_DIRS)
            .or_else(|| {
                let path = Path::new("/usr/share/tor").join(file_name);
                (cfg!(target_os = "linux") && path.is_file()).then_some(path)
            })
    }
}

pub fn get_real_dir(directory: &str, program_dir: &Path, user_dir: &Path) -> PathBuf {
    let mut output = String::new();
    let mut rest = directory;
    while !rest.is_empty() {
        if rest
            .get(..9)
            .is_some_and(|s| s.eq_ignore_ascii_case("%UserDir%"))
        {
            output.push_str(&user_dir.to_string_lossy());
            rest = &rest[9..];
        } else if rest
            .get(..12)
            .is_some_and(|s| s.eq_ignore_ascii_case("%ProgramDir%"))
        {
            output.push_str(&program_dir.to_string_lossy());
            rest = &rest[12..];
        } else if let Some(c) = rest.chars().next() {
            let c = if c == '\\' {
                std::path::MAIN_SEPARATOR
            } else {
                c
            };
            if !(c == std::path::MAIN_SEPARATOR && output.ends_with(c)) {
                output.push(c);
            }
            rest = &rest[rest.chars().next().map(char::len_utf8).unwrap_or(0)..];
        }
    }
    PathBuf::from(output)
}

pub fn find_in_path(file_name: &str) -> Option<PathBuf> {
    if Path::new(file_name).components().count() != 1 {
        return None;
    }
    env::var_os("PATH").and_then(|path| {
        env::split_paths(&path)
            .map(|dir| dir.join(file_name))
            .find(|path| path.is_file())
    })
}

pub fn is_directory_writable(directory: &Path) -> bool {
    let path = directory.join(format!(".tcp-write-test-{:016x}", rand::random::<u64>()));
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(file) => {
            drop(file);
            fs::remove_file(path).is_ok()
        }
        Err(_) => false,
    }
}

/// Keeping the file open holds the OS lock. Do not unlink it: that would allow two lock inodes.
#[derive(Debug)]
pub struct ProfileLock {
    file: File,
}
impl ProfileLock {
    pub fn acquire(path: &Path) -> Result<Self, PathError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match FileExt::try_lock(&file) {
            Ok(()) => Ok(Self { file }),
            Err(fs4::TryLockError::WouldBlock) => Err(PathError::ProfileLocked),
            Err(fs4::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}
impl Drop for ProfileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

/// `DeleteFiles(dir + '*.<extension>', max_age)`: removes matching regular files modified
/// at least `max_age` ago; a zero age removes them all. Returns how many were removed.
pub fn delete_old_files(dir: &Path, extension: &str, max_age: std::time::Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        let hidden = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
        if hidden || !meta.is_file() || path.extension().and_then(|e| e.to_str()) != Some(extension) {
            continue;
        }
        let old = max_age.is_zero()
            || meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age >= max_age);
        if old && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

struct TemporaryFile(PathBuf);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Durable atomic replacement; errors before rename leave the old file untouched.
///
/// `std::fs::rename` uses replace-existing semantics for files on Windows as well as Unix.
/// A directory-sync error is reported after the replacement, so callers must not retry blindly.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_impl(path, bytes, false, None).map(|_| ())
}

/// As `atomic_write`, but new Unix files are private (0600).
pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_impl(path, bytes, true, None).map(|_| ())
}

/// Check the loaded snapshot under the same lock as replacement, including initially missing files.
pub(crate) fn atomic_write_if_unchanged(path: &Path, bytes: &[u8], expected: Option<&[u8]>) -> io::Result<bool> {
    atomic_write_impl(path, bytes, false, Some(expected))
}

static WRITE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn atomic_write_impl(path: &Path, bytes: &[u8], private: bool, expected: Option<Option<&[u8]>>) -> io::Result<bool> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "target has no file name"))?;
    let mut key = parent.canonicalize()?.join(name);
    if cfg!(windows) {
        key = PathBuf::from(key.to_string_lossy().to_lowercase());
    }
    let lock = {
        let mut locks = WRITE_LOCKS
            .lock()
            .map_err(|_| io::Error::other("atomic-write registry lock poisoned"))?;
        locks.retain(|_, value| value.strong_count() > 0);
        if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(Mutex::new(()));
            locks.insert(key, Arc::downgrade(&lock));
            lock
        }
    };
    let _guard = lock
        .lock()
        .map_err(|_| io::Error::other("atomic-write path lock poisoned"))?;
    if let Some(expected) = expected {
        let current = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if current.as_deref() != expected { return Ok(false); }
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o666 });
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut attempts = 0;
    let (temp, mut file) = loop {
        let mut temp_name = name.to_os_string();
        temp_name.push(format!(".{:016x}.tmp", rand::random::<u64>()));
        let temp = parent.join(temp_name);
        match options.open(&temp) {
            Ok(file) => break (TemporaryFile(temp), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempts < 16 => {
                attempts += 1;
            }
            Err(error) => return Err(error),
        }
    };
    match fs::metadata(path) {
        Ok(metadata) => file.set_permissions(metadata.permissions())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp.0, path)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(true)
}
