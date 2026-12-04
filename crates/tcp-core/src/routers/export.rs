//! `GetRouterCsvData`, `GetBridgeStr`/`GetFallbackStr` and relay `EXTRACT_*` data.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExtractFormat {
    Ipv4Port = 1,
    Ipv4 = 2,
    Ipv6 = 3,
    Hash = 4,
    Ipv4Bridge = 5,
    Ipv6Bridge = 6,
    FallbackDir = 7,
    Nickname = 8,
    CountryCode = 9,
    Csv = 10,
    Ipv4Socket = 11,
    Ipv6Socket = 12,
    Ipv4Cidr = 16,
    Ipv4CountryCode = 17,
    Ipv6CountryCode = 18,
    Ipv6Port = 19,
}

#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub delimiter: String,
    pub remove_duplicates: bool,
    pub bracket_country_codes: bool,
    pub bracket_ipv6: bool,
    pub cidr_prefix: u8,
    pub preview: bool,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            delimiter: "\n".into(),
            remove_duplicates: true,
            bracket_country_codes: true,
            bracket_ipv6: true,
            cidr_prefix: 16,
            preview: false,
        }
    }
}

impl RouterDb {
    pub fn router_csv_data(
        &self,
        id: &str,
        router: &RouterInfo,
        options: &ExtractOptions,
        country_name: impl Fn(CountryId) -> String,
    ) -> String {
        let cc4 = self.router_country(router);
        let cc6 = router.ipv6.map(|ip| self.country(ip.into())).unwrap_or(cc4);
        let country = if cc4 == cc6 {
            country_code(cc4).to_owned()
        } else {
            format!("{}/{}", country_code(cc4), country_code(cc6))
        };
        let name = if cc4 == cc6 {
            country_name(cc4)
        } else {
            format!("{}/{}", country_name(cc4), country_name(cc6))
        };
        let ports = if router.ipv6.is_none() || router.ipv4_port == router.ipv6_port {
            router.ipv4_port.to_string()
        } else {
            format!("{}/{}", router.ipv4_port, router.ipv6_port)
        };
        let ping = match router
            .ipv4
            .and_then(|ip| self.network_cache.get(&ip.into()))
            .map(|c| c.ping)
        {
            Some(Ping::Ms(ms)) => ms.to_string(),
            Some(Ping::Dead) => "-1".into(),
            _ => "0".into(),
        };
        let mut fields = vec![
            if options.preview {
                short_id(id, 10)
            } else {
                id.to_owned()
            },
            router.name.clone(),
            router.ipv4.map(|ip| ip.to_string()).unwrap_or_default(),
        ];
        if !options.preview {
            fields.push(
                router
                    .ipv6
                    .map(|ip| {
                        if options.bracket_ipv6 {
                            format!("[{ip}]")
                        } else {
                            ip.to_string()
                        }
                    })
                    .unwrap_or_default(),
            );
        }
        fields.extend([
            country,
            name,
            router.bandwidth.to_string(),
            ports,
            router.version.clone(),
        ]);
        if options.preview {
            fields.push(format!("{ping}.."));
        } else {
            fields.extend([
                ping,
                if router.flags.contains(F::RELAY) {
                    "Relay"
                } else {
                    "Bridge"
                }
                .into(),
                if router.params.contains(P::ALIVE) {
                    "Alive"
                } else {
                    "Dead"
                }
                .into(),
                router_flags(router.flags),
            ]);
        }
        fields
            .iter()
            .map(|f| csv_field(f))
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn bridge_string(
        &self,
        id: &str,
        router: &RouterInfo,
        ipv6: bool,
        preview: bool,
    ) -> Option<String> {
        let (mut host, mut port) = if ipv6 {
            (format!("[{}]", router.ipv6?), router.ipv6_port)
        } else {
            (router.ipv4?.to_string(), router.ipv4_port)
        };
        let hash = if preview {
            short_id(id, 30)
        } else {
            id.to_owned()
        };
        if let Some(bridge) = self.bridges.get(id) {
            if !bridge.source.is_empty() {
                if ipv6
                    && bridge
                        .source
                        .parse()
                        .ok()
                        .is_some_and(documentation_address)
                {
                    return None;
                }
                if ipv6 {
                    host = bridge
                        .source
                        .parse::<IpAddr>()
                        .ok()
                        .map(|ip| match ip {
                            IpAddr::V6(ip) => format!("[{ip}]"),
                            IpAddr::V4(ip) => ip.to_string(),
                        })
                        .unwrap_or(host);
                    port = bridge.router.ipv6_port;
                } else {
                    port = bridge.router.ipv4_port;
                }
            }
            let params = if preview && !bridge.params.is_empty() {
                "..."
            } else {
                &bridge.params
            };
            Some(
                format!("{} {host}:{port} {hash} {params}", bridge.transport)
                    .trim()
                    .to_owned(),
            )
        } else {
            Some(format!("{host}:{port} {hash}"))
        }
    }

    pub fn fallback_string(&self, id: &str, router: &RouterInfo, preview: bool) -> Option<String> {
        let ip = router.ipv4?;
        if !router.flags.contains(F::RELAY)
            && self.bridges.get(id).is_none_or(|b| !b.transport.is_empty())
        {
            return None;
        }
        let hash = if preview {
            short_id(id, 30)
        } else {
            id.to_owned()
        };
        let mut result = format!("{ip} orport={} id={hash}", router.ipv4_port);
        if let Some(ip) = router.ipv6 {
            if preview {
                result.push_str(" ipv6=..");
            } else {
                result.push_str(&format!(" ipv6=[{ip}]:{}", router.ipv6_port));
            }
        }
        Some(result)
    }

    pub fn extract(
        &self,
        ids: &[RouterId],
        format: ExtractFormat,
        options: &ExtractOptions,
        country_name: impl Fn(CountryId) -> String,
    ) -> String {
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        let code = |cc| {
            if options.bracket_country_codes {
                format!("{{{}}}", country_code(cc))
            } else {
                country_code(cc).to_owned()
            }
        };
        for id in ids {
            let value = if let Some(router) = self.routers.get(id) {
                match format {
                    ExtractFormat::Hash => Some(id.clone()),
                    ExtractFormat::Nickname => Some(router.name.clone()),
                    ExtractFormat::Ipv4 => router.ipv4.map(|ip| ip.to_string()),
                    ExtractFormat::Ipv6 => router.ipv6.map(|ip| {
                        if options.bracket_ipv6 {
                            format!("[{ip}]")
                        } else {
                            ip.to_string()
                        }
                    }),
                    ExtractFormat::Ipv4Port => router.ipv4.map(|_| router.ipv4_port.to_string()),
                    ExtractFormat::Ipv6Port => router.ipv6.map(|_| router.ipv6_port.to_string()),
                    ExtractFormat::CountryCode | ExtractFormat::Ipv4CountryCode => {
                        Some(code(self.router_country(router)))
                    }
                    ExtractFormat::Ipv6CountryCode => {
                        router.ipv6.map(|ip| code(self.country(ip.into())))
                    }
                    ExtractFormat::Ipv4Socket => {
                        router.ipv4.map(|ip| format!("{ip}:{}", router.ipv4_port))
                    }
                    ExtractFormat::Ipv6Socket => {
                        router.ipv6.map(|ip| format!("[{ip}]:{}", router.ipv6_port))
                    }
                    ExtractFormat::Ipv4Cidr => router
                        .ipv4
                        .and_then(|ip| Ipv4Net::new(ip, options.cidr_prefix).ok())
                        .map(|net| net.trunc().to_string()),
                    ExtractFormat::Ipv4Bridge => {
                        self.bridge_string(id, router, false, options.preview)
                    }
                    ExtractFormat::Ipv6Bridge => {
                        self.bridge_string(id, router, true, options.preview)
                    }
                    ExtractFormat::FallbackDir => self.fallback_string(id, router, options.preview),
                    ExtractFormat::Csv => {
                        Some(self.router_csv_data(id, router, options, &country_name))
                    }
                }
            } else if format == ExtractFormat::Hash {
                Some(id.clone())
            } else {
                None
            };
            if let Some(value) = value
                && !value.is_empty()
                && (!options.remove_duplicates || seen.insert(value.clone()))
            {
                values.push(value);
            }
        }
        values.join(&options.delimiter)
    }
}

pub fn router_flags(flags: F) -> String {
    [
        (F::AUTHORITY, "Authority"),
        (F::BAD_EXIT, "BadExit"),
        (F::EXIT, "Exit"),
        (F::FAST, "Fast"),
        (F::GUARD, "Guard"),
        (F::HSDIR, "HSDir"),
        (F::MIDDLE_ONLY, "MiddleOnly"),
        (F::STABLE, "Stable"),
        (F::V2DIR, "V2Dir"),
    ]
    .into_iter()
    .filter(|(flag, _)| flags.contains(*flag))
    .map(|(_, name)| name)
    .collect::<Vec<_>>()
    .join(" ")
}

fn short_id(id: &str, length: usize) -> String {
    format!("{}..", id.chars().take(length).collect::<String>())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}
