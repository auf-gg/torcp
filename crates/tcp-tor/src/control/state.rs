//! Pure circuit/stream aggregation: `CircuitsDic`, `StreamsDic`, `ConfluxLinks`, `DirFetches`.
//!
//! Ports the state transitions of `TControlThread.GetData` (CIRC / CIRC_MINOR / STREAM /
//! *_BW, Main.pas 3186–3869), `TTcp.CloseCircuitInternal` (20938) and `TTcp.CloseStreams`
//! (21238). Nothing here performs I/O or touches the UI: [`CircuitState::apply`] folds a
//! [`TorEvent`] into the maps and returns a [`Changes`] summary telling the caller which
//! side effects Delphi performed inline (refresh grids, pick the exit circuit, ...).
//!
//! Counters are idempotent and saturating: a stream is counted on at most one circuit, so
//! replayed or reordered events never underflow or double count.

use std::collections::{HashMap, HashSet};

use tcp_core::model::{
    BuildFlags, CircuitFlags, CircuitId, CircuitInfo, CircuitPurpose, ClientProtocol, StreamId,
    StreamInfo, StreamPurpose, StreamStatus,
};

use super::ControlSnapshot;
use super::codec::{Reply, ReplyLine};
use super::events::{
    CircuitDetails, CircuitEvent, CircuitMinorEvent, MinorKind, StreamEvent, Tagged, TorEvent,
    parse_event,
};
use tcp_core::model::CircuitStatus;

/// Missing or unrecognised `PURPOSE=` is [`CircuitPurpose::Unknown`] (Delphi: `-1`), never `GENERAL`.
fn purpose_of(purpose: Option<&Tagged<CircuitPurpose>>) -> CircuitPurpose {
    purpose
        .and_then(Tagged::known)
        .unwrap_or(CircuitPurpose::Unknown)
}

/// `GetCircuitFlags`/`GetSpecialFlags`. `None` means a purpose we do not know: it maps to
/// [`CircuitFlags::OTHER`], never to the `GENERAL` (exit) flags.
pub fn circuit_flags(build_flags: BuildFlags, purpose: CircuitPurpose) -> CircuitFlags {
    use CircuitFlags as F;
    use CircuitPurpose as P;
    if build_flags.contains(BuildFlags::ONE_HOP) {
        return F::DIR_REQUEST;
    }
    let special = |base: F| {
        base | if build_flags.contains(BuildFlags::INTERNAL) {
            F::INTERNAL
        } else {
            F::EXIT
        }
    };
    match purpose {
        P::General => special(F::empty()),
        P::HsClientHsDir => F::HIDDEN_SERVICE | F::CLIENT | F::DIR_REQUEST,
        P::HsClientIntro => F::HIDDEN_SERVICE | F::CLIENT | F::INTRO,
        P::HsClientRend => F::HIDDEN_SERVICE | F::CLIENT | F::REND,
        P::HsServiceHsDir => F::HIDDEN_SERVICE | F::SERVICE | F::DIR_REQUEST,
        P::HsServiceIntro => F::HIDDEN_SERVICE | F::SERVICE | F::INTRO,
        P::HsServiceRend => F::HIDDEN_SERVICE | F::SERVICE | F::REND,
        P::HsVanguards => F::HIDDEN_SERVICE | F::VANGUARDS,
        P::PathBiasTesting => F::PATH_BIAS_TESTING,
        P::Testing => F::TESTING,
        P::CircuitPadding => F::CIRCUIT_PADDING,
        P::MeasureTimeout => F::MEASURE_TIMEOUT,
        P::Controller => F::CONTROLLER,
        P::ConfluxLinked => special(F::CONFLUX_LINKED),
        P::ConfluxUnlinked => special(F::CONFLUX_UNLINKED),
        P::Unknown => F::OTHER,
    }
}

/// A stream became attached (`SENTCONNECT`) to a non-internal circuit as a user stream whose
/// circuit is not the currently selected exit circuit: Delphi's "exit changed" block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserStreamExit {
    pub stream_id: StreamId,
    pub circuit_id: CircuitId,
    /// Fingerprint of the circuit's last hop, if the path is known.
    pub exit_fingerprint: Option<String>,
    pub protocol: ClientProtocol,
}

/// What a call to [`CircuitState::apply`] changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    /// `CircuitsUpdated`.
    pub circuits: bool,
    /// `StreamsUpdated`.
    pub streams: bool,
    /// A `CLOSED` circuit event was processed.
    pub closed_circuit: Option<CircuitId>,
    /// The closed circuit was the selected exit circuit (state cleared it).
    pub exit_circuit_closed: bool,
    pub user_stream_exit: Option<UserStreamExit>,
    /// A directory-fetch stream was created on circuit `0`; the caller may run
    /// [`CircuitState::check_dir_fetch`] on it.
    pub new_dir_fetch: Option<StreamId>,
    /// Target of a `CLOSED` stream whose circuit was unknown (Delphi's check-URL retry hook).
    pub orphan_closed_target: Option<String>,
}

/// `TFetchInfo`: failed directory fetches against one bridge/relay address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchInfo {
    pub ip: String,
    pub port: u16,
    pub fails: u32,
}

