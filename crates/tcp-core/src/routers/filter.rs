//! `ShowRouters`/`ShowFilter`, `SetRoutersFilter`, filter persistence and `SetNodes`.

use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CountrySelection {
    #[default]
    All,
    Filter,
    Country(CountryId),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TypeConditions {
    /// Every enabled condition is ANDed, including Exit + Guard.
    pub flags: F,
    pub other: bool,
    pub recommended: bool,
    pub alive: bool,
    /// Negates each enabled predicate, not the final conjunction.
    pub reverse: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RelayFilter {
    pub types: TypeConditions,
    pub country: CountrySelection,
    /// Same units as RouterInfo::bandwidth (KiB/s); Delphi's MiB/s UI multiplies by 1024.
    pub min_bandwidth: u32,
    pub query: Option<UserQuery>,
    pub node_type: Option<NodeType>,
    pub selected_bridges_only: bool,
    pub selected_bridges: HashSet<RouterId>,
    pub fallback_dirs_only: bool,
    pub fallback_sockets: HashSet<(Ipv4Addr, u16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum QueryType {
    Hash = 0,
    Nickname = 1,
    Ipv4 = 2,
    Ipv6 = 3,
    Ipv4Port = 4,
    Ipv6Port = 5,
    Version = 6,
    Ping = 7,
    Transport = 8,
}

impl QueryType {
    pub fn from_id(id: u8) -> Option<Self> {
        Some(match id {
            0 => Self::Hash,
            1 => Self::Nickname,
            2 => Self::Ipv4,
            3 => Self::Ipv6,
            4 => Self::Ipv4Port,
            5 => Self::Ipv6Port,
            6 => Self::Version,
            7 => Self::Ping,
            8 => Self::Transport,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct UserQuery {
    pub kind: QueryType,
    text: String,
    matcher: Option<TextMatcher>,
    ports: HashSet<u16>,
    ping: Option<Ping>,
    transports: Option<BTreeSet<String>>,
}

impl UserQuery {
    pub fn parse(kind: QueryType, text: &str) -> Result<Option<Self>, RouterError> {
        let text = text.trim().replace(';', "");
        if text.is_empty() {
            return Ok(None);
        }
        let mut query = Self {
            kind,
            text: text.clone(),
            matcher: None,
            ports: HashSet::new(),
            ping: None,
            transports: None,
        };
        let invalid = || RouterError::InvalidQuery(text.clone());
        match kind {
            QueryType::Ipv4Port | QueryType::Ipv6Port => {
                for part in text.split([',', ' ']).filter(|p| !p.is_empty()) {
                    if let Some((start, end)) = part.split_once('-') {
                        let start: u16 = start.parse().map_err(|_| invalid())?;
                        let end: u16 = end.parse().map_err(|_| invalid())?;
                        if start == 0 || start > end {
                            return Err(invalid());
                        }
                        query.ports.extend(start..=end);
                    } else {
                        let port: u16 = part.parse().map_err(|_| invalid())?;
                        if port == 0 {
                            return Err(invalid());
                        }
                        query.ports.insert(port);
                    }
                }
                if query.ports.is_empty() {
                    return Err(invalid());
                }
            }
            QueryType::Ping => {
                query.ping = Some(match text.as_str() {
                    "-" => Ping::None,
                    "∞" => Ping::Dead,
                    "-1" => Ping::Ms(0),
                    _ => Ping::Ms(text.parse().map_err(|_| invalid())?),
                })
            }
            _ => {
                let pattern = if kind == QueryType::Ipv6 {
                    text.trim_matches(['[', ']'])
                } else {
                    &text
                };
                query.matcher = Some(TextMatcher::parse(pattern)?);
            }
        }
        Ok(Some(query))
    }

    /// Validate transport searches against the caller's registered transports,
    /// as Delphi does before iterating relays.
    pub fn with_transports(mut self, registered: &BTreeSet<String>) -> Result<Self, RouterError> {
        if self.kind == QueryType::Transport && self.text != "-" {
            let matches: BTreeSet<_> = registered
                .iter()
                .filter(|name| self.matcher.as_ref().is_some_and(|m| m.matches(name)))
                .cloned()
                .collect();
            if matches.is_empty() {
                return Err(RouterError::InvalidQuery(self.text));
            }
            self.transports = Some(matches);
        }
        Ok(self)
    }
}

impl RouterDb {
    pub fn filtered<'a>(&'a self, filter: &RelayFilter) -> Vec<(&'a RouterId, &'a RouterInfo)> {
        let mut routers: Vec<_> = self
            .routers
            .iter()
            .filter(|(id, router)| self.matches_filter(id, router, filter))
            .collect();
        routers.sort_unstable_by(|a, b| a.0.cmp(b.0));
        routers
    }

    pub fn matches_filter(&self, id: &str, router: &RouterInfo, filter: &RelayFilter) -> bool {
        let cc = self.router_country(router);
        if router.bandwidth < filter.min_bandwidth
            || !match filter.country {
                CountrySelection::All => true,
                CountrySelection::Filter => {
                    self.country_filter.get(&cc).is_some_and(|t| !t.is_empty())
                }
                CountrySelection::Country(country) => country == cc,
            }
        {
            return false;
        }
        let cond = filter.types;
        let test = |enabled: bool, value: bool| !enabled || (value != cond.reverse);
        for flag in cond.flags.iter() {
            if !test(true, router.flags.contains(flag)) {
                return false;
            }
        }
        if !test(
            cond.other,
            !router
                .flags
                .intersects(F::EXIT | F::GUARD | F::BRIDGE | F::AUTHORITY),
        ) || !test(
            cond.recommended,
            self.recommended_versions.contains(&router.version),
        ) || !test(cond.alive, router.params.contains(P::ALIVE))
        {
            return false;
        }
        if filter
            .node_type
            .is_some_and(|kind| !self.router_in_nodes_list(id, router, kind, false))
        {
            return false;
        }
        if filter.selected_bridges_only && !filter.selected_bridges.contains(id) {
            return false;
        }
        if filter.fallback_dirs_only
            && !router
                .ipv4
                .is_some_and(|ip| filter.fallback_sockets.contains(&(ip, router.ipv4_port)))
        {
            return false;
        }
        filter
            .query
            .as_ref()
            .is_none_or(|query| self.matches_query(id, router, query))
    }

    fn matches_query(&self, id: &str, router: &RouterInfo, query: &UserQuery) -> bool {
        let matches = |value: &str| query.matcher.as_ref().is_some_and(|m| m.matches(value));
        match query.kind {
            QueryType::Hash => matches(id),
            QueryType::Nickname => matches(&router.name),
            QueryType::Ipv4 => matches(&router.ipv4.map(|ip| ip.to_string()).unwrap_or_default()),
            QueryType::Ipv6 if query.text == "-" => router.ipv6.is_none(),
            QueryType::Ipv6 => matches(&router.ipv6.map(|ip| ip.to_string()).unwrap_or_default()),
            QueryType::Ipv4Port => query.ports.contains(&router.ipv4_port),
            QueryType::Ipv6Port => query.ports.contains(&router.ipv6_port),
            QueryType::Version => matches(&router.version),
            QueryType::Ping => {
                let Some(cached) = router
                    .ipv4
                    .and_then(|ip| self.network_cache.get(&ip.into()))
                else {
                    return false;
                };
                match (query.ping, cached.ping) {
                    (Some(Ping::None), Ping::None) | (Some(Ping::Dead), Ping::Dead) => true,
                    (Some(Ping::Ms(max)), Ping::Ms(ms)) => ms > 0 && ms <= max,
                    _ => false,
                }
            }
            QueryType::Transport => self.bridges.get(id).is_some_and(|bridge| {
                if query.text == "-" {
                    bridge.transport.is_empty()
                } else {
                    query
                        .transports
                        .as_ref()
                        .map(|names| names.contains(&bridge.transport))
                        .unwrap_or_else(|| {
                            !bridge.transport.is_empty() && matches(&bridge.transport)
                        })
                }
            }),
        }
    }

    pub fn filter_countries(
        &self,
        totals: &BTreeMap<CountryId, CountryTotals>,
        options: &CountryFilterOptions,
        name: impl Fn(CountryId) -> String,
    ) -> Result<Vec<CountryId>, RouterError> {
        let queries: Vec<_> = options
            .query
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .map(|s| {
                let s = s.trim_matches(['{', '}']);
                Ok((s.to_ascii_lowercase(), TextMatcher::parse(s)?))
            })
            .collect::<Result<_, RouterError>>()?;
        let has_selection = self.country_filter.values().any(|t| !t.is_empty())
            || self
                .nodes
                .iter()
                .any(|(e, t)| matches!(e, NodeEntry::Country(_)) && t.contains(NodeTypes::EXCLUDE));
        let hide = options.hide_unused && (options.already_started || has_selection);
        Ok((0..MAX_COUNTRIES as u8)
            .filter(|cc| {
                let used = totals.get(cc).is_some_and(|t| t.relays > 0)
                    || self.country_filter.get(cc).is_some_and(|t| !t.is_empty())
                    || self
                        .nodes
                        .get(&NodeEntry::Country(*cc))
                        .is_some_and(|t| t.contains(NodeTypes::EXCLUDE));
                if !queries.is_empty() {
                    queries.iter().any(|(prefix, query)| {
                        country_code(*cc).starts_with(prefix) || query.matches(&name(*cc))
                    })
                } else {
                    !hide || used
                }
            })
            .collect())
    }
}

#[derive(Debug, Clone, Default)]
pub struct CountryFilterOptions {
    pub hide_unused: bool,
    pub already_started: bool,
    pub query: String,
}

/// The nine semicolon-separated DEFAULT_ROUTERS_FILTER_DATA fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutersFilterState {
    pub current_types: i32,
    pub previous_types: i32,
    pub node_types: i32,
    pub country: i32,
    pub weight_mib: u32,
    pub current_custom: i32,
    pub previous_custom: i32,
    pub query_type: QueryType,
    pub query_text: String,
}

impl Default for RoutersFilterState {
    fn default() -> Self {
        Self {
            current_types: 15,
            previous_types: -1,
            node_types: 739,
            country: -1,
            weight_mib: 10,
            current_custom: 0,
            previous_custom: 0,
            query_type: QueryType::Hash,
            query_text: String::new(),
        }
    }
}

impl RoutersFilterState {
    pub fn parse(value: &str) -> Self {
        let mut state = Self::default();
        let fields: Vec<_> = value.split(';').collect();
        let int = |index: usize, default: i32| {
            fields
                .get(index)
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        state.current_types = int(0, 15);
        state.previous_types = int(1, -1);
        state.node_types = int(2, 739);
        state.country = int(3, -1);
        state.weight_mib = int(4, 10).max(0) as u32;
        let custom = |v| {
            if (0..=7).contains(&v) || (25..=30).contains(&v) {
                v
            } else {
                0
            }
        };
        state.current_custom = custom(int(5, 0));
        state.previous_custom = custom(int(6, 0));
        if let Some(kind) = u8::try_from(int(7, 0)).ok().and_then(QueryType::from_id) {
            state.query_type = kind;
            state.query_text = fields.get(8).copied().unwrap_or_default().to_owned();
        }
        state
    }

    pub fn encode(&self) -> String {
        let text = if matches!(self.query_type, QueryType::Ipv4Port | QueryType::Ipv6Port) {
            self.query_text.trim().replace(';', ",")
        } else {
            self.query_text
                .trim()
                .split(';')
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        format!(
            "{};{};{};{};{};{};{};{};{}",
            self.current_types,
            self.previous_types,
            self.node_types,
            self.country,
            self.weight_mib,
            self.current_custom,
            self.previous_custom,
            self.query_type as u8,
            text
        )
    }

    /// Port the type-selector mutual exclusions and optional temporary disabling
    /// of country/weight/query filters for authorities and bridges.
    pub fn set_type(&mut self, mask: i32, checked: bool, disable_on_authority_or_bridge: bool) {
        if checked {
            self.node_types |= mask;
        } else {
            self.node_types &= !mask;
        }
        if checked {
            match mask {
                1 | 2 => self.node_types &= !(4 | 8 | 16 | 8192),
                4 | 8 | 16 | 8192 => {
                    self.node_types = (self.node_types & !(1 | 2 | 4 | 8 | 16 | 8192)) | mask
                }
                _ => {}
            }
        }
        if disable_on_authority_or_bridge {
            if checked && matches!(mask, 4 | 16) {
                if self.previous_types == -1 {
                    self.previous_types = self.current_types;
                }
                if self.country != -1 {
                    self.current_types &= !2;
                }
                if self.weight_mib > 0 {
                    self.current_types &= !4;
                }
                if !self.query_text.trim().is_empty() {
                    self.current_types &= !8;
                }
            } else if (matches!(mask, 1 | 2 | 8 | 8192) || (!checked && matches!(mask, 4 | 16)))
                && self.previous_types != -1
            {
                self.current_types = self.previous_types;
                self.previous_types = -1;
            }
        }
    }

    pub fn to_filter(&self) -> Result<RelayFilter, RouterError> {
        let mut filter = RelayFilter::default();
        let enabled = match self.current_custom {
            1..=7 => 0,
            25..=29 => 3,
            30 => 8,
            _ => self.current_types,
        };
        if enabled & 1 != 0 {
            let mask = self.node_types;
            let special = mask & (4 | 16) != 0;
            let directory_guard = mask & (2 | 256) != 0;
            let mut flags = F::empty();
            for (bit, flag) in [
                (1, F::EXIT),
                (2, F::GUARD),
                (4, F::AUTHORITY),
                (16, F::BRIDGE),
                (32, F::FAST),
                (64, F::STABLE),
                (128, F::V2DIR),
                (256, F::HSDIR),
                (8192, F::RELAY),
            ] {
                let effective = match bit {
                    32 | 64 => !special && !directory_guard,
                    128 => !directory_guard,
                    256 => !special,
                    1 | 2 => mask & (4 | 8 | 16 | 8192) == 0,
                    _ => true,
                };
                if mask & bit != 0 && effective {
                    flags.insert(flag);
                }
            }
            filter.types = TypeConditions {
                flags,
                other: mask & 8 != 0,
                recommended: mask & 512 != 0,
                alive: mask & 2048 != 0,
                reverse: mask & 4096 != 0,
            };
        }
        if enabled & 2 != 0 {
            filter.country = match self.country {
                -2 => CountrySelection::Filter,
                0..=251 => CountrySelection::Country(self.country as u8),
                _ => CountrySelection::All,
            };
        }
        if enabled & 4 != 0 {
            filter.min_bandwidth = self.weight_mib.saturating_mul(1024);
        }
        if enabled & 8 != 0 {
            filter.query = UserQuery::parse(self.query_type, &self.query_text)?;
        }
        filter.node_type = match self.current_custom {
            1 => Some(NodeType::Entry),
            2 => Some(NodeType::Middle),
            3 => Some(NodeType::Exit),
            4 => Some(NodeType::Exclude),
            5 => Some(NodeType::Favorites),
            _ => None,
        };
        filter.selected_bridges_only = self.current_custom == 6;
        filter.fallback_dirs_only = self.current_custom == 7;
        Ok(filter)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub enum FilterMode {
    #[default]
    None,
    Countries,
    Favorites,
}

#[derive(Debug, Clone)]
pub struct TorNodeOptions {
    pub mode: FilterMode,
    pub use_bridges: bool,
    pub favorites_enabled: NodeTypes,
    pub excludes_enabled: bool,
    pub replace_disabled_with_countries: bool,
    /// 0: off, 1: layer 2, 2: layer 3, 3: both, 4: auto.
    pub vanguard_layers: u8,
    pub support_vanguards_lite: bool,
}

impl Default for TorNodeOptions {
    fn default() -> Self {
        Self {
            mode: FilterMode::None,
            use_bridges: false,
            favorites_enabled: ROLES,
            excludes_enabled: true,
            replace_disabled_with_countries: false,
            vanguard_layers: 0,
            support_vanguards_lite: false,
        }
    }
}

impl RouterDb {
    /// `None` means delete the torrc option; this module does not edit torrc.
    pub fn tor_node_options(&self, options: &TorNodeOptions) -> BTreeMap<String, Option<String>> {
        let mut values = BTreeMap::new();
        for (kind, key) in [
            (NodeType::Entry, "EntryNodes"),
            (NodeType::Middle, "MiddleNodes"),
            (NodeType::Exit, "ExitNodes"),
        ] {
            let countries = || {
                self.country_filter
                    .iter()
                    .filter(|(_, t)| t.contains(NodeTypes::from(kind)))
                    .map(|(cc, _)| format!("{{{}}}", country_code(*cc)))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let mut entries: Vec<_> = self
                .nodes
                .iter()
                .filter(|(_, t)| t.contains(NodeTypes::from(kind)))
                .map(|(e, _)| e.to_string())
                .collect();
            entries.sort();
            let favorites = entries.join(",");
            let value = if kind == NodeType::Entry && options.use_bridges {
                None
            } else {
                match options.mode {
                    FilterMode::None => None,
                    FilterMode::Countries => Some(countries()),
                    FilterMode::Favorites => Some(
                        if options.replace_disabled_with_countries
                            && (favorites.is_empty()
                                || !options.favorites_enabled.contains(NodeTypes::from(kind)))
                        {
                            countries()
                        } else {
                            favorites
                        },
                    ),
                }
            };
            values.insert(key.to_owned(), value);
        }
        let mut excludes: Vec<_> = self
            .nodes
            .iter()
            .filter(|(_, t)| t.contains(NodeTypes::EXCLUDE))
            .map(|(e, _)| e.to_string())
            .collect();
        excludes.sort();
        values.insert(
            "ExcludeNodes".into(),
            options.excludes_enabled.then(|| excludes.join(",")),
        );
        values.insert("ExcludeExitNodes".into(), None);
        let mut guards: Vec<_> = self
            .nodes
            .iter()
            .filter(|(e, t)| !matches!(e, NodeEntry::Country(_)) && t.contains(NodeTypes::ENTRY))
            .map(|(e, _)| e.to_string())
            .collect();
        guards.sort();
        for (key, enabled) in [
            ("HSLayer2Nodes", matches!(options.vanguard_layers, 1 | 3)),
            ("HSLayer3Nodes", matches!(options.vanguard_layers, 2 | 3)),
        ] {
            values.insert(key.into(), enabled.then(|| guards.join(",")));
        }
        values.insert(
            "VanguardsLiteEnabled".into(),
            (options.vanguard_layers == 0 && options.support_vanguards_lite).then(|| "0".into()),
        );
        values
    }
}

#[derive(Debug, Clone)]
enum Token {
    Star,
    Any,
    Literal(char),
    Class(bool, Vec<(char, char)>),
}

#[derive(Debug, Clone)]
struct TextMatcher {
    substring: Option<String>,
    tokens: Vec<Token>,
}

impl TextMatcher {
    fn parse(pattern: &str) -> Result<Self, RouterError> {
        let pattern = pattern.to_lowercase();
        if !pattern.contains(['*', '?', '[']) {
            return Ok(Self {
                substring: Some(pattern),
                tokens: Vec::new(),
            });
        }
        let mut tokens = Vec::new();
        let mut chars = pattern.chars().peekable();
        while let Some(ch) = chars.next() {
            tokens.push(match ch {
                '*' => Token::Star,
                '?' => Token::Any,
                '[' => {
                    let negate = chars.peek() == Some(&'!');
                    if negate {
                        chars.next();
                    }
                    let mut ranges = Vec::new();
                    let mut closed = false;
                    while let Some(ch) = chars.next() {
                        if ch == ']' {
                            closed = true;
                            break;
                        }
                        if chars.peek() == Some(&'-') {
                            chars.next();
                            let end = chars
                                .next()
                                .filter(|end| *end != ']' && *end >= ch)
                                .ok_or_else(|| RouterError::InvalidQuery(pattern.clone()))?;
                            ranges.push((ch, end));
                        } else {
                            ranges.push((ch, ch));
                        }
                    }
                    if !closed || ranges.is_empty() {
                        return Err(RouterError::InvalidQuery(pattern));
                    }
                    Token::Class(negate, ranges)
                }
                ch => Token::Literal(ch),
            });
        }
        Ok(Self {
            substring: None,
            tokens,
        })
    }

    fn matches(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        if let Some(substring) = &self.substring {
            return text.contains(substring);
        }
        let chars: Vec<_> = text.chars().collect();
        let mut previous = vec![false; chars.len() + 1];
        previous[0] = true;
        for token in &self.tokens {
            let mut next = vec![false; chars.len() + 1];
            if matches!(token, Token::Star) {
                next[0] = previous[0];
            }
            for (index, ch) in chars.iter().enumerate() {
                next[index + 1] = match token {
                    Token::Star => previous[index + 1] || next[index],
                    Token::Any => previous[index],
                    Token::Literal(literal) => previous[index] && literal == ch,
                    Token::Class(negate, ranges) => {
                        previous[index]
                            && (ranges.iter().any(|(start, end)| start <= ch && ch <= end)
                                != *negate)
                    }
                };
            }
            previous = next;
        }
        previous[chars.len()]
    }
}
