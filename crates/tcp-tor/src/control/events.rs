//! Typed asynchronous control-port events and `GETINFO` replies.
//!
//! Replaces the string slicing in `TControlThread.GetData` (Main.pas 3186–3869) with total,
//! panic-free parsers: every field of every event comes from tor, so every access is checked.
//! Unknown event kinds, statuses and purposes are preserved rather than coerced into a
//! known value (an unrecognised circuit purpose is *not* `GENERAL`).

use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::NaiveDateTime;

use tcp_core::model::{
    BuildFlags, CircuitPurpose, CircuitStatus, ClientProtocol, StreamPurpose, StreamStatus,
};

use super::codec::{CodecError, Reply, words};

/// A value of a known enum, or the raw string tor sent when we do not recognise it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tagged<T> {
    Known(T),
    Unknown(String),
}

impl<T: Copy> Tagged<T> {
    /// The recognised value, if any.
    pub fn known(&self) -> Option<T> {
        match self {
            Self::Known(value) => Some(*value),
            Self::Unknown(_) => None,
        }
    }
}

/// One hop of a circuit path: `$FINGERPRINT~nickname` (or `=nickname`, or bare).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHop {
    /// Upper-case fingerprint without the leading `$`.
    pub fingerprint: String,
    pub nickname: Option<String>,
}

/// `HS_STATE=` of a hidden-service circuit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HsState {
    HsciConnecting,
    HsciIntroSent,
    HsciDone,
    HscrConnecting,
    HscrEstablishedIdle,
    HscrEstablishedWaiting,
    HscrJoined,
    HssiConnecting,
    HssiEstablished,
    HssrConnecting,
    HssrJoined,
    Other(String),
}

impl HsState {
    fn parse(s: &str) -> Self {
        match s {
            "HSCI_CONNECTING" => Self::HsciConnecting,
            "HSCI_INTRO_SENT" => Self::HsciIntroSent,
            "HSCI_DONE" => Self::HsciDone,
            "HSCR_CONNECTING" => Self::HscrConnecting,
            "HSCR_ESTABLISHED_IDLE" => Self::HscrEstablishedIdle,
            "HSCR_ESTABLISHED_WAITING" => Self::HscrEstablishedWaiting,
            "HSCR_JOINED" => Self::HscrJoined,
            "HSSI_CONNECTING" => Self::HssiConnecting,
            "HSSI_ESTABLISHED" => Self::HssiEstablished,
            "HSSR_CONNECTING" => Self::HssrConnecting,
            "HSSR_JOINED" => Self::HssrJoined,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Fields shared by `CIRC` and `CIRC_MINOR` events.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CircuitDetails {
    /// Relay path, entry first. Empty when tor did not report one yet.
    pub path: Vec<PathHop>,
    pub build_flags: BuildFlags,
    /// `None` when the event had no `PURPOSE=`.
    pub purpose: Option<Tagged<CircuitPurpose>>,
    pub hs_state: Option<HsState>,
    pub time_created: Option<SystemTime>,
    /// Every `KEY=VALUE` attribute in wire order (quotes already decoded), e.g. `REASON`.
    pub attrs: Vec<(String, String)>,
}

impl CircuitDetails {
    /// First attribute with this key.
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// `650 CIRC <id> <status> [path] [KEY=VALUE ...]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitEvent {
    pub id: String,
    pub status: Tagged<CircuitStatus>,
    pub details: CircuitDetails,
}

/// `CIRC_MINOR` event kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MinorKind {
    PurposeChanged,
    Cannibalized,
    Other(String),
}

/// `650 CIRC_MINOR <id> <event> [path] [KEY=VALUE ...]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitMinorEvent {
    pub id: String,
    pub kind: MinorKind,
    pub details: CircuitDetails,
    pub old_purpose: Option<Tagged<CircuitPurpose>>,
    pub old_hs_state: Option<HsState>,
}

/// `650 STREAM <id> <status> <circuit> <target> [KEY=VALUE ...]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEvent {
    pub id: String,
    pub status: Tagged<StreamStatus>,
    /// `"0"` while the stream is not attached to a circuit.
    pub circuit_id: String,
    /// `host:port`, the new target for `REMAP`.
    pub target: String,
    pub source_addr: Option<String>,
    /// `None` when absent; an unrecognised purpose is `Tagged::Unknown`.
    pub purpose: Option<Tagged<StreamPurpose>>,
    pub protocol: Option<ClientProtocol>,
    pub attrs: Vec<(String, String)>,
}

/// Severity of a tor log event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogSeverity {
    Debug,
    Info,
    Notice,
    Warn,
    Err,
}