/// Outside knowledge needed by [`CircuitState::check_dir_fetch`] (settings, routers, bridges).
pub trait DirFetchPolicy {
    /// `udMaxDirFails`.
    fn max_fails(&self) -> u32;
    /// The target relay is a bridge with a pluggable transport (`NewBridgesList` entry whose
    /// parsed transport is non-empty and `rfRelay` set on the router `hash`).
    fn is_transport_bridge(&self, relay_hash: &str, bridge_key: &str) -> bool;
    /// `IpInReservedRanges(ip, rtDoc)`.
    fn is_reserved(&self, ip: &str) -> bool;
}

/// Result of [`CircuitState::check_dir_fetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirFetchOutcome {
    /// Not a `DIR_FETCH` stream to an `.exit` target.
    NotApplicable,
    /// First fetch seen for this address.
    Recorded,
    /// Failure counted, still below the limit.
    Counted(u32),
    /// Transport bridge: mark the port dead immediately.
    TransportBridgeDead { host: String, port: u16 },
    /// Too many failures: mark `PORT_FAKE` when `reserved`, else `PORT_DEAD`.
    Exhausted {
        host: String,
        port: u16,
        reserved: bool,
    },
}

/// `TryParseTarget` for `ttExit`: `host.$HASH.exit:port` / `host.HASH.exit:port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitTarget {
    pub hash: String,
    pub host: String,
    pub port: u16,
}

/// Parses an `.exit` stream target; `None` for anything else or malformed input.
pub fn parse_exit_target(target: &str) -> Option<ExitTarget> {
    let (_, port) = target.rsplit_once(':')?;
    let port = port.parse().ok()?;
    let exit = target.rfind(".exit:")?;
    let hash = target.get(exit.checked_sub(40)?..exit)?;
    if !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let prefix = target.get(..exit - 40)?;
    let host = prefix
        .strip_suffix(".$")
        .or_else(|| prefix.strip_suffix('.'))?;
    Some(ExitTarget {
        hash: hash.to_ascii_uppercase(),
        host: host.to_owned(),
        port,
    })
}

/// Which streams of a circuit to close (`TCloseType`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamSelection {
    /// `ctCircuit`: every stream of the circuit.
    All,
    /// `ctTarget`: streams whose target is in the set.
    Targets(HashSet<String>),
    /// `ctStream`: streams whose id is in the set.
    Ids(HashSet<StreamId>),
}

/// The aggregated circuit/stream picture of one control connection.
#[derive(Debug, Clone, Default)]
pub struct CircuitState {
    /// `CircuitsDic`.
    pub circuits: HashMap<CircuitId, CircuitInfo>,
    /// `StreamsDic`.
    pub streams: HashMap<StreamId, StreamInfo>,
    /// `ConfluxLinks`: circuit ↔ circuit once linked, exit fingerprint → circuit while pending.
    pub conflux_links: HashMap<String, String>,
    /// Streams whose `PURPOSE=` we did not recognise.
    pub unknown_purpose_streams: HashSet<StreamId>,
    /// Delphi's `Circuit`: the circuit currently shown as the exit. Set by the caller.
    pub exit_circuit: Option<CircuitId>,
    /// `DirFetches`, keyed by `host|port`.
    pub dir_fetches: HashMap<String, FetchInfo>,
    /// `FailedBridgesCount`.
    pub failed_bridges: u32,
    /// Stream → circuit it is currently counted on in `CircuitInfo::streams`.
    attached: HashMap<StreamId, CircuitId>,
}

