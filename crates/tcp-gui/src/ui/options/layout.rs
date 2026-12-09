//! What the generated table cannot hold: the order of the fields in a single column
//! (Main.dfm places them in columns and rows), the sub-options Main.dfm indents, and when a
//! control is enabled (`Check*Controls` and the `*Click` handlers of Main.pas).

use tcp_core::settings::{
    AutoScanType, AutoSelPriority, AutoSelUniqueType, BridgesType, ProxyType, ServerMode, Settings, UseConflux,
};

use super::spec_types::Tab;

/// One field of a section: its settings path and how deep Main.dfm indents it.
pub struct Item {
    pub path: &'static str,
    pub indent: u8,
}

const fn item(path: &'static str) -> Item {
    Item { path, indent: 0 }
}

const fn sub(path: &'static str) -> Item {
    Item { path, indent: 1 }
}

const fn sub2(path: &'static str) -> Item {
    Item { path, indent: 2 }
}

/// A group box (or a caption label heading a block of a flat tab).
pub struct Section {
    /// String ID of the caption; empty for a block without one.
    pub title_id: &'static str,
    pub items: &'static [Item],
}

const GENERAL: &[Section] = &[
    Section {
        title_id: "410",
        items: &[
            item("main.max_circuit_dirtiness"),
            item("main.socks_timeout"),
            item("main.new_circuit_period"),
            item("main.circuit_build_timeout"),
            item("main.max_client_circuits_pending"),
            item("main.learn_circuit_build_timeout"),
            item("main.enforce_distinct_subnets"),
            item("main.strict_nodes"),
            item("main.avoid_disk_writes"),
            item("main.use_network_cache"),
            item("main.connection_padding"),
            item("main.circuit_padding"),
            item("main.use_conflux"),
            item("main.conflux_priority"),
        ],
    },
    Section {
        title_id: "411",
        items: &[
            item("main.connect_on_startup"),
            item("main.restart_on_control_fail"),
            item("main.show_balloon_hint"),
            sub("main.show_balloon_only_when_hide"),
            item("main.no_desktop_borders"),
            sub("main.no_desktop_borders_only_enlarged"),
            item("main.remember_enlarged_position"),
            item("main.hide_ipv6_addreses"),
            item("main.clear_previous_search_query"),
            item("main.minimize_to_tray"),
            item("main.minimize_on_event"),
            item("main.tray_icon_type"),
        ],
    },
    Section { title_id: "412", items: &[item("main.auth_method"), item("main.control_port")] },
];

const NETWORK: &[Section] = &[
    Section {
        title_id: "",
        items: &[item("network.use_reachable_addresses"), sub("network.reachable_addresses")],
    },
    Section {
        title_id: "149",
        items: &[
            item("network.use_socks"),
            sub("network.socks_host"),
            sub("network.socks_port"),
            item("network.use_http_tunnel"),
            sub("network.http_tunnel_host"),
            sub("network.http_tunnel_port"),
            item("network.use_exit_chain"),
            sub("network.exit_chain_host"),
            sub("network.exit_chain_port"),
        ],
    },
    Section {
        title_id: "",
        items: &[
            item("network.use_proxy"),
            sub("network.proxy_type"),
            sub("network.proxy_address"),
            sub("network.proxy_port"),
            sub("network.proxy_user"),
            sub("network.proxy_password"),
        ],
    },
    Section {
        title_id: "",
        items: &[
            item("network.use_bridges"),
            sub("network.bridges_type"),
            sub("network.bridges_file_read_only"),
            sub("network.use_bridges_limit"),
            sub2("network.bridges_limit"),
            sub2("network.bridges_priority"),
            sub2("network.bridges_unique_type"),
            sub("network.exclude_unsuitable_bridges"),
            sub2("network.bridges_check_delay"),
            sub2("network.max_dir_fails"),
            sub2("network.cache_new_bridges"),
            sub2("network.bridges_queue_size"),
            sub2("network.scan_new_bridges"),
            sub("network.use_preferred_bridge"),
            sub2("network.preferred_bridge"),
        ],
    },
];

const FILTER: &[Section] = &[Section { title_id: "", items: &[item("filter.filter_mode")] }];