impl LogSeverity {
    /// Parses the event name (`DEBUG`, `INFO`, `NOTICE`, `WARN`, `ERR`).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "DEBUG" => Self::Debug,
            "INFO" => Self::Info,
            "NOTICE" => Self::Notice,
            "WARN" => Self::Warn,
            "ERR" => Self::Err,
            _ => return None,
        })
    }
}

/// Parsed `STATUS_CLIENT` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientStatus {
    /// `BOOTSTRAP PROGRESS=n TAG=... SUMMARY="..."`.
    Bootstrap {
        severity: String,
        progress: u8,
        tag: String,
        summary: String,
        args: Vec<(String, String)>,
    },
    EnoughDirInfo,
    NotEnoughDirInfo,
    CircuitEstablished,
    CircuitNotEstablished {
        reason: String,
    },
    Other {
        severity: String,
        action: String,
        args: Vec<(String, String)>,
    },
}

/// Parsed `STATUS_SERVER` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    pub severity: String,
    pub action: String,
    /// The valid `ADDRESS=` argument, if present.
    pub address: Option<IpAddr>,
    pub args: Vec<(String, String)>,
}

/// A relay announced by `NEWDESC`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescRelay {
    pub fingerprint: String,
    pub nickname: Option<String>,
}

/// Every asynchronous event the runtime understands.
#[derive(Debug, Clone, PartialEq)]
pub enum TorEvent {
    Circuit(CircuitEvent),
    CircuitMinor(CircuitMinorEvent),
    Stream(StreamEvent),
    /// `BW <read> <written>`: bytes since the last event (once per second).
    Bandwidth {
        read: u64,
        written: u64,
    },
    /// `CIRC_BW ID= READ= WRITTEN=`.
    CircuitBandwidth {
        id: String,
        read: u64,
        written: u64,
    },
    /// `STREAM_BW <id> <written> <read>`.
    StreamBandwidth {
        id: String,
        read: u64,
        written: u64,
    },
    StatusClient(ClientStatus),
    StatusServer(ServerStatus),
    /// `NEWCONSENSUS`; `data` is the router-status document when tor attached it.
    NewConsensus {
        data: Option<String>,
    },
    NewDesc(Vec<DescRelay>),
    /// `DEBUG`/`INFO`/`NOTICE`/`WARN`/`ERR` log lines, `message` verbatim.
    Log {
        severity: LogSeverity,
        message: String,
    },
    /// Event kind we do not interpret; the whole first line is kept in `text`.
    Unknown {
        kind: String,
        text: String,
        data: Option<String>,
    },
}

