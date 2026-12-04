//! Main.pas ResetOptions/ApplyOptions, LoadExitChainOptions and Defaults.ini.
//! New typed TOML only: no legacy INI migration. See docs/SETTINGS_MAP.md.

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use toml::Value;

macro_rules! section {
    ($name:ident { $($field:ident: $ty:ty = $default:expr,)* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name { $(pub $field: $ty,)* }
        impl Default for $name {
            fn default() -> Self { Self { $($field: $default,)* } }
        }
    };
}

mod choices;
mod collections;
mod normalize;
mod schema;
pub use choices::*;
pub use collections::*;
pub use schema::*;

pub const CONFIG_VERSION: i64 = 17;

/// Integer mask: bit meanings remain the Delphi constants/menu tags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SettingMask(pub u32);

/// Inclusive numeric bounds or stable enum names for GUI editors.
#[derive(Debug, Clone, Copy)]
pub struct FieldSpec {
    pub path: &'static str,
    pub min: i64,
    pub max: i64,
    pub choices: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub path: String,
    /// Never includes a rejected value: settings may contain credentials.
    pub message: String,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("settings I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid settings TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("cannot serialize settings: {0}")]
    Serialize(#[from] toml::ser::Error),
}

impl Error {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

section! { Settings {
    config_version: i64 = CONFIG_VERSION,
    main: MainSettings = MainSettings::default(),
    network: NetworkSettings = NetworkSettings::default(),
    filter: FilterSettings = FilterSettings::default(),
    server: ServerSettings = ServerSettings::default(),
    lists: ListsSettings = ListsSettings::default(),
    log: LogSettings = LogSettings::default(),
    routers: RoutersSettings = RoutersSettings::default(),
    circuits: CircuitsSettings = CircuitsSettings::default(),
    scanner: ScannerSettings = ScannerSettings::default(),
    status: StatusSettings = StatusSettings::default(),
    auto_sel_nodes: AutoSelNodesSettings = AutoSelNodesSettings::default(),
    extractor: ExtractorSettings = ExtractorSettings::default(),
    user_overrides: UserOverridesSettings = BuiltinDefaults::get().user_overrides.clone(),
    bridges: Vec<String> = Vec::new(),
    fallback_dirs: Vec<String> = Vec::new(),
    transports: Vec<TransportSettings> = BuiltinDefaults::get().transports.clone(),
    server_transport_options: BTreeMap<String, String> = BuiltinDefaults::get().server_transport_options.clone(),
    hidden_services: Vec<HiddenServiceSettings> = Vec::new(),
    templates: BTreeMap<String, String> = BTreeMap::new(),
    exit_proxies: Vec<ExitProxySettings> = Vec::new(),
} }

impl Settings {
    /// Missing file is a fresh profile. Syntax errors and I/O failures are errors;
    /// individual bad fields are reset without discarding valid neighboring data.
    pub fn load(path: impl AsRef<Path>) -> Result<(Self, Vec<Warning>), Error> {
        let path = path.as_ref();
        match fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok((Self::default(), vec![]))
            }
            Err(error) => Err(Error::io(path, error)),
        }
    }

    pub fn from_toml(text: &str) -> Result<(Self, Vec<Warning>), Error> {
        let input: Value = toml::from_str(text)?;
        let defaults = Value::try_from(Self::default())?;
        let mut warnings = Vec::new();
        let merged = normalize::merge(&input, &defaults, "", &mut warnings)?;
        let mut settings: Self = merged.try_into()?;
        let mut active = false;
        for (index, proxy) in settings.exit_proxies.iter_mut().enumerate() {
            if proxy.active && active {
                proxy.active = false;
                warnings.push(Warning {
                    path: format!("exit_proxies[{index}].active"),
                    message: "only the first active exit proxy is retained".into(),
                });
            }
            active |= proxy.active;
        }
        Ok((settings, warnings))
    }

    /// Same-directory temporary file → fsync → atomic replace. tempfile uses a
    /// private Unix mode and Windows replacement semantics, including existing files.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let contents = toml::to_string_pretty(self)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| Error::io(path, e))?;
        temp.write_all(contents.as_bytes())
            .map_err(|e| Error::io(path, e))?;
        temp.as_file().sync_all().map_err(|e| Error::io(path, e))?;
        temp.persist(path).map_err(|e| Error::io(path, e.error))?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| Error::io(path, e))?;
        Ok(())
    }

    pub fn field_specs() -> &'static [FieldSpec] {
        schema::FIELD_SPECS
    }
}

/// Raw bridge/fallback strings are intentionally left to the bridge parser lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinDefaults {
    pub bridges: BTreeMap<String, Vec<String>>,
    pub fallback_dirs: Vec<String>,
    pub transports: Vec<TransportSettings>,
    pub server_transport_options: BTreeMap<String, String>,
    pub user_overrides: UserOverridesSettings,
}

impl BuiltinDefaults {
    pub const TOML: &'static str = include_str!("../../../../assets/defaults/defaults.toml");

    pub fn get() -> &'static Self {
        static DEFAULTS: OnceLock<BuiltinDefaults> = OnceLock::new();
        DEFAULTS.get_or_init(|| toml::from_str(Self::TOML).unwrap_or_default())
    }
}