const SERVER: &[Section] = &[
    Section {
        title_id: "",
        items: &[
            item("server.server_mode"),
            item("server.nickname"),
            item("server.contact_info"),
            item("server.bridge_type"),
            item("server.bridge_distribution"),
            item("server.exit_policy_type"),
            item("server.custom_exit_policy"),
        ],
    },
    Section {
        title_id: "",
        items: &[
            item("server.use_max_mem_in_queues"),
            sub("server.max_mem_in_queues"),
            item("server.use_num_cpus"),
            sub("server.num_cpus"),
            item("server.use_relay_bandwidth"),
            sub("server.relay_bandwidth_rate"),
            sub("server.relay_bandwidth_burst"),
            sub("server.max_advertised_bandwidth"),
        ],
    },
    Section { title_id: "430", items: &[item("server.or_port"), item("server.transport_port")] },
    Section {
        title_id: "",
        items: &[
            item("server.dir_cache"),
            item("server.use_upnp"),
            item("server.publish_server_descriptor"),
            item("server.hidden_service_statistics"),
            item("server.dir_req_statistics"),
            item("server.assume_reachable"),
            item("server.use_open_dns"),
            sub("server.use_open_dns_only_when_unknown"),
            item("server.listen_ipv6"),
            sub("server.ipv6_exit"),
            item("server.use_server_transport_options"),
            item("server.use_my_family"),
            sub("server.my_family"),
            item("server.use_address"),
            sub("server.address"),
        ],
    },
];

const LISTS: &[Section] = &[
    Section {
        title_id: "",
        items: &[
            item("lists.use_track_host_exits"),
            sub("lists.track_host_exits_expire"),
            sub("lists.track_host_exits"),
        ],
    },
    Section {
        title_id: "",
        items: &[
            item("lists.use_fallback_dirs"),
            sub("lists.fallback_dirs_type"),
            sub("lists.exclude_unsuitable_fallback_dirs"),
        ],
    },
    Section {
        title_id: "",
        items: &[item("lists.use_hidden_service_vanguards"), sub("lists.vanguard_layer_type")],
    },
];

const OTHER: &[Section] = &[
    Section {
        title_id: "444",
        items: &[
            item("scanner.enable_detect_alive_nodes"),
            item("scanner.enable_ping_measure"),
            item("scanner.scan_port_timeout"),
            item("scanner.scan_port_attempts"),
            item("scanner.scan_ping_timeout"),
            item("scanner.scan_ping_attempts"),
            item("scanner.delay_between_attempts"),
            item("scanner.scan_max_thread"),
            item("scanner.scan_portion_timeout"),
            item("scanner.scan_portion_size"),
            item("scanner.auto_scan_new_nodes"),
            sub("scanner.auto_sel_routers_after_scan_type"),
            sub("scanner.auto_scan_type"),
            sub("scanner.full_scan_interval"),
            sub("scanner.partial_scan_interval"),
            sub("scanner.partial_scans_counts"),
        ],
    },
    Section {
        title_id: "467",
        items: &[
            item("auto_sel_nodes.auto_sel_entry_count"),
            item("auto_sel_nodes.auto_sel_middle_count"),
            item("auto_sel_nodes.auto_sel_exit_count"),
            item("auto_sel_nodes.auto_sel_fallback_dir_count"),
            item("auto_sel_nodes.auto_sel_min_weight"),
            item("auto_sel_nodes.auto_sel_max_ping"),
            item("auto_sel_nodes.auto_sel_priority"),
            item("auto_sel_nodes.auto_sel_unique_type"),
            sub("auto_sel_nodes.auto_sel_unique_by_node_type"),
            item("auto_sel_nodes.auto_sel_fallback_dir_no_limit"),
            item("auto_sel_nodes.auto_sel_middle_nodes_without_dir"),
            item("auto_sel_nodes.auto_sel_filter_countries_only"),
            item("auto_sel_nodes.auto_sel_stable_only"),
            item("auto_sel_nodes.auto_sel_conflux_only"),
            item("auto_sel_nodes.auto_sel_nodes_with_ping_only"),
        ],
    },
];

/// Fields the layout leaves out on purpose.
#[cfg(test)]
pub const HIDDEN: &[&str] = &[
    // cbxNodesListType only picks which list meNodesList edits; the port shows all four.
    "lists.nodes_list_type",
];