impl CircuitState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything (connection lost / restarted).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Folds one event into the state.
    pub fn apply(&mut self, event: &TorEvent) -> Changes {
        match event {
            TorEvent::Circuit(e) => self.apply_circuit(e),
            TorEvent::CircuitMinor(e) => self.apply_minor(e),
            TorEvent::Stream(e) => self.apply_stream(e),
            TorEvent::CircuitBandwidth { id, read, written } => {
                let mut changes = Changes::default();
                if let Some(circuit) = self.circuits.get_mut(id) {
                    circuit.bytes_read = circuit.bytes_read.saturating_add(*read);
                    circuit.bytes_written = circuit.bytes_written.saturating_add(*written);
                    changes.circuits = true;
                }
                changes
            }
            TorEvent::StreamBandwidth { id, read, written } => {
                let mut changes = Changes::default();
                if let Some(stream) = self.streams.get_mut(id) {
                    stream.bytes_read = stream.bytes_read.saturating_add(*read);
                    stream.bytes_written = stream.bytes_written.saturating_add(*written);
                    changes.streams = true;
                }
                changes
            }
            _ => Changes::default(),
        }
    }

    fn apply_circuit(&mut self, event: &CircuitEvent) -> Changes {
        let mut changes = Changes::default();
        match event.status {
            Tagged::Known(CircuitStatus::Built) => {
                self.insert_built(&event.id, &event.details);
                changes.circuits = true;
            }
            Tagged::Known(CircuitStatus::Closed) => {
                changes.circuits = self.close_circuit(&event.id);
                changes.streams = changes.circuits;
                changes.closed_circuit = Some(event.id.clone());
                if self.exit_circuit.as_deref() == Some(event.id.as_str()) {
                    self.exit_circuit = None;
                    changes.exit_circuit_closed = true;
                }
            }
            _ => {}
        }
        changes
    }

    /// `BUILT`: (re)creates the entry. A repeated `BUILT` keeps accumulated counters.
    fn insert_built(&mut self, id: &str, details: &CircuitDetails) {
        let purpose = purpose_of(details.purpose.as_ref());
        let existing = self.circuits.get(id);
        let info = CircuitInfo {
            build_flags: details.build_flags,
            purpose,
            streams: existing.map_or(0, |c| c.streams),
            nodes: details.path.iter().map(|h| h.fingerprint.clone()).collect(),
            created: details
                .time_created
                .or_else(|| existing.and_then(|c| c.created)),
            bytes_read: existing.map_or(0, |c| c.bytes_read),
            bytes_written: existing.map_or(0, |c| c.bytes_written),
            flags: circuit_flags(details.build_flags, purpose),
        };
        self.circuits.insert(id.to_owned(), info);
    }

    fn apply_minor(&mut self, event: &CircuitMinorEvent) -> Changes {
        let mut changes = Changes::default();
        if event.kind != MinorKind::PurposeChanged {
            return changes;
        }
        let Some(new_purpose) = &event.details.purpose else {
            return changes;
        };
        let purpose = purpose_of(Some(new_purpose));
        let Some(circuit) = self.circuits.get_mut(&event.id) else {
            return changes;
        };
        circuit.purpose = purpose;
        circuit.flags = circuit_flags(circuit.build_flags, purpose);
        let exit = circuit.nodes.last().cloned();
        changes.circuits = true;
        if purpose == CircuitPurpose::ConfluxLinked
            && let Some(exit) = exit
        {
            self.link_conflux(&event.id, exit);
        }
        changes
    }

    /// Pairs the two legs of a conflux set by their shared exit fingerprint. Idempotent.
    fn link_conflux(&mut self, circuit_id: &str, exit: String) {
        if self.conflux_links.contains_key(circuit_id) || exit.is_empty() {
            return;
        }
        match self.conflux_links.get(&exit).cloned() {
            Some(other) if other == circuit_id => {}
            Some(other) => {
                self.conflux_links
                    .insert(circuit_id.to_owned(), other.clone());
                self.conflux_links.insert(other, circuit_id.to_owned());
                self.conflux_links.remove(&exit);
            }
            None => {
                self.conflux_links.insert(exit, circuit_id.to_owned());
            }
        }
    }

    /// `CloseCircuitInternal`: removes the circuit; for a linked conflux leg its streams move
    /// to the other leg. Returns whether the circuit existed. Safe to call repeatedly.
    pub fn close_circuit(&mut self, id: &str) -> bool {
        let Some(circuit) = self.circuits.remove(id) else {
            return false;
        };
        if circuit.purpose == CircuitPurpose::ConfluxLinked
            && let Some(linked) = self.conflux_links.get(id).cloned()
            && circuit.streams > 0
            && self.circuits.contains_key(&linked)
        {
            let mut moved = 0u32;
            for (stream_id, stream) in &mut self.streams {
                if stream.circuit_id == id {
                    stream.circuit_id = linked.clone();
                    moved = moved.saturating_add(1);
                    if self.attached.get(stream_id).is_some_and(|c| c == id) {
                        self.attached.insert(stream_id.clone(), linked.clone());
                    }
                }
            }
            if let Some(target) = self.circuits.get_mut(&linked) {
                target.streams = target.streams.saturating_add(moved);
            }
        }
        // Drop this circuit's own link and every entry pointing at it (also pending exit keys).
        self.conflux_links.remove(id);
        self.conflux_links.retain(|_, v| v != id);
        true
    }

    fn apply_stream(&mut self, event: &StreamEvent) -> Changes {
        let mut changes = Changes::default();
        let Tagged::Known(status) = event.status else {
            return changes;
        };
        match status {
            StreamStatus::New => {
                self.remove_stream(&event.id);
                let purpose = event.purpose.as_ref().and_then(Tagged::known);
                if matches!(event.purpose, Some(Tagged::Unknown(_))) {
                    self.unknown_purpose_streams.insert(event.id.clone());
                }
                self.streams.insert(
                    event.id.clone(),
                    StreamInfo {
                        circuit_id: event.circuit_id.clone(),
                        target: event.target.clone(),
                        source_addr: event.source_addr.clone().unwrap_or_default(),
                        dest_addr: String::new(),
                        purpose: purpose.unwrap_or_default(),
                        protocol: event.protocol.unwrap_or_default(),
                        bytes_read: 0,
                        bytes_written: 0,
                    },
                );
                changes.streams = true;
                if event.circuit_id == "0" && purpose == Some(StreamPurpose::DirFetch) {
                    changes.new_dir_fetch = Some(event.id.clone());
                }
            }
            StreamStatus::SentConnect => self.sent_connect(event, &mut changes),
            StreamStatus::Remap => {
                if let Some(stream) = self.streams.get_mut(&event.id) {
                    stream.dest_addr = event.target.clone();
                    changes.streams = true;
                }
            }
            StreamStatus::Detached => {
                if self.detach(&event.id) {
                    changes.circuits = true;
                }
            }
            StreamStatus::Closed => {
                let known_circuit = self.circuits.contains_key(&event.circuit_id);
                changes.circuits = self.detach(&event.id);
                if self.streams.contains_key(&event.id) || !known_circuit {
                    changes.streams = true;
                }
                self.remove_stream_entry(&event.id);
                if !known_circuit {
                    changes.orphan_closed_target = Some(event.target.clone());
                }
            }
            _ => {}
        }
        changes
    }

    fn sent_connect(&mut self, event: &StreamEvent, changes: &mut Changes) {
        let Some(stream) = self.streams.get_mut(&event.id) else {
            return;
        };
        stream.circuit_id = event.circuit_id.clone();
        changes.streams = true;
        let is_user = stream.purpose == StreamPurpose::User
            && !self.unknown_purpose_streams.contains(&event.id);
        let protocol = stream.protocol;
        if self.circuits.contains_key(&event.circuit_id) {
            // Idempotent: counted once per (stream, circuit); moving between circuits uncounts the old.
            let previous = self
                .attached
                .insert(event.id.clone(), event.circuit_id.clone());
            if previous.as_deref() != Some(event.circuit_id.as_str()) {
                if let Some(old) = previous.and_then(|p| self.circuits.get_mut(&p)) {
                    old.streams = old.streams.saturating_sub(1);
                }
                if let Some(circuit) = self.circuits.get_mut(&event.circuit_id) {
                    circuit.streams = circuit.streams.saturating_add(1);
                }
            }
            changes.circuits = true;
        }
        if is_user
            && self.exit_circuit.as_deref() != Some(event.circuit_id.as_str())
            && let Some(circuit) = self.circuits.get(&event.circuit_id)
            && !circuit.build_flags.contains(BuildFlags::INTERNAL)
        {
            changes.user_stream_exit = Some(UserStreamExit {
                stream_id: event.id.clone(),
                circuit_id: event.circuit_id.clone(),
                exit_fingerprint: circuit.nodes.last().cloned(),
                protocol,
            });
        }
    }

    /// Uncounts a stream from its circuit. Returns whether a counter changed.
    fn detach(&mut self, stream_id: &str) -> bool {
        match self.attached.remove(stream_id) {
            Some(circuit_id) => match self.circuits.get_mut(&circuit_id) {
                Some(circuit) => {
                    circuit.streams = circuit.streams.saturating_sub(1);
                    true
                }
                None => false,
            },
            None => false,
        }
    }

    fn remove_stream_entry(&mut self, id: &str) {
        self.streams.remove(id);
        self.unknown_purpose_streams.remove(id);
    }

    fn remove_stream(&mut self, id: &str) {
        self.detach(id);
        self.remove_stream_entry(id);
    }

    /// Replaces the state with a `GETINFO circuit-status stream-status` snapshot (used to
    /// resync after dropped events). Lines are parsed through [`parse_event`] as synthetic
    /// `CIRC`/`STREAM` events; unparsable lines are skipped. Metadata the snapshot does not
    /// carry (stream purpose/protocol/bytes, circuit byte counters) is kept from the old
    /// state, counters are recomputed, and conflux links are rebuilt from shared exits.
    pub fn replace_snapshot(&mut self, snapshot: &ControlSnapshot) -> Changes {
        self.attached.clear();
        self.conflux_links.clear();
        let mut seen = HashSet::new();
        for event in snapshot_events(&snapshot.circuit_status, "CIRC") {
            if let TorEvent::Circuit(circuit) = event
                && circuit.status == Tagged::Known(CircuitStatus::Built)
            {
                self.insert_built(&circuit.id, &circuit.details);
                seen.insert(circuit.id);
            }
        }
        self.circuits.retain(|id, _| seen.contains(id));
        for circuit in self.circuits.values_mut() {
            circuit.streams = 0;
        }
        let mut linked: Vec<(&String, String)> = self
            .circuits
            .iter()
            .filter(|(_, c)| c.purpose == CircuitPurpose::ConfluxLinked)
            .filter_map(|(id, c)| c.nodes.last().map(|exit| (id, exit.clone())))
            .collect();
        linked.sort_unstable();
        let linked: Vec<(String, String)> = linked
            .into_iter()
            .map(|(id, exit)| (id.clone(), exit))
            .collect();
        for (id, exit) in linked {
            self.link_conflux(&id, exit);
        }

        let mut old = std::mem::take(&mut self.streams);
        for event in snapshot_events(&snapshot.stream_status, "STREAM") {
            let TorEvent::Stream(event) = event else {
                continue;
            };
            if matches!(
                event.status,
                Tagged::Known(StreamStatus::Closed | StreamStatus::Failed)
            ) {
                continue;
            }
            let mut info = old.remove(&event.id).unwrap_or_else(|| StreamInfo {
                circuit_id: String::new(),
                target: String::new(),
                source_addr: event.source_addr.clone().unwrap_or_default(),
                dest_addr: String::new(),
                purpose: event
                    .purpose
                    .as_ref()
                    .and_then(Tagged::known)
                    .unwrap_or_default(),
                protocol: event.protocol.unwrap_or_default(),
                bytes_read: 0,
                bytes_written: 0,
            });
            info.circuit_id = event.circuit_id.clone();
            if !event.target.is_empty() {
                info.target = event.target.clone();
            }
            if let Some(circuit) = self.circuits.get_mut(&event.circuit_id) {
                circuit.streams = circuit.streams.saturating_add(1);
                self.attached
                    .insert(event.id.clone(), event.circuit_id.clone());
            }
            self.streams.insert(event.id, info);
        }
        let streams = &self.streams;
        self.unknown_purpose_streams
            .retain(|id| streams.contains_key(id));
        if self
            .exit_circuit
            .as_ref()
            .is_some_and(|id| !self.circuits.contains_key(id))
        {
            self.exit_circuit = None;
        }
        Changes {
            circuits: true,
            streams: true,
            ..Changes::default()
        }
    }

    /// `CheckDirFetches`: tracks failed directory fetches through bridges/relays.
    ///
    /// Call it for the stream in [`Changes::new_dir_fetch`] (Delphi does so only when
    /// bridges are used and unsuitable ones excluded). `counter` is the initial failure count.
    pub fn check_dir_fetch(
        &mut self,
        stream_id: &str,
        counter: u32,
        policy: &dyn DirFetchPolicy,
    ) -> DirFetchOutcome {
        let Some(stream) = self.streams.get(stream_id) else {
            return DirFetchOutcome::NotApplicable;
        };
        if stream.purpose != StreamPurpose::DirFetch
            || self.unknown_purpose_streams.contains(stream_id)
        {
            return DirFetchOutcome::NotApplicable;
        }
        let Some(target) = parse_exit_target(&stream.target) else {
            return DirFetchOutcome::NotApplicable;
        };
        let key = format!("{}|{}", target.host, target.port);
        let Some(fetch) = self.dir_fetches.get_mut(&key) else {
            self.dir_fetches.insert(
                key,
                FetchInfo {
                    ip: target.host,
                    port: target.port,
                    fails: counter,
                },
            );
            return DirFetchOutcome::Recorded;
        };
        if policy.is_transport_bridge(&target.hash, &key) {
            self.failed_bridges = self.failed_bridges.saturating_add(1);
            return DirFetchOutcome::TransportBridgeDead {
                host: target.host,
                port: target.port,
            };
        }
        fetch.fails = fetch.fails.saturating_add(1);
        if fetch.fails > policy.max_fails() {
            let reserved = policy.is_reserved(&fetch.ip);
            let (host, port) = (fetch.ip.clone(), fetch.port);
            self.dir_fetches.remove(&key);
            self.failed_bridges = self.failed_bridges.saturating_add(1);
            DirFetchOutcome::Exhausted {
                host,
                port,
                reserved,
            }
        } else {
            DirFetchOutcome::Counted(fetch.fails)
        }
    }

    /// Pure selection for `CloseStreams`: ids of the circuit's streams matching `selection`,
    /// sorted. An empty `Targets`/`Ids` set selects nothing (Delphi exits early).
    pub fn select_streams(&self, circuit_id: &str, selection: &StreamSelection) -> Vec<StreamId> {
        if circuit_id.is_empty() {
            return Vec::new();
        }
        let mut ids: Vec<StreamId> = self
            .streams
            .iter()
            .filter(|(id, s)| {
                s.circuit_id == circuit_id
                    && match selection {
                        StreamSelection::All => true,
                        StreamSelection::Targets(t) => t.contains(&s.target),
                        StreamSelection::Ids(i) => i.contains(*id),
                    }
            })
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Removes the selected streams from the state and returns their ids so the caller can
    /// send `CLOSESTREAM <id> 1` for each. The circuit's stream counter never underflows.
    pub fn close_streams(
        &mut self,
        circuit_id: &str,
        selection: &StreamSelection,
    ) -> Vec<StreamId> {
        let ids = self.select_streams(circuit_id, selection);
        for id in &ids {
            self.remove_stream(id);
        }
        ids
    }
}