/// Parses one `650` reply (as produced by the codec) into a [`TorEvent`].
pub fn parse_event(reply: &Reply) -> Result<TorEvent, CodecError> {
    if reply.code != 650 {
        return Err(CodecError::Malformed("not an asynchronous event"));
    }
    let first = reply
        .lines
        .first()
        .ok_or(CodecError::Malformed("empty event"))?;
    let text = first.text.as_str();
    let (kind, rest) = split_first(text);
    // Structured events must have well-formed quoting; log and unknown lines stay verbatim
    // (quotes there are ordinary text), so only structured kinds are tokenised.
    let structured = matches!(
        kind,
        "CIRC"
            | "CIRC_MINOR"
            | "STREAM"
            | "BW"
            | "CIRC_BW"
            | "STREAM_BW"
            | "STATUS_CLIENT"
            | "STATUS_SERVER"
            | "NEWDESC"
            | "NEW_DESC"
    );
    let tokens = if structured { words(rest)? } else { Vec::new() };
    let mut args = tokens.iter().map(String::as_str);
    match kind {
        "CIRC" => {
            let id = args
                .next()
                .ok_or(CodecError::Malformed("CIRC id"))?
                .to_owned();
            let status = args.next().ok_or(CodecError::Malformed("CIRC status"))?;
            let status = tag(status, CircuitStatus::parse);
            Ok(TorEvent::Circuit(CircuitEvent {
                id,
                status,
                details: circuit_details(args.collect()),
            }))
        }
        "CIRC_MINOR" => {
            let id = args
                .next()
                .ok_or(CodecError::Malformed("CIRC_MINOR id"))?
                .to_owned();
            let kind = match args
                .next()
                .ok_or(CodecError::Malformed("CIRC_MINOR event"))?
            {
                "PURPOSE_CHANGED" => MinorKind::PurposeChanged,
                "CANNIBALIZED" => MinorKind::Cannibalized,
                other => MinorKind::Other(other.to_owned()),
            };
            let details = circuit_details(args.collect());
            let old_purpose = details
                .attr("OLD_PURPOSE")
                .map(|v| tag(v, CircuitPurpose::parse));
            let old_hs_state = details.attr("OLD_HS_STATE").map(HsState::parse);
            Ok(TorEvent::CircuitMinor(CircuitMinorEvent {
                id,
                kind,
                details,
                old_purpose,
                old_hs_state,
            }))
        }
        "STREAM" => {
            let id = args
                .next()
                .ok_or(CodecError::Malformed("STREAM id"))?
                .to_owned();
            let status = tag(
                args.next().ok_or(CodecError::Malformed("STREAM status"))?,
                StreamStatus::parse,
            );
            let circuit_id = args
                .next()
                .ok_or(CodecError::Malformed("STREAM circuit"))?
                .to_owned();
            let target = args.next().unwrap_or_default().to_owned();
            let attrs = key_values(args);
            let find = |key: &str| {
                attrs
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
            };
            Ok(TorEvent::Stream(StreamEvent {
                id,
                status,
                circuit_id,
                target,
                source_addr: find("SOURCE_ADDR").map(str::to_owned),
                purpose: find("PURPOSE").map(|v| tag(v, StreamPurpose::parse)),
                protocol: find("CLIENT_PROTOCOL").map(ClientProtocol::parse),
                attrs: attrs.clone(),
            }))
        }
        "BW" => {
            let read = number(args.next())?;
            let written = number(args.next())?;
            Ok(TorEvent::Bandwidth { read, written })
        }
        "CIRC_BW" => {
            let attrs = key_values(args);
            let find = |key: &str| {
                attrs
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
            };
            Ok(TorEvent::CircuitBandwidth {
                id: find("ID")
                    .ok_or(CodecError::Malformed("CIRC_BW id"))?
                    .to_owned(),
                read: number(find("READ"))?,
                written: number(find("WRITTEN"))?,
            })
        }
        "STREAM_BW" => {
            // Keyed `ID= WRITTEN= READ=` (Main.pas 3834, current tor) or the older positional
            // `<id> <written> <read>`; either way written precedes read.
            if tokens.first().is_some_and(|t| t.contains('=')) {
                let attrs = key_values(args);
                let find = |key: &str| {
                    attrs
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.as_str())
                };
                Ok(TorEvent::StreamBandwidth {
                    id: find("ID")
                        .ok_or(CodecError::Malformed("STREAM_BW id"))?
                        .to_owned(),
                    read: number(find("READ"))?,
                    written: number(find("WRITTEN"))?,
                })
            } else {
                let id = args
                    .next()
                    .ok_or(CodecError::Malformed("STREAM_BW id"))?
                    .to_owned();
                let written = number(args.next())?;
                let read = number(args.next())?;
                Ok(TorEvent::StreamBandwidth { id, read, written })
            }
        }
        "STATUS_CLIENT" => parse_client_status(args),
        "STATUS_SERVER" => {
            let severity = args
                .next()
                .ok_or(CodecError::Malformed("STATUS_SERVER severity"))?
                .to_owned();
            let action = args
                .next()
                .ok_or(CodecError::Malformed("STATUS_SERVER action"))?
                .to_owned();
            let args = key_values(args);
            let address = args
                .iter()
                .find(|(k, _)| k == "ADDRESS")
                .and_then(|(_, v)| v.trim_matches(['[', ']']).parse::<IpAddr>().ok());
            Ok(TorEvent::StatusServer(ServerStatus {
                severity,
                action,
                address,
                args,
            }))
        }
        "NEWCONSENSUS" => Ok(TorEvent::NewConsensus {
            data: first.data.clone(),
        }),
        "NEWDESC" | "NEW_DESC" => Ok(TorEvent::NewDesc(args.map(desc_relay).collect())),
        other => match LogSeverity::parse(other) {
            Some(severity) => {
                let mut message = rest.to_owned();
                if let Some(data) = &first.data {
                    message.push('\n');
                    message.push_str(data.trim_end_matches('\n'));
                }
                Ok(TorEvent::Log { severity, message })
            }
            None => Ok(TorEvent::Unknown {
                kind: other.to_owned(),
                text: text.to_owned(),
                data: first.data.clone(),
            }),
        },
    }
}

