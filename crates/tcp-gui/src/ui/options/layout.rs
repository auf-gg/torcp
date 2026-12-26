//! When a control is enabled or visible (`Check*Controls` and the `*Click` handlers of
//! Main.pas). Its place comes from the generated table.

use tcp_core::settings::{
    AuthMethod, AutoScanType, AutoSelPriority, AutoSelUniqueType, BridgesType, ProxyType, ServerMode, Settings,
    UseConflux,
};

use super::{spec::place, spec_types::Bounds};

/// `BridgesCheckControls`: the list of built-in bridges and the file name share one place.
pub fn visible(path: &str, s: &Settings) -> bool {
    match path {
        "network.bridges_file_name" | "network.bridges_file_read_only" => s.network.bridges_type == BridgesType::File,
        _ => true,
    }
}

/// The `cbAutoSel*Enabled` box next to a count: its `auto_sel_nodes_type` bit and place.
pub fn auto_sel_box(path: &str) -> Option<(u32, Bounds)> {
    match path {
        "auto_sel_nodes.auto_sel_entry_count" => Some((1, place::CB_AUTO_SEL_ENTRY_ENABLED)),
        "auto_sel_nodes.auto_sel_middle_count" => Some((2, place::CB_AUTO_SEL_MIDDLE_ENABLED)),
        "auto_sel_nodes.auto_sel_exit_count" => Some((4, place::CB_AUTO_SEL_EXIT_ENABLED)),
        "auto_sel_nodes.auto_sel_fallback_dir_count" => Some((8, place::CB_AUTO_SEL_FALLBACK_DIR_ENABLED)),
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
        "main.control_password" => s.main.auth_method == AuthMethod::Password,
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
        "network.bridges_file_name" | "network.bridges_file_read_only" => bridges && n.bridges_type == BridgesType::File,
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
    use super::super::spec::{FIELDS, GROUPS, LABELS};
    use super::super::{Tab, page};
    use super::*;

    /// Everything stays inside the page, and no two fields of a tab cover each other.
    #[test]
    fn generated_places_fit_the_page() {
        let all = FIELDS.iter().map(|f| (f.path, f.bounds)).chain(GROUPS.iter().map(|g| (g.title_id, g.bounds)));
        for (name, b) in all.chain(LABELS.iter().map(|l| (l.field, l.bounds))) {
            assert!(b.width > 0 && b.height > 0 && b.left >= 0 && b.top >= 0, "{name}: {b:?}");
            let end = egui::vec2((b.left + b.width).into(), (b.top + b.height).into());
            assert!(end.x <= page::SIZE.x && end.y <= page::SIZE.y, "{name}: {b:?}");
        }
        for (i, a) in FIELDS.iter().enumerate() {
            for b in FIELDS[i + 1..].iter().filter(|b| b.tab == a.tab) {
                let (p, q) = (a.bounds, b.bounds);
                // Main.dfm lets two rows touch by a pixel.
                let apart = p.left + p.width <= q.left + 1
                    || q.left + q.width <= p.left + 1
                    || p.top + p.height <= q.top + 1
                    || q.top + q.height <= p.top + 1;
                // One of the two is visible, by the type of the bridges.
                let shared = a.tab == Tab::Network && [a.path, b.path].contains(&"network.bridges_list");
                assert!(apart || shared, "{} covers {}", a.path, b.path);
            }
        }
    }

    #[test]
    fn labels_name_existing_fields() {
        for label in LABELS.iter().filter(|l| !l.field.is_empty()) {
            assert!(FIELDS.iter().any(|f| f.tab == label.tab && f.path == label.field), "{}", label.field);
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