/// Turns `GETINFO circuit-status`/`stream-status` lines into events by prefixing the kind.
fn snapshot_events<'a>(text: &'a str, kind: &'a str) -> impl Iterator<Item = TorEvent> + 'a {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(move |line| {
            let reply = Reply {
                code: 650,
                lines: vec![ReplyLine {
                    text: format!("{kind} {line}"),
                    data: None,
                }],
            };
            parse_event(&reply).ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::codec::{CodecError, Reply, ReplyLine};
    use crate::control::events::parse_event;

    const A: &str = "9695DFC35FFEB861329B9F1AB04C46397020CE31";
    const M: &str = "BC0E2A1AE0AA4A6B1DE6CC3F1D3A2C4FA5B6C7D8";
    const X: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

    fn feed(state: &mut CircuitState, text: &str) -> Result<Changes, CodecError> {
        let reply = Reply {
            code: 650,
            lines: vec![ReplyLine {
                text: text.to_owned(),
                data: None,
            }],
        };
        Ok(state.apply(&parse_event(&reply)?))
    }

    fn built(
        state: &mut CircuitState,
        id: &str,
        purpose: &str,
        flags: &str,
    ) -> Result<(), CodecError> {
        feed(
            state,
            &format!(
                "CIRC {id} BUILT ${A}~guard,${M}~mid,${X}~exit BUILD_FLAGS={flags} PURPOSE={purpose} TIME_CREATED=2024-05-01T12:00:00.000000"
            ),
        )?;
        Ok(())
    }

    #[test]
    fn built_closed_lifecycle_and_flags() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "1", "GENERAL", "NEED_CAPACITY")?;
        built(&mut s, "2", "GENERAL", "IS_INTERNAL")?;
        built(&mut s, "3", "HS_CLIENT_REND", "IS_INTERNAL")?;
        built(&mut s, "4", "FUTURE_PURPOSE", "NEED_UPTIME")?;
        built(&mut s, "5", "GENERAL", "ONEHOP_TUNNEL")?;
        assert_eq!(s.circuits["1"].flags, CircuitFlags::EXIT);
        assert_eq!(s.circuits["2"].flags, CircuitFlags::INTERNAL);
        assert_eq!(
            s.circuits["3"].flags,
            CircuitFlags::HIDDEN_SERVICE | CircuitFlags::CLIENT | CircuitFlags::REND
        );
        assert_eq!(s.circuits["4"].flags, CircuitFlags::OTHER);
        assert_eq!(s.circuits["4"].purpose, CircuitPurpose::Unknown);
        assert_eq!(s.circuits["5"].flags, CircuitFlags::DIR_REQUEST);
        assert_eq!(s.circuits["1"].nodes, vec![A, M, X]);
        // LAUNCHED/EXTENDED/FAILED do not create entries.
        feed(
            &mut s,
            "CIRC 9 LAUNCHED BUILD_FLAGS=NEED_CAPACITY PURPOSE=GENERAL",
        )?;
        assert!(!s.circuits.contains_key("9"));
        s.exit_circuit = Some("1".into());
        let changes = feed(&mut s, "CIRC 1 CLOSED REASON=FINISHED")?;
        assert!(changes.circuits && changes.exit_circuit_closed);
        assert_eq!(s.exit_circuit, None);
        assert!(!s.circuits.contains_key("1"));
        // Idempotent.
        let changes = feed(&mut s, "CIRC 1 CLOSED REASON=FINISHED")?;
        assert!(!changes.circuits);
        Ok(())
    }

    #[test]
    fn stream_counters_are_idempotent_and_saturating() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "7", "GENERAL", "NEED_CAPACITY")?;
        let changes = feed(
            &mut s,
            "STREAM 10 NEW 0 example.com:443 SOURCE_ADDR=127.0.0.1:5000 PURPOSE=USER CLIENT_PROTOCOL=SOCKS5",
        )?;
        assert!(changes.streams);
        feed(&mut s, "STREAM 10 REMAP 0 93.184.216.34:443 SOURCE=EXIT")?;
        assert_eq!(s.streams["10"].dest_addr, "93.184.216.34:443");
        let changes = feed(&mut s, "STREAM 10 SENTCONNECT 7 example.com:443")?;
        let exit = changes
            .user_stream_exit
            .ok_or(CodecError::Malformed("no exit"))?;
        assert_eq!(
            (exit.circuit_id.as_str(), exit.exit_fingerprint.as_deref()),
            ("7", Some(X))
        );
        assert_eq!(exit.protocol, ClientProtocol::Socks5);
        feed(&mut s, "STREAM 10 SENTCONNECT 7 example.com:443")?;
        assert_eq!(s.circuits["7"].streams, 1);
        feed(
            &mut s,
            "STREAM 10 DETACHED 7 example.com:443 REASON=TIMEOUT",
        )?;
        feed(
            &mut s,
            "STREAM 10 DETACHED 7 example.com:443 REASON=TIMEOUT",
        )?;
        assert_eq!(s.circuits["7"].streams, 0);
        feed(&mut s, "STREAM 10 SENTCONNECT 7 example.com:443")?;
        feed(&mut s, "STREAM 10 CLOSED 7 example.com:443 REASON=END")?;
        feed(&mut s, "STREAM 10 CLOSED 7 example.com:443 REASON=END")?;
        assert_eq!(s.circuits["7"].streams, 0);
        assert!(s.streams.is_empty());
        Ok(())
    }

    #[test]
    fn already_selected_exit_and_internal_circuits_do_not_report() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "7", "GENERAL", "NEED_CAPACITY")?;
        built(&mut s, "8", "GENERAL", "IS_INTERNAL")?;
        s.exit_circuit = Some("7".into());
        feed(&mut s, "STREAM 1 NEW 0 a.com:80 PURPOSE=USER")?;
        assert_eq!(
            feed(&mut s, "STREAM 1 SENTCONNECT 7 a.com:80")?.user_stream_exit,
            None
        );
        feed(&mut s, "STREAM 2 NEW 0 b.com:80 PURPOSE=USER")?;
        assert_eq!(
            feed(&mut s, "STREAM 2 SENTCONNECT 8 b.com:80")?.user_stream_exit,
            None
        );
        feed(&mut s, "STREAM 3 NEW 0 c.com:80 PURPOSE=SHINY")?;
        s.exit_circuit = None;
        built(&mut s, "9", "GENERAL", "NEED_CAPACITY")?;
        assert_eq!(
            feed(&mut s, "STREAM 3 SENTCONNECT 9 c.com:80")?.user_stream_exit,
            None
        );
        Ok(())
    }

    #[test]
    fn orphan_close_reports_target() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        feed(
            &mut s,
            "STREAM 4 NEW 0 check.torproject.org:443 PURPOSE=USER",
        )?;
        let changes = feed(
            &mut s,
            "STREAM 4 CLOSED 0 check.torproject.org:443 REASON=MISC",
        )?;
        assert_eq!(
            changes.orphan_closed_target.as_deref(),
            Some("check.torproject.org:443")
        );
        assert!(s.streams.is_empty());
        Ok(())
    }

    #[test]
    fn traffic_counters_saturate() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "1", "GENERAL", "NEED_CAPACITY")?;
        feed(&mut s, "STREAM 2 NEW 1 a.com:80 PURPOSE=USER")?;
        feed(&mut s, "CIRC_BW ID=1 READ=100 WRITTEN=50")?;
        feed(&mut s, &format!("CIRC_BW ID=1 READ={} WRITTEN=1", u64::MAX))?;
        feed(&mut s, "CIRC_BW ID=99 READ=1 WRITTEN=1")?;
        feed(&mut s, "STREAM_BW 2 7 9")?;
        assert_eq!(
            (s.circuits["1"].bytes_read, s.circuits["1"].bytes_written),
            (u64::MAX, 51)
        );
        assert_eq!(
            (s.streams["2"].bytes_read, s.streams["2"].bytes_written),
            (9, 7)
        );
        Ok(())
    }

    fn conflux_pair(s: &mut CircuitState) -> Result<(), CodecError> {
        built(s, "20", "CONFLUX_UNLINKED", "NEED_CAPACITY")?;
        built(s, "21", "CONFLUX_UNLINKED", "NEED_CAPACITY")?;
        for id in ["20", "21"] {
            feed(
                s,
                &format!(
                    "CIRC_MINOR {id} PURPOSE_CHANGED ${A}~guard,${M}~mid,${X}~exit BUILD_FLAGS=NEED_CAPACITY PURPOSE=CONFLUX_LINKED OLD_PURPOSE=CONFLUX_UNLINKED"
                ),
            )?;
        }
        Ok(())
    }

    #[test]
    fn conflux_link_is_symmetric_and_idempotent() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        conflux_pair(&mut s)?;
        assert_eq!(s.conflux_links.get("20").map(String::as_str), Some("21"));
        assert_eq!(s.conflux_links.get("21").map(String::as_str), Some("20"));
        assert!(!s.conflux_links.contains_key(X));
        assert_eq!(s.circuits["20"].purpose, CircuitPurpose::ConfluxLinked);
        assert_eq!(
            s.circuits["20"].flags,
            CircuitFlags::CONFLUX_LINKED | CircuitFlags::EXIT
        );
        // Replay of the same minor event changes nothing.
        feed(
            &mut s,
            &format!("CIRC_MINOR 20 PURPOSE_CHANGED ${A},${M},${X} PURPOSE=CONFLUX_LINKED"),
        )?;
        assert_eq!(s.conflux_links.len(), 2);
        Ok(())
    }

    #[test]
    fn closing_linked_leg_moves_streams() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        conflux_pair(&mut s)?;
        feed(&mut s, "STREAM 1 NEW 0 a.com:80 PURPOSE=USER")?;
        feed(&mut s, "STREAM 2 NEW 0 b.com:80 PURPOSE=USER")?;
        feed(&mut s, "STREAM 1 SENTCONNECT 20 a.com:80")?;
        feed(&mut s, "STREAM 2 SENTCONNECT 20 b.com:80")?;
        feed(&mut s, "CIRC 20 CLOSED REASON=FINISHED")?;
        assert_eq!(s.streams["1"].circuit_id, "21");
        assert_eq!(s.streams["2"].circuit_id, "21");
        assert_eq!(s.circuits["21"].streams, 2);
        assert!(s.conflux_links.is_empty());
        // Streams close cleanly against the new leg.
        feed(&mut s, "STREAM 1 CLOSED 21 a.com:80 REASON=END")?;
        assert_eq!(s.circuits["21"].streams, 1);
        Ok(())
    }

    #[test]
    fn closing_pending_leg_drops_pending_key() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "30", "CONFLUX_UNLINKED", "NEED_CAPACITY")?;
        feed(
            &mut s,
            &format!("CIRC_MINOR 30 PURPOSE_CHANGED ${A},${M},${X} PURPOSE=CONFLUX_LINKED"),
        )?;
        assert_eq!(s.conflux_links.len(), 1);
        feed(&mut s, "CIRC 30 CLOSED")?;
        assert!(s.conflux_links.is_empty());
        Ok(())
    }

    #[test]
    fn purpose_change_to_unknown_is_other_not_general() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "1", "GENERAL", "NEED_CAPACITY")?;
        feed(
            &mut s,
            "CIRC_MINOR 1 PURPOSE_CHANGED PURPOSE=BRAND_NEW OLD_PURPOSE=GENERAL",
        )?;
        assert_eq!(s.circuits["1"].flags, CircuitFlags::OTHER);
        assert_eq!(s.circuits["1"].purpose, CircuitPurpose::Unknown);
        feed(
            &mut s,
            "CIRC_MINOR 1 PURPOSE_CHANGED PURPOSE=GENERAL OLD_PURPOSE=BRAND_NEW",
        )?;
        assert_eq!(s.circuits["1"].flags, CircuitFlags::EXIT);
        assert_eq!(s.circuits["1"].purpose, CircuitPurpose::General);
        Ok(())
    }

    #[test]
    fn close_streams_selection() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "1", "GENERAL", "NEED_CAPACITY")?;
        for (id, target) in [("1", "a.com:80"), ("2", "a.com:80"), ("3", "b.com:80")] {
            feed(&mut s, &format!("STREAM {id} NEW 0 {target} PURPOSE=USER"))?;
            feed(&mut s, &format!("STREAM {id} SENTCONNECT 1 {target}"))?;
        }
        assert_eq!(s.circuits["1"].streams, 3);
        let none = StreamSelection::Targets(HashSet::new());
        assert!(s.close_streams("1", &none).is_empty());
        let by_target = StreamSelection::Targets(["a.com:80".to_owned()].into());
        assert_eq!(s.select_streams("1", &by_target), vec!["1", "2"]);
        assert!(s.select_streams("", &StreamSelection::All).is_empty());
        assert_eq!(s.close_streams("1", &by_target), vec!["1", "2"]);
        assert_eq!(s.circuits["1"].streams, 1);
        assert_eq!(
            s.close_streams("1", &StreamSelection::Ids(["3".to_owned()].into())),
            vec!["3"]
        );
        assert_eq!(s.circuits["1"].streams, 0);
        assert!(s.close_streams("1", &StreamSelection::All).is_empty());
        Ok(())
    }

    struct Policy {
        transport: bool,
        reserved: bool,
    }

    impl DirFetchPolicy for Policy {
        fn max_fails(&self) -> u32 {
            2
        }
        fn is_transport_bridge(&self, _: &str, _: &str) -> bool {
            self.transport
        }
        fn is_reserved(&self, _: &str) -> bool {
            self.reserved
        }
    }

    #[test]
    fn exit_target_parsing() {
        let t = parse_exit_target(&format!("203.0.113.9.${X}.exit:9001"));
        assert_eq!(
            t,
            Some(ExitTarget {
                hash: X.into(),
                host: "203.0.113.9".into(),
                port: 9001
            })
        );
        assert_eq!(
            parse_exit_target(&format!("203.0.113.9.{}.exit:80", X.to_lowercase())).map(|t| t.hash),
            Some(X.into())
        );
        assert_eq!(parse_exit_target("example.com:443"), None);
        assert_eq!(parse_exit_target("short.exit:443"), None);
        assert_eq!(parse_exit_target(&format!("h.${X}.exit:notaport")), None);
    }

    #[test]
    fn dir_fetch_failures_accumulate_then_exhaust() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        let policy = Policy {
            transport: false,
            reserved: true,
        };
        let mut outcomes = Vec::new();
        for id in 1..=4 {
            let changes = feed(
                &mut s,
                &format!("STREAM {id} NEW 0 203.0.113.9.${X}.exit:9001 PURPOSE=DIR_FETCH"),
            )?;
            let sid = changes
                .new_dir_fetch
                .ok_or(CodecError::Malformed("no dir fetch"))?;
            outcomes.push(s.check_dir_fetch(&sid, 0, &policy));
        }
        assert_eq!(outcomes[0], DirFetchOutcome::Recorded);
        assert_eq!(outcomes[1], DirFetchOutcome::Counted(1));
        assert_eq!(outcomes[2], DirFetchOutcome::Counted(2));
        assert_eq!(
            outcomes[3],
            DirFetchOutcome::Exhausted {
                host: "203.0.113.9".into(),
                port: 9001,
                reserved: true
            }
        );
        assert_eq!(s.failed_bridges, 1);
        assert!(s.dir_fetches.is_empty());
        Ok(())
    }

    #[test]
    fn dir_fetch_transport_bridge_dies_immediately() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        let policy = Policy {
            transport: true,
            reserved: false,
        };
        let mut last = DirFetchOutcome::NotApplicable;
        for id in 1..=2 {
            let changes = feed(
                &mut s,
                &format!("STREAM {id} NEW 0 203.0.113.9.${X}.exit:9001 PURPOSE=DIR_FETCH"),
            )?;
            let sid = changes
                .new_dir_fetch
                .ok_or(CodecError::Malformed("no dir fetch"))?;
            last = s.check_dir_fetch(&sid, 0, &policy);
        }
        assert_eq!(
            last,
            DirFetchOutcome::TransportBridgeDead {
                host: "203.0.113.9".into(),
                port: 9001
            }
        );
        Ok(())
    }

    #[test]
    fn snapshot_resync_replaces_state_and_keeps_metadata() -> Result<(), CodecError> {
        let mut s = CircuitState::new();
        built(&mut s, "1", "GENERAL", "NEED_CAPACITY")?;
        built(&mut s, "2", "GENERAL", "NEED_CAPACITY")?;
        feed(
            &mut s,
            "STREAM 5 NEW 0 a.com:80 PURPOSE=USER CLIENT_PROTOCOL=SOCKS5",
        )?;
        feed(&mut s, "STREAM 5 SENTCONNECT 1 a.com:80")?;
        feed(&mut s, "STREAM_BW 5 10 20")?;
        feed(&mut s, "CIRC_BW ID=1 READ=7 WRITTEN=8")?;
        s.exit_circuit = Some("2".into());
        let snapshot = ControlSnapshot {
            circuit_status: format!(
                "1 BUILT ${A}~guard,${X}~exit BUILD_FLAGS=NEED_CAPACITY PURPOSE=GENERAL TIME_CREATED=2024-05-01T12:00:00.000000\r\n\
                 3 BUILT ${A},${M},${X} BUILD_FLAGS=IS_INTERNAL PURPOSE=NEW_FANGLED\r\n\
                 4 EXTENDED ${A}\r\n"
            ),
            stream_status: "5 SUCCEEDED 1 a.com:80\r\n6 NEW 0 b.com:80\r\n7 CLOSED 1 c.com:80\r\n"
                .into(),
        };
        let changes = s.replace_snapshot(&snapshot);
        assert!(changes.circuits && changes.streams);
        assert_eq!(s.circuits.len(), 2);
        assert_eq!(s.circuits["1"].streams, 1);
        assert_eq!(s.circuits["1"].bytes_read, 7);
        assert_eq!(s.circuits["3"].purpose, CircuitPurpose::Unknown);
        assert_eq!(s.circuits["3"].flags, CircuitFlags::OTHER);
        assert_eq!(s.exit_circuit, None);
        assert_eq!(s.streams.len(), 2);
        assert_eq!(
            (s.streams["5"].bytes_read, s.streams["5"].bytes_written),
            (20, 10)
        );
        assert_eq!(s.streams["5"].protocol, ClientProtocol::Socks5);
        // Counters stay consistent after later events.
        feed(&mut s, "STREAM 5 CLOSED 1 a.com:80 REASON=END")?;
        assert_eq!(s.circuits["1"].streams, 0);
        Ok(())
    }
}