fn parse_client_status<'a>(
    mut args: impl Iterator<Item = &'a str>,
) -> Result<TorEvent, CodecError> {
    let severity = args
        .next()
        .ok_or(CodecError::Malformed("STATUS_CLIENT severity"))?
        .to_owned();
    let action = args
        .next()
        .ok_or(CodecError::Malformed("STATUS_CLIENT action"))?
        .to_owned();
    let kv = key_values(args);
    let find = |key: &str| kv.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    Ok(TorEvent::StatusClient(match action.as_str() {
        "BOOTSTRAP" => {
            // Delphi: StrToIntDef(..., 0); an unparsable value is reported as 0 rather than dropped.
            let progress = find("PROGRESS")
                .and_then(|v| v.parse::<u8>().ok())
                .map_or(0, |p| p.min(100));
            ClientStatus::Bootstrap {
                severity,
                progress,
                tag: find("TAG").unwrap_or_default(),
                summary: find("SUMMARY").unwrap_or_default(),
                args: kv,
            }
        }
        "ENOUGH_DIR_INFO" => ClientStatus::EnoughDirInfo,
        "NOT_ENOUGH_DIR_INFO" => ClientStatus::NotEnoughDirInfo,
        "CIRCUIT_ESTABLISHED" => ClientStatus::CircuitEstablished,
        "CIRCUIT_NOT_ESTABLISHED" => ClientStatus::CircuitNotEstablished {
            reason: find("REASON").unwrap_or_default(),
        },
        _ => ClientStatus::Other {
            severity,
            action,
            args: kv,
        },
    }))
}

/// Splits `"KIND rest of line"`.
fn split_first(text: &str) -> (&str, &str) {
    match text.split_once(' ') {
        Some((kind, rest)) => (kind, rest),
        None => (text, ""),
    }
}

fn tag<T>(raw: &str, parse: impl Fn(&str) -> Option<T>) -> Tagged<T> {
    parse(raw).map_or_else(|| Tagged::Unknown(raw.to_owned()), Tagged::Known)
}

fn number(token: Option<&str>) -> Result<u64, CodecError> {
    token
        .and_then(|t| t.parse().ok())
        .ok_or(CodecError::Malformed("numeric field"))
}

fn key_values<'a>(args: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    args.filter_map(|a| a.split_once('='))
        // Tor can include isolation credentials; never put a password in GUI/debug events.
        .map(|(k, v)| {
            (
                k.to_owned(),
                if k == "SOCKS_PASSWORD" {
                    "<redacted>"
                } else {
                    v
                }
                .to_owned(),
            )
        })
        .collect()
}

/// `$FP~nick`, `$FP=nick`, `$FP` or `nick`.
fn path_hop(token: &str) -> PathHop {
    let body = token.strip_prefix('$').unwrap_or(token);
    match body.split_once(['~', '=']) {
        Some((fp, nick)) => PathHop {
            fingerprint: fp.to_ascii_uppercase(),
            nickname: Some(nick.to_owned()),
        },
        None => PathHop {
            fingerprint: body.to_ascii_uppercase(),
            nickname: None,
        },
    }
}

fn desc_relay(token: &str) -> DescRelay {
    let hop = path_hop(token);
    DescRelay {
        fingerprint: hop.fingerprint,
        nickname: hop.nickname,
    }
}

/// Parses `[path] KEY=VALUE...` after the status. A path token starts with `$` or has no `=`.
fn circuit_details(args: Vec<&str>) -> CircuitDetails {
    let mut details = CircuitDetails::default();
    let mut rest = args.as_slice();
    if let Some(first) = rest.first()
        && (first.starts_with('$') || !first.contains('='))
    {
        details.path = first
            .split(',')
            .filter(|h| !h.is_empty())
            .map(path_hop)
            .collect();
        rest = &rest[1..];
    }
    details.attrs = key_values(rest.iter().copied());
    for (key, value) in &details.attrs {
        match key.as_str() {
            "BUILD_FLAGS" => {
                for flag in value.split(',') {
                    details.build_flags |= match flag {
                        "ONEHOP_TUNNEL" => BuildFlags::ONE_HOP,
                        "IS_INTERNAL" => BuildFlags::INTERNAL,
                        "NEED_CAPACITY" => BuildFlags::NEED_CAPACITY,
                        "NEED_UPTIME" => BuildFlags::NEED_UPTIME,
                        _ => BuildFlags::empty(),
                    };
                }
            }
            "PURPOSE" => details.purpose = Some(tag(value, CircuitPurpose::parse)),
            "HS_STATE" => details.hs_state = Some(HsState::parse(value)),
            "TIME_CREATED" => details.time_created = parse_iso8601(value),
            _ => {}
        }
    }
    details
}

/// `YYYY-MM-DDTHH:MM:SS[.ffffff][Z]` (tor emits UTC) to [`SystemTime`].
///
/// Returns `None` for malformed or impossible dates (month 13, Feb 31, absurd years) and for
/// instants before the Unix epoch.
pub fn parse_iso8601(input: &str) -> Option<SystemTime> {
    let input = input.strip_suffix('Z').unwrap_or(input);
    let naive = NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(input, "%Y-%m-%d %H:%M:%S%.f"))
        .ok()?;
    let utc = naive.and_utc();
    let secs = u64::try_from(utc.timestamp()).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(
        secs,
        utc.timestamp_subsec_nanos().min(999_999_999),
    ))
}

