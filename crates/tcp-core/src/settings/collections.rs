//! Main.pas LoadTransportsData/LoadHiddenServices and ExitProxyForm.LoadExitProxies.
use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    #[default]
    Client,
    Server,
    Both,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportState {
    #[default]
    Auto,
    Enabled,
    Disabled,
}

section! { TransportSettings {
    names: Vec<String> = Vec::new(),
    handler: String = String::new(),
    kind: TransportKind = TransportKind::Client,
    state: TransportState = TransportState::Auto,
    params: String = String::new(),
    params_enabled: bool = false,
} }

section! { HiddenServiceSettings {
    name: String = String::new(),
    version: i64 = 3,
    introduction_points: i64 = 3,
    max_streams: i64 = 0,
    enabled: bool = true,
    ports: Vec<HiddenServicePort> = Vec::new(),
} }

section! { HiddenServicePort {
    address: String = "127.0.0.1".into(),
    real_port: i64 = 80,
    virtual_port: i64 = 80,
} }

section! { ExitProxySettings {
    host: String = String::new(),
    port: i64 = 1080,
    user: String = String::new(),
    password: String = String::new(),
    active: bool = false,
} }

pub(super) const COLLECTION_SPECS: &[FieldSpec] = &[
    FieldSpec {
        path: "hidden_services[].version",
        min: 3,
        max: 3,
        choices: &[],
    },
    FieldSpec {
        path: "hidden_services[].introduction_points",
        min: 3,
        max: 20,
        choices: &[],
    },
    FieldSpec {
        path: "hidden_services[].max_streams",
        min: 0,
        max: 65535,
        choices: &[],
    },
    FieldSpec {
        path: "hidden_services[].ports[].real_port",
        min: 1,
        max: 65535,
        choices: &[],
    },
    FieldSpec {
        path: "hidden_services[].ports[].virtual_port",
        min: 1,
        max: 65535,
        choices: &[],
    },
    FieldSpec {
        path: "exit_proxies[].port",
        min: 1,
        max: 65535,
        choices: &[],
    },
    FieldSpec {
        path: "transports[].kind",
        min: 0,
        max: 0,
        choices: &["client", "server", "both"],
    },
    FieldSpec {
        path: "transports[].state",
        min: 0,
        max: 0,
        choices: &["auto", "enabled", "disabled"],
    },
];
