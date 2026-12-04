//! Data for the "Change node lists" menu: `InsertNodesListMenu` and
//! `InsertNodesToDeleteMenu` (Main.pas). The GUI draws it; adding and removing go
//! through [`RouterDb::add_node`] and [`RouterDb::remove_nodes`].

use super::*;

/// One entry the relay can be added as (hash, IPv4, /24, /16, /8, a covering CIDR
/// rule, country).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeMenuItem {
    pub entry: NodeEntry,
    /// Lists the entry is already in: adding to those is disabled.
    pub lists: NodeTypes,
    /// Hash entries are hidden for lists the relay is unsuitable for (`CheckRouterFlags`).
    pub suitable: [bool; 4],
    /// A separator goes before this item.
    pub group_start: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeMenu {
    pub id: RouterId,
    pub items: Vec<NodeMenuItem>,
    /// Node-list entries that cover the relay and their lists (the delete submenu).
    pub matches: Vec<(NodeEntry, NodeTypes)>,
    /// `GetBridgeStr` for "use as bridge": IPv4 and IPv6 lines, empty when unavailable.
    pub bridge_lines: [String; 2],
    /// Alive, on a reachable port and not excluded (`miDisableSelectionUnSuitableAsBridge`).
    pub suitable_bridge: bool,
}

/// Entry, Middle, Exit, Exclude: the order of the menu's list submenus.
pub const MENU_LISTS: [NodeType; 4] = [NodeType::Entry, NodeType::Middle, NodeType::Exit, NodeType::Exclude];

impl RouterDb {
    /// `InsertNodesListMenu` for one relay; `None` when the relay is unknown.
    pub fn node_menu(&self, id: &str) -> Option<NodeMenu> {
        let router = self.routers.get(id)?;
        let mut items = Vec::new();
        let push = |entry: NodeEntry, group_start: bool, items: &mut Vec<NodeMenuItem>| {
            if items.iter().any(|i: &NodeMenuItem| i.entry == entry) {
                return;
            }
            let hash = matches!(entry, NodeEntry::Hash(_));
            let suitable = MENU_LISTS.map(|kind| !hash || kind == NodeType::Exclude || check_router_flags(kind, router));
            let lists = self.nodes.get(&entry).copied().unwrap_or_default();
            items.push(NodeMenuItem { entry, lists, suitable, group_start });
        };
        push(NodeEntry::Hash(id.to_owned()), false, &mut items);
        if let Some(ip) = router.ipv4 {
            push(NodeEntry::Ipv4(ip), false, &mut items);
            for (i, prefix) in [24u8, 16, 8].into_iter().enumerate() {
                if let Ok(net) = Ipv4Net::new(ip, prefix) {
                    push(NodeEntry::Cidr(net.trunc()), i == 0, &mut items);
                }
            }
            let mut rules: Vec<Ipv4Net> = self
                .nodes
                .keys()
                .filter_map(|e| match e {
                    NodeEntry::Cidr(net) if net.contains(&ip) => Some(*net),
                    _ => None,
                })
                .collect();
            rules.sort_by(|a, b| b.prefix_len().cmp(&a.prefix_len()).then(b.cmp(a)));
            for (i, net) in rules.into_iter().enumerate() {
                push(NodeEntry::Cidr(net), i == 0, &mut items);
            }
        }
        let v4 = self.router_country(router);
        push(NodeEntry::Country(v4), true, &mut items);
        if let Some(ip) = router.ipv6 {
            let v6 = self.country(ip.into());
            if v6 != v4 && v6 != DEFAULT_COUNTRY_ID {
                push(NodeEntry::Country(v6), false, &mut items);
            }
        }
        let mut matches: Vec<(NodeEntry, NodeTypes)> = self
            .nodes
            .iter()
            .filter(|(entry, _)| self.entry_matches(entry, id, router, false))
            .map(|(entry, types)| (entry.clone(), *types))
            .collect();
        matches.sort_by_key(|(entry, _)| entry.to_string());
        let bridge_lines = [false, true].map(|v6| self.bridge_string(id, router, v6, false).unwrap_or_default());
        let suitable_bridge = router.params.contains(P::ALIVE)
            && !self.router_in_nodes_list(id, router, NodeType::Exclude, false);
        Some(NodeMenu { id: id.to_owned(), items, matches, bridge_lines, suitable_bridge })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_lists_candidates_membership_and_matches() {
        let id = "A".repeat(40);
        let mut db = RouterDb::default();
        db.routers.insert(
            id.clone(),
            RouterInfo {
                ipv4: Some("192.0.2.77".parse().unwrap()),
                flags: F::RELAY | F::FAST,
                ..RouterInfo::default()
            },
        );
        let rule: NodeEntry = "192.0.0.0/12".parse().unwrap();
        db.nodes.insert(rule.clone(), NodeTypes::EXCLUDE);
        db.nodes.insert(NodeEntry::Hash(id.clone()), NodeTypes::MIDDLE);
        let menu = db.node_menu(&id).unwrap();
        let entries: Vec<String> = menu.items.iter().map(|i| i.entry.to_string()).collect();
        let cc = country_code(DEFAULT_COUNTRY_ID);
        assert_eq!(
            entries,
            [id.as_str(), "192.0.2.77", "192.0.2.0/24", "192.0.0.0/16", "192.0.0.0/8", "192.0.0.0/12", &format!("{{{cc}}}")]
        );
        // Not a guard: the hash is unsuitable for Entry, fine for Middle and Exclude.
        assert_eq!(menu.items[0].suitable, [false, true, false, true]);
        assert_eq!(menu.items[0].lists, NodeTypes::MIDDLE);
        assert!(menu.items[5].group_start);
        assert_eq!(menu.matches.len(), 2);
    }
}