/// Status of an entry guard in `GETINFO entry-guards`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardStatus {
    Up,
    Down,
    NeverConnected,
    Unusable,
    Unlisted,
    Other(String),
}

/// One `entry-guards` line: `$FINGERPRINT~nickname status [time]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryGuard {
    pub fingerprint: String,
    pub nickname: Option<String>,
    pub status: GuardStatus,
    /// Remaining text after the status (usually a timestamp).
    pub detail: Option<String>,
}

/// Kind of `onions/*` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnionKind {
    Current,
    Detached,
}

/// One parsed `GETINFO` answer key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InfoValue {
    Version(String),
    /// `address`: the externally visible IP as tor guesses it.
    Address(String),
    Fingerprint(String),
    EntryGuards(Vec<EntryGuard>),
    /// `ip-to-country/<ip>=<cc>`; `country` is tor's lower-case code or `??`.
    IpToCountry {
        ip: String,
        country: String,
    },
    /// `onions/current` / `onions/detached`: service ids without `.onion`.
    Onions {
        kind: OnionKind,
        ids: Vec<String>,
    },
    Other {
        key: String,
        value: String,
    },
}

/// Parses a `GETINFO` reply; non-`250` replies and the closing `OK` yield no values.
pub fn parse_info(reply: &Reply) -> Vec<InfoValue> {
    if reply.code != 250 {
        return Vec::new();
    }
    let mut values = Vec::new();
    for line in &reply.lines {
        let Some((key, inline)) = line.text.split_once('=') else {
            continue;
        };
        let value = match &line.data {
            Some(data) if inline.is_empty() => data.trim_end_matches('\n').to_owned(),
            Some(data) => format!("{inline}\n{}", data.trim_end_matches('\n')),
            None => inline.to_owned(),
        };
        values.push(match key {
            "version" => InfoValue::Version(value),
            "address" => InfoValue::Address(value),
            "fingerprint" => InfoValue::Fingerprint(value),
            "entry-guards" => {
                InfoValue::EntryGuards(value.lines().filter_map(entry_guard).collect())
            }
            "onions/current" => InfoValue::Onions {
                kind: OnionKind::Current,
                ids: onion_ids(&value),
            },
            "onions/detached" => InfoValue::Onions {
                kind: OnionKind::Detached,
                ids: onion_ids(&value),
            },
            _ => match key.strip_prefix("ip-to-country/") {
                Some(ip) => InfoValue::IpToCountry {
                    ip: ip.to_owned(),
                    country: value.to_ascii_lowercase(),
                },
                None => InfoValue::Other {
                    key: key.to_owned(),
                    value,
                },
            },
        });
    }
    values
}

fn onion_ids(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .map(|id| id.strip_suffix(".onion").unwrap_or(id).to_owned())
        .collect()
}

