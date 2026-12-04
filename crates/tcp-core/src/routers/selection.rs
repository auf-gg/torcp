//! `RoutersAutoSelect`, `GetUniqueKey` and `GetSortCompareByPriority`.

use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SelectionPriority {
    #[default]
    Balanced,
    Weight,
    Ping,
    Random,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UniqueBy {
    None,
    Hash,
    Ipv4,
    Cidr24,
    #[default]
    Cidr16,
    Cidr8,
    Country,
}

#[derive(Debug, Clone)]
pub struct AutoSelectOptions {
    pub enabled: NodeTypes,
    pub entry_count: usize,
    pub middle_count: usize,
    pub exit_count: usize,
    pub fallback_dir_count: usize,
    pub priority: SelectionPriority,
    pub unique: UniqueBy,
    pub unique_by_node_type: bool,
    pub min_bandwidth: u32,
    pub max_ping: u16,
    pub ping_only: bool,
    pub stable_only: bool,
    pub filter_countries_only: bool,
    pub middle_without_directory: bool,
    pub conflux_enabled: bool,
    pub conflux_only: bool,
    pub fallback_no_limits: bool,
    pub reachable_ports: HashSet<u16>,
}

impl Default for AutoSelectOptions {
    fn default() -> Self {
        Self {
            enabled: ROLES | NodeTypes::FALLBACK_DIR,
            entry_count: 20,
            middle_count: 60,
            exit_count: 40,
            fallback_dir_count: 20,
            priority: SelectionPriority::Balanced,
            unique: UniqueBy::Cidr16,
            unique_by_node_type: false,
            min_bandwidth: 10 * 1024,
            max_ping: 200,
            ping_only: true,
            stable_only: false,
            filter_countries_only: true,
            middle_without_directory: true,
            conflux_enabled: false,
            conflux_only: false,
            fallback_no_limits: true,
            reachable_ports: HashSet::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoSelection {
    pub entry: Vec<RouterId>,
    pub middle: Vec<RouterId>,
    pub exit: Vec<RouterId>,
    /// Returned for the caller to format/apply, not inserted into node lists.
    pub fallback_dirs: Vec<RouterId>,
}

#[derive(Debug, Clone)]
struct Candidate {
    id: RouterId,
    ip: Option<Ipv4Addr>,
    country: CountryId,
    ping: u32,
    score: u64,
    conflux: bool,
}

impl RouterDb {
    /// Replaces only enabled roles; exclusions and disabled roles are retained.
    pub fn auto_select(&mut self, options: &AutoSelectOptions) -> AutoSelection {
        if self.routers.is_empty() || options.enabled.is_empty() {
            return AutoSelection::default();
        }
        let totals = self.country_totals(false);
        let has_ping = totals.values().any(|t| t.ping_count > 0);
        let has_alive = totals.values().any(|t| t.alive > 0);
        // Delphi reads an uninitialized local PriorityType in this fallback.
        // Use the requested priority instead, preserving its intended fallback.
        let priority = if !has_ping
            && matches!(
                options.priority,
                SelectionPriority::Balanced | SelectionPriority::Ping
            ) {
            SelectionPriority::Weight
        } else {
            options.priority
        };
        let mut lists: [Vec<Candidate>; 4] = std::array::from_fn(|_| Vec::new());
        let mut ping_seen = HashSet::new();
        let mut ping_sum = 0u64;
        let mut ping_count = 0u64;
        let mut weight_sum = 0u64;
        let mut weight_count = 0u64;
        let mut routers: Vec<_> = self.routers.iter().collect();
        routers.sort_unstable_by(|a, b| a.0.cmp(b.0));
        for (id, router) in routers {
            if !router.flags.contains(F::RELAY)
                || self.router_in_nodes_list(id, router, NodeType::Exclude, false)
                || (options.stable_only && !router.flags.contains(F::STABLE))
            {
                continue;
            }
            let country = self.router_country(router);
            let ping = if has_ping {
                match router
                    .ipv4
                    .and_then(|ip| self.network_cache.get(&ip.into()))
                    .map(|c| c.ping)
                {
                    Some(Ping::Ms(ms)) if ms > 0 => u32::from(ms),
                    Some(Ping::Dead) => i32::MAX as u32,
                    _ => u16::MAX as u32,
                }
            } else {
                u16::MAX as u32
            };
            if ping > u32::from(options.max_ping) && (ping < u16::MAX as u32 || options.ping_only) {
                continue;
            }
            // Delphi applies the country restriction only once ping data exists.
            let country_types = if options.filter_countries_only && has_ping {
                self.country_filter
                    .get(&country)
                    .copied()
                    .unwrap_or_default()
            } else {
                ROLES
            };
            let entry_alive = !has_alive || router.params.contains(P::ALIVE);
            let entry_port = options.reachable_ports.is_empty()
                || options.reachable_ports.contains(&router.ipv4_port);
            let eligible = [
                (
                    0,
                    NodeType::Entry,
                    router.flags.contains(F::GUARD) && entry_alive && entry_port,
                ),
                (3, NodeType::FallbackDir, entry_alive && entry_port),
                (
                    1,
                    NodeType::Exit,
                    router.flags.contains(F::EXIT)
                        && !router.flags.contains(F::BAD_EXIT)
                        && (!options.conflux_enabled
                            || !options.conflux_only
                            || router.params.contains(P::SUPPORT_CONFLUX)),
                ),
                (
                    2,
                    NodeType::Middle,
                    !options.middle_without_directory
                        || !router.flags.intersects(F::HSDIR | F::AUTHORITY),
                ),
            ];
            for (index, kind, eligible) in eligible {
                let no_limits = kind == NodeType::FallbackDir && options.fallback_no_limits;
                let country_kind = if kind == NodeType::FallbackDir {
                    NodeType::Entry
                } else {
                    kind
                };
                if !eligible
                    || !options.enabled.contains(NodeTypes::from(kind))
                    || (!no_limits
                        && (!country_types.contains(NodeTypes::from(country_kind))
                            || router.bandwidth < options.min_bandwidth))
                {
                    continue;
                }
                let score = match priority {
                    SelectionPriority::Balanced | SelectionPriority::Weight => {
                        u64::from(router.bandwidth)
                    }
                    SelectionPriority::Ping => u64::from(ping),
                    SelectionPriority::Random => u64::from(rand::random::<u16>()),
                };
                if priority == SelectionPriority::Balanced && !ping_seen.contains(id) {
                    if ping <= u32::from(options.max_ping) {
                        ping_seen.insert(id.clone());
                        ping_sum += u64::from(ping);
                        ping_count += 1;
                    }
                    if kind == NodeType::Exit && options.conflux_enabled {
                        weight_sum += u64::from(router.bandwidth);
                        weight_count += 1;
                    }
                }
                lists[index].push(Candidate {
                    id: id.clone(),
                    ip: router.ipv4,
                    country,
                    ping,
                    score,
                    conflux: router.params.contains(P::SUPPORT_CONFLUX),
                });
            }
        }
        let ping_average = if ping_count == 0 {
            0
        } else {
            (ping_sum as f64 / ping_count as f64).round_ties_even() as u32
        };
        if priority == SelectionPriority::Balanced && weight_count > 0 && options.conflux_enabled {
            let bonus = (weight_sum as f64 / weight_count as f64 * 0.25).round_ties_even() as u64;
            for candidate in &mut lists[1] {
                if candidate.conflux {
                    candidate.score += bonus;
                }
            }
        }
        let clear = options.enabled & ROLES;
        self.nodes.retain(|_, types| {
            types.remove(clear);
            !types.is_empty()
        });
        let mut unique: HashMap<String, NodeTypes> = HashMap::new();
        let mut result: [Vec<RouterId>; 4] = std::array::from_fn(|_| Vec::new());
        for (index, kind, max) in [
            (0, NodeType::Entry, options.entry_count),
            (1, NodeType::Exit, options.exit_count),
            (2, NodeType::Middle, options.middle_count),
            (3, NodeType::FallbackDir, options.fallback_dir_count),
        ] {
            lists[index].sort_unstable_by(|a, b| {
                let order = if priority == SelectionPriority::Ping {
                    a.score.cmp(&b.score)
                } else {
                    b.score.cmp(&a.score)
                };
                order.then_with(|| a.id.cmp(&b.id))
            });
            for candidate in &lists[index] {
                if result[index].len() >= max {
                    break;
                }
                if priority == SelectionPriority::Balanced
                    && !(1..=ping_average).contains(&candidate.ping)
                {
                    continue;
                }
                let key = unique_key(candidate, options.unique);
                let mask = NodeTypes::from(kind);
                if !key.is_empty() {
                    let previous = unique.entry(key).or_default();
                    if (options.unique_by_node_type && previous.contains(mask))
                        || (!options.unique_by_node_type && !previous.is_empty())
                    {
                        continue;
                    }
                    previous.insert(mask);
                }
                // As in Delphi, reserve uniqueness before checking existing entries.
                if self
                    .nodes
                    .get(&NodeEntry::Hash(candidate.id.clone()))
                    .is_some_and(|types| {
                        if options.unique_by_node_type {
                            types.contains(mask)
                        } else {
                            !types.is_empty()
                        }
                    })
                {
                    continue;
                }
                result[index].push(candidate.id.clone());
                if kind != NodeType::FallbackDir {
                    self.add_direct(NodeEntry::Hash(candidate.id.clone()), kind);
                }
            }
        }
        let [entry, exit, middle, fallback_dirs] = result;
        AutoSelection {
            entry,
            middle,
            exit,
            fallback_dirs,
        }
    }
}

fn unique_key(candidate: &Candidate, by: UniqueBy) -> String {
    match by {
        UniqueBy::None => String::new(),
        UniqueBy::Hash => candidate.id.clone(),
        UniqueBy::Ipv4 => candidate.ip.map(|ip| ip.to_string()).unwrap_or_default(),
        UniqueBy::Country => country_code(candidate.country).to_owned(),
        UniqueBy::Cidr24 | UniqueBy::Cidr16 | UniqueBy::Cidr8 => {
            let prefix = match by {
                UniqueBy::Cidr24 => 24,
                UniqueBy::Cidr16 => 16,
                _ => 8,
            };
            candidate
                .ip
                .and_then(|ip| Ipv4Net::new(ip, prefix).ok())
                .map(|net| net.trunc().to_string())
                .unwrap_or_default()
        }
    }
}