pub fn sections(tab: Tab) -> &'static [Section] {
    match tab {
        Tab::General => GENERAL,
        Tab::Network => NETWORK,
        Tab::Filter => FILTER,
        Tab::Server => SERVER,
        Tab::HiddenServices => &[],
        Tab::Lists => LISTS,
        Tab::Other => OTHER,
    }
}

/// `auto_sel_nodes_type` bit of the `cbAutoSel*Enabled` box next to a count.
pub fn auto_sel_bit(path: &str) -> Option<u32> {
    match path {
        "auto_sel_nodes.auto_sel_entry_count" => Some(1),
        "auto_sel_nodes.auto_sel_middle_count" => Some(2),
        "auto_sel_nodes.auto_sel_exit_count" => Some(4),
        "auto_sel_nodes.auto_sel_fallback_dir_count" => Some(8),
        _ => None,
    }
}

/// Whether Main.pas enables the control of `path` for these settings.
pub fn enabled(path: &str, s: &Settings) -> bool {
    let n = &s.network;
    let server = s.server.server_mode != ServerMode::Disabled;
    let bridge_server = s.server.server_mode == ServerMode::Bridge;
    let exit_server = s.server.server_mode == ServerMode::Exit;
    // BridgesCheckControls (SupportBridgesTesting assumed).
    let bridges = n.use_bridges;
    let preferred = bridges && n.use_preferred_bridge;
    let unsuitable = bridges && n.exclude_unsuitable_bridges;
    let new_bridges = n.use_preferred_bridge || n.use_bridges_limit;
    let limit = bridges && n.use_bridges_limit && !n.use_preferred_bridge;
    // CheckScannerControls.
    let sc = &s.scanner;
    let scanner = sc.enable_ping_measure || sc.enable_detect_alive_nodes;
    let auto_scan = scanner && sc.auto_scan_new_nodes;
    let partial = auto_scan && sc.auto_scan_type != AutoScanType::New;
    // CheckAutoSelControls.
    let a = &s.auto_sel_nodes;
    let mask = a.auto_sel_nodes_type.0;
    let auto_sel = mask & 15 != 0;
    match path {
        "main.circuit_build_timeout" => !s.main.learn_circuit_build_timeout,
        "main.show_balloon_only_when_hide" => s.main.show_balloon_hint,
        "main.no_desktop_borders_only_enlarged" => s.main.no_desktop_borders,
        "main.conflux_priority" => s.main.use_conflux != UseConflux::Disabled,

        "network.reachable_addresses" => n.use_reachable_addresses,
        "network.socks_host" | "network.socks_port" => n.use_socks,
        "network.http_tunnel_host" | "network.http_tunnel_port" => n.use_http_tunnel,
        "network.exit_chain_host" | "network.exit_chain_port" => n.use_exit_chain,
        "network.proxy_type" | "network.proxy_address" | "network.proxy_port" => n.use_proxy,
        "network.proxy_user" | "network.proxy_password" => n.use_proxy && n.proxy_type != ProxyType::Socks4,
        "network.bridges_type" | "network.exclude_unsuitable_bridges" | "network.use_preferred_bridge" => bridges,
        "network.bridges_file_read_only" => bridges && n.bridges_type == BridgesType::File,
        "network.use_bridges_limit" => bridges && !n.use_preferred_bridge,
        "network.bridges_limit" | "network.bridges_priority" | "network.bridges_unique_type" => limit,
        "network.bridges_check_delay" | "network.max_dir_fails" => unsuitable,
        "network.cache_new_bridges" => unsuitable && new_bridges,
        "network.bridges_queue_size" => unsuitable && new_bridges && n.cache_new_bridges,
        "network.scan_new_bridges" => {
            unsuitable && new_bridges && n.cache_new_bridges && sc.enable_detect_alive_nodes
        }
        "network.preferred_bridge" => preferred,

        "server.max_mem_in_queues" => server && s.server.use_max_mem_in_queues,
        "server.num_cpus" => server && s.server.use_num_cpus,
        "server.relay_bandwidth_rate" | "server.relay_bandwidth_burst" | "server.max_advertised_bandwidth" => {
            server && s.server.use_relay_bandwidth
        }
        "server.transport_port" | "server.use_server_transport_options" => {
            bridge_server && !s.server.bridge_type.is_empty()
        }
        "server.bridge_type" | "server.bridge_distribution" => bridge_server,
        "server.exit_policy_type" => exit_server,
        "server.custom_exit_policy" => {
            exit_server && s.server.exit_policy_type == tcp_core::settings::ExitPolicyType::Custom
        }
        "server.ipv6_exit" => exit_server && s.server.listen_ipv6,
        "server.dir_cache" | "server.use_my_family" => server && !bridge_server,
        "server.my_family" => server && !bridge_server && s.server.use_my_family,
        "server.use_open_dns_only_when_unknown" => server && s.server.use_open_dns,
        "server.address" => server && s.server.use_address,
        p if p.starts_with("server.") && p != "server.server_mode" => server,

        "lists.track_host_exits_expire" | "lists.track_host_exits" => s.lists.use_track_host_exits,
        "lists.fallback_dirs_type" | "lists.exclude_unsuitable_fallback_dirs" => s.lists.use_fallback_dirs,
        "lists.vanguard_layer_type" => s.lists.use_hidden_service_vanguards,

        "scanner.scan_ping_timeout" | "scanner.scan_ping_attempts" => sc.enable_ping_measure,
        "scanner.scan_port_timeout" | "scanner.scan_port_attempts" => sc.enable_detect_alive_nodes,
        "scanner.delay_between_attempts"
        | "scanner.scan_max_thread"
        | "scanner.scan_portion_timeout"
        | "scanner.scan_portion_size"
        | "scanner.auto_scan_new_nodes" => scanner,
        "scanner.auto_scan_type" | "scanner.full_scan_interval" => auto_scan,
        "scanner.partial_scan_interval" | "scanner.partial_scans_counts" => partial,

        "auto_sel_nodes.auto_sel_entry_count" => mask & 1 != 0,
        "auto_sel_nodes.auto_sel_middle_count" | "auto_sel_nodes.auto_sel_middle_nodes_without_dir" => mask & 2 != 0,
        "auto_sel_nodes.auto_sel_exit_count" => mask & 4 != 0,
        "auto_sel_nodes.auto_sel_fallback_dir_count" | "auto_sel_nodes.auto_sel_fallback_dir_no_limit" => {
            mask & 8 != 0
        }
        "auto_sel_nodes.auto_sel_unique_by_node_type" => {
            auto_sel && a.auto_sel_unique_type != AutoSelUniqueType::None
        }
        "auto_sel_nodes.auto_sel_conflux_only" => mask & 4 != 0 && s.main.use_conflux != UseConflux::Disabled,
        "auto_sel_nodes.auto_sel_nodes_with_ping_only" => {
            auto_sel && matches!(a.auto_sel_priority, AutoSelPriority::Weight | AutoSelPriority::Random)
        }
        p if p.starts_with("auto_sel_nodes.") => auto_sel,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::super::spec::FIELDS;
    use super::*;

    /// Every generated field is placed once, or hidden on purpose, and nothing else is.
    #[test]
    fn sections_place_every_field_once() {
        for tab in [Tab::General, Tab::Network, Tab::Filter, Tab::Server, Tab::HiddenServices, Tab::Lists, Tab::Other] {
            let placed: Vec<&str> = sections(tab).iter().flat_map(|s| s.items.iter().map(|i| i.path)).collect();
            for field in FIELDS.iter().filter(|f| f.tab == tab && !super::super::special::handled(f.path)) {
                let count = placed.iter().filter(|p| **p == field.path).count();
                let hidden = HIDDEN.contains(&field.path);
                assert!(count == 1 || hidden && count == 0, "{} placed {count} times", field.path);
            }
            for path in placed {
                assert!(FIELDS.iter().any(|f| f.tab == tab && f.path == path), "{path} is not a {tab:?} field");
            }
        }
    }

    #[test]
    fn dependent_controls_follow_their_switches() {
        let mut s = Settings::default();
        assert!(!enabled("main.circuit_build_timeout", &s), "learned by default");
        assert!(!enabled("server.nickname", &s), "server disabled by default");
        s.server.server_mode = ServerMode::Relay;
        assert!(enabled("server.nickname", &s));
        assert!(!enabled("server.bridge_type", &s));
        s.network.use_proxy = true;
        s.network.proxy_type = ProxyType::Socks4;
        assert!(enabled("network.proxy_address", &s));
        assert!(!enabled("network.proxy_user", &s));
        s.auto_sel_nodes.auto_sel_nodes_type.0 = 0;
        assert!(!enabled("auto_sel_nodes.auto_sel_priority", &s));
    }
}