fn entry_guard(line: &str) -> Option<EntryGuard> {
    let mut parts = line.trim().splitn(3, ' ');
    let hop = path_hop(parts.next().filter(|p| !p.is_empty())?);
    let status = match parts.next()? {
        "up" => GuardStatus::Up,
        "down" => GuardStatus::Down,
        "never-connected" => GuardStatus::NeverConnected,
        "unusable" => GuardStatus::Unusable,
        "unlisted" => GuardStatus::Unlisted,
        other => GuardStatus::Other(other.to_owned()),
    };
    Some(EntryGuard {
        fingerprint: hop.fingerprint,
        nickname: hop.nickname,
        status,
        detail: parts.next().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::codec::ReplyLine;

    #[test]
    fn event_password_attributes_are_redacted() -> Result<(), CodecError> {
        let parsed = parse_event(&event(
            "STREAM 1 NEW 0 example.invalid:443 SOCKS_PASSWORD=\"secret phrase\" PURPOSE=USER",
        ))?;
        assert!(!format!("{parsed:?}").contains("secret phrase"));
        let TorEvent::Stream(stream) = parsed else {
            return Err(CodecError::Malformed("stream"));
        };
        assert!(
            stream
                .attrs
                .iter()
                .any(|(key, value)| key == "SOCKS_PASSWORD" && value == "<redacted>")
        );
        Ok(())
    }

    fn event(text: &str) -> Reply {
        Reply {
            code: 650,
            lines: vec![ReplyLine {
                text: text.to_owned(),
                data: None,
            }],
        }
    }

    const GUARD: &str = "$9695DFC35FFEB861329B9F1AB04C46397020CE31~moria1";
    const MIDDLE: &str = "$BC0E2A1AE0AA4A6B1DE6CC3F1D3A2C4FA5B6C7D8~middle";
    const EXIT: &str = "$0123456789ABCDEF0123456789ABCDEF01234567=exitrelay";

    fn circ(text: &str) -> Result<CircuitEvent, CodecError> {
        match parse_event(&event(text))? {
            TorEvent::Circuit(c) => Ok(c),
            _ => Err(CodecError::Malformed("not a circuit")),
        }
    }

    #[test]
    fn built_general_circuit() -> Result<(), CodecError> {
        let c = circ(&format!(
            "CIRC 17 BUILT {GUARD},{MIDDLE},{EXIT} BUILD_FLAGS=NEED_CAPACITY PURPOSE=GENERAL TIME_CREATED=2024-05-01T12:34:56.123456"
        ))?;
        assert_eq!(c.id, "17");
        assert_eq!(c.status, Tagged::Known(CircuitStatus::Built));
        assert_eq!(c.details.path.len(), 3);
        assert_eq!(
            c.details.path[0].fingerprint,
            "9695DFC35FFEB861329B9F1AB04C46397020CE31"
        );
        assert_eq!(c.details.path[2].nickname.as_deref(), Some("exitrelay"));
        assert_eq!(c.details.build_flags, BuildFlags::NEED_CAPACITY);
        assert_eq!(
            c.details.purpose,
            Some(Tagged::Known(CircuitPurpose::General))
        );
        let created = c
            .details
            .time_created
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        assert_eq!(created, Some(Duration::new(1_714_566_896, 123_456_000)));
        Ok(())
    }

    #[test]
    fn launched_circuit_without_path_and_unknown_purpose() -> Result<(), CodecError> {
        let c = circ(
            "CIRC 5 LAUNCHED BUILD_FLAGS=ONEHOP_TUNNEL,IS_INTERNAL PURPOSE=SHINY_NEW HS_STATE=HSCR_JOINED",
        )?;
        assert!(c.details.path.is_empty());
        assert_eq!(
            c.details.build_flags,
            BuildFlags::ONE_HOP | BuildFlags::INTERNAL
        );
        assert_eq!(c.details.purpose, Some(Tagged::Unknown("SHINY_NEW".into())));
        assert_eq!(c.details.hs_state, Some(HsState::HscrJoined));
        Ok(())
    }

    #[test]
    fn quoted_attribute_with_spaces_and_broken_quote() -> Result<(), CodecError> {
        let c = circ(&format!(
            "CIRC 9 FAILED {GUARD} PURPOSE=GENERAL SOCKS_USERNAME=\"a b\" REASON=TIMEOUT"
        ))?;
        assert_eq!(c.details.attr("SOCKS_USERNAME"), Some("a b"));
        assert_eq!(c.details.attr("REASON"), Some("TIMEOUT"));
        assert!(circ("CIRC 9 CLOSED PURPOSE=GENERAL SOCKS_USERNAME=\"oops").is_err());
        assert!(circ("CIRC 9 CLOSED SOCKS_USERNAME=\"bad\\q\"").is_err());
        Ok(())
    }

    #[test]
    fn circ_minor_purpose_changed() -> Result<(), CodecError> {
        let TorEvent::CircuitMinor(m) = parse_event(&event(&format!(
            "CIRC_MINOR 21 PURPOSE_CHANGED {GUARD},{EXIT} BUILD_FLAGS=IS_INTERNAL PURPOSE=CONFLUX_LINKED OLD_PURPOSE=CONFLUX_UNLINKED"
        )))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(m.kind, MinorKind::PurposeChanged);
        assert_eq!(
            m.details.purpose,
            Some(Tagged::Known(CircuitPurpose::ConfluxLinked))
        );
        assert_eq!(
            m.old_purpose,
            Some(Tagged::Known(CircuitPurpose::ConfluxUnlinked))
        );
        Ok(())
    }

    #[test]
    fn stream_events() -> Result<(), CodecError> {
        let TorEvent::Stream(s) = parse_event(&event(
            "STREAM 42 NEW 0 check.torproject.org:443 SOURCE_ADDR=127.0.0.1:50234 PURPOSE=USER CLIENT_PROTOCOL=SOCKS5 NYM_EPOCH=0 SESSION_GROUP=-4 ISO_FIELDS=CLIENTADDR,SESSION_GROUP,NYM_EPOCH",
        ))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(s.status, Tagged::Known(StreamStatus::New));
        assert_eq!(s.circuit_id, "0");
        assert_eq!(s.target, "check.torproject.org:443");
        assert_eq!(s.source_addr.as_deref(), Some("127.0.0.1:50234"));
        assert_eq!(s.purpose, Some(Tagged::Known(StreamPurpose::User)));
        assert_eq!(s.protocol, Some(ClientProtocol::Socks5));
        let TorEvent::Stream(s) =
            parse_event(&event("STREAM 42 REMAP 17 93.184.216.34:443 SOURCE=EXIT"))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(s.status, Tagged::Known(StreamStatus::Remap));
        assert_eq!(s.target, "93.184.216.34:443");
        Ok(())
    }

    #[test]
    fn bandwidth_events() -> Result<(), CodecError> {
        assert_eq!(
            parse_event(&event("BW 1024 2048"))?,
            TorEvent::Bandwidth {
                read: 1024,
                written: 2048
            }
        );
        assert_eq!(
            parse_event(&event(
                "CIRC_BW ID=17 READ=498 WRITTEN=512 DELIVERED_READ=400"
            ))?,
            TorEvent::CircuitBandwidth {
                id: "17".into(),
                read: 498,
                written: 512
            }
        );
        assert_eq!(
            parse_event(&event("STREAM_BW 42 100 200 TIME=2024-05-01T12:34:56.1"))?,
            TorEvent::StreamBandwidth {
                id: "42".into(),
                written: 100,
                read: 200
            }
        );
        assert_eq!(
            parse_event(&event(
                "STREAM_BW ID=42 WRITTEN=100 READ=200 TIME=2024-05-01T12:34:56.1"
            ))?,
            TorEvent::StreamBandwidth {
                id: "42".into(),
                written: 100,
                read: 200
            }
        );
        assert!(parse_event(&event("STREAM_BW ID=42 WRITTEN=100")).is_err());
        assert!(parse_event(&event("BW lots 1")).is_err());
        assert!(parse_event(&event("BW 1")).is_err());
        Ok(())
    }

    #[test]
    fn status_client_bootstrap() -> Result<(), CodecError> {
        let TorEvent::StatusClient(ClientStatus::Bootstrap {
            progress,
            tag,
            summary,
            ..
        }) = parse_event(&event(
            "STATUS_CLIENT NOTICE BOOTSTRAP PROGRESS=14 TAG=handshake SUMMARY=\"Handshaking with a relay\"",
        ))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(
            (progress, tag.as_str(), summary.as_str()),
            (14, "handshake", "Handshaking with a relay")
        );
        assert!(matches!(
            parse_event(&event("STATUS_CLIENT NOTICE CIRCUIT_ESTABLISHED"))?,
            TorEvent::StatusClient(ClientStatus::CircuitEstablished)
        ));
        assert!(matches!(
            parse_event(&event(
                "STATUS_CLIENT WARN CIRCUIT_NOT_ESTABLISHED REASON=EXTERNAL_ADDRESS"
            ))?,
            TorEvent::StatusClient(ClientStatus::CircuitNotEstablished { .. })
        ));
        Ok(())
    }

    #[test]
    fn status_server_address() -> Result<(), CodecError> {
        let TorEvent::StatusServer(s) = parse_event(&event(
            "STATUS_SERVER NOTICE EXTERNAL_ADDRESS ADDRESS=203.0.113.7 HOSTNAME=host METHOD=DIRSERV",
        ))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(s.address, "203.0.113.7".parse::<IpAddr>().ok());
        assert_eq!(s.action, "EXTERNAL_ADDRESS");
        let TorEvent::StatusServer(s) = parse_event(&event(
            "STATUS_SERVER NOTICE EXTERNAL_ADDRESS ADDRESS=bogus",
        ))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(s.address, None);
        Ok(())
    }

    #[test]
    fn consensus_desc_log_and_unknown() -> Result<(), CodecError> {
        let reply = Reply {
            code: 650,
            lines: vec![
                ReplyLine {
                    text: "NEWCONSENSUS".into(),
                    data: Some("r a b c\ns Fast\n".into()),
                },
                ReplyLine {
                    text: "OK".into(),
                    data: None,
                },
            ],
        };
        assert_eq!(
            parse_event(&reply)?,
            TorEvent::NewConsensus {
                data: Some("r a b c\ns Fast\n".into())
            }
        );
        let TorEvent::NewDesc(relays) = parse_event(&event(&format!("NEWDESC {GUARD} {EXIT}")))?
        else {
            return Err(CodecError::Malformed("wrong event"));
        };
        assert_eq!(relays.len(), 2);
        assert_eq!(relays[0].nickname.as_deref(), Some("moria1"));
        assert_eq!(
            parse_event(&event("NOTICE Bootstrapped 100% (done): Done"))?,
            TorEvent::Log {
                severity: LogSeverity::Notice,
                message: "Bootstrapped 100% (done): Done".into()
            }
        );
        // Log and unknown lines are verbatim: quotes are ordinary text, never an error.
        assert_eq!(
            parse_event(&event("WARN Unbalanced \"quote and \\ backslash"))?,
            TorEvent::Log {
                severity: LogSeverity::Warn,
                message: "Unbalanced \"quote and \\ backslash".into()
            }
        );
        assert!(
            matches!(parse_event(&event("HS_DESC REQUESTED \"abc"))?, TorEvent::Unknown { kind, .. } if kind == "HS_DESC")
        );
        assert!(
            parse_event(&Reply {
                code: 250,
                lines: vec![]
            })
            .is_err()
        );
        assert!(
            parse_event(&Reply {
                code: 650,
                lines: vec![]
            })
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn iso8601_rejects_garbage() {
        assert!(parse_iso8601("not a date").is_none());
        assert!(parse_iso8601("2024-13-01T00:00:00").is_none());
        assert!(parse_iso8601("1960-01-01T00:00:00").is_none());
        assert!(parse_iso8601("2024-02-31T00:00:00").is_none());
        assert!(parse_iso8601("2023-02-29T00:00:00").is_none());
        assert!(parse_iso8601("2024-04-31T00:00:00").is_none());
        assert!(parse_iso8601("2024-00-10T00:00:00").is_none());
        assert!(parse_iso8601("99999999999999999999-01-01T00:00:00").is_none());
        assert!(parse_iso8601("9223372036854775807-12-31T23:59:59").is_none());
        assert!(parse_iso8601("262143-01-01T00:00:00").is_none());
        assert!(parse_iso8601("2024-05-01T25:00:00").is_none());
        assert!(parse_iso8601("2024-05-01T12:00:00.12x").is_none());
        assert!(parse_iso8601("").is_none());
        assert_eq!(
            parse_iso8601("2024-02-29T00:00:00"),
            Some(UNIX_EPOCH + Duration::from_secs(1_709_164_800))
        );
        assert_eq!(
            parse_iso8601("1970-01-01T00:00:01"),
            Some(UNIX_EPOCH + Duration::from_secs(1))
        );
    }

    fn info(lines: &[(&str, Option<&str>)]) -> Reply {
        Reply {
            code: 250,
            lines: lines
                .iter()
                .map(|(t, d)| ReplyLine {
                    text: (*t).to_owned(),
                    data: d.map(str::to_owned),
                })
                .collect(),
        }
    }

    #[test]
    fn getinfo_values() {
        let values = parse_info(&info(&[
            ("version=0.4.8.13 (git-abc)", None),
            ("address=203.0.113.7", None),
            ("fingerprint=0123456789ABCDEF0123456789ABCDEF01234567", None),
            ("ip-to-country/8.8.8.8=US", None),
            (
                "entry-guards=",
                Some(
                    "$9695DFC35FFEB861329B9F1AB04C46397020CE31~moria1 up\n$BC0E2A1AE0AA4A6B1DE6CC3F1D3A2C4FA5B6C7D8 never-connected 2024-05-01 12:00:00\n",
                ),
            ),
            (
                "onions/current=",
                Some("abcdefghijklmnop.onion\nsecondservice\n"),
            ),
            ("onions/detached=oneid", None),
            ("OK", None),
        ]));
        assert_eq!(values[0], InfoValue::Version("0.4.8.13 (git-abc)".into()));
        assert_eq!(values[1], InfoValue::Address("203.0.113.7".into()));
        assert_eq!(
            values[3],
            InfoValue::IpToCountry {
                ip: "8.8.8.8".into(),
                country: "us".into()
            }
        );
        let InfoValue::EntryGuards(guards) = &values[4] else {
            panic!("guards")
        };
        assert_eq!(guards.len(), 2);
        assert_eq!(guards[0].status, GuardStatus::Up);
        assert_eq!(guards[1].status, GuardStatus::NeverConnected);
        assert_eq!(guards[1].detail.as_deref(), Some("2024-05-01 12:00:00"));
        assert_eq!(
            values[5],
            InfoValue::Onions {
                kind: OnionKind::Current,
                ids: vec!["abcdefghijklmnop".into(), "secondservice".into()]
            }
        );
        assert_eq!(
            values[6],
            InfoValue::Onions {
                kind: OnionKind::Detached,
                ids: vec!["oneid".into()]
            }
        );
        assert_eq!(values.len(), 7);
        assert!(
            parse_info(&Reply {
                code: 552,
                lines: vec![]
            })
            .is_empty()
        );
    }
}
