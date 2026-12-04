#!/usr/bin/env python3
"""Generate typed schema + SETTINGS_MAP.md from Main.pas/Main.dfm/Defaults.ini.

Run with --source pointing at the up-to-date Delphi checkout. The small overrides
below encode compound expressions, dynamic controls and explicit combobox choices;
plain control defaults/ranges are extracted, not independently maintained.
"""
import argparse
import json
import re
from collections import defaultdict
from pathlib import Path

STRING = r"'((?:[^']|'')*)'"
ROOT = Path(__file__).resolve().parents[1]


def snake(name):
    name = re.sub(r"IPv([46])", r"Ipv\1", name)
    name = name.replace("CPUs", "Cpus").replace("UPnP", "Upnp").replace("SOCKS", "Socks")
    name = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", name)
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name).lower()


def q(value):
    return json.dumps(value, ensure_ascii=False)


def calls(text, names):
    """Balanced Pascal call arguments, preserving strings with doubled quotes."""
    for match in re.finditer(r"\b(" + "|".join(names) + r")\(", text):
        pos, start, depth, quoted, args = match.end(), match.end(), 1, False, []
        while pos < len(text):
            c = text[pos]
            if c == "'":
                if quoted and pos + 1 < len(text) and text[pos + 1] == "'":
                    pos += 2
                    continue
                quoted = not quoted
            if not quoted:
                if c in "([":
                    depth += 1
                elif c in ")]":
                    depth -= 1
                    if depth == 0:
                        args.append(text[start:pos].strip())
                        yield match.group(1), args, text.count("\n", 0, match.start()) + 1
                        break
                elif c == "," and depth == 1:
                    args.append(text[start:pos].strip())
                    start = pos + 1
            pos += 1


def literal(value, constants):
    value = value.strip()
    if re.fullmatch(STRING, value):
        return value[1:-1].replace("''", "'")
    if value.lower() in ("true", "false"):
        return value.lower() == "true"
    if re.fullmatch(r"-?\d+", value):
        return int(value)
    if value in constants:
        return constants[value]
    match = re.fullmatch(r"int64\((\d+)\)", value, re.I)
    if match:
        return int(match[1])
    match = re.fullmatch(r"GetDefaultsValue\('[^']+', (\w+)\)", value)
    if match:
        return constants[match[1]]
    raise ValueError(value)


ENUMS = {
    "MinimizeOnEvent": ["disabled", "all", "close", "startup"],
    "TrayIconType": ["builtin", "file"],
    "UseConflux": ["auto", "enabled", "disabled"],
    "ConfluxPriority": ["throughput", "latency"],
    "ConnectionPadding": ["auto", "enabled", "reduced", "disabled"],
    "CircuitPadding": ["enabled", "reduced", "disabled"],
    "AuthMethod": ["cookie", "password"],
    "ProxyType": ["socks4", "socks5", "https"],
    "BridgesType": ["builtin", "user", "file"],
    "BridgesPriority": ["order", "bandwidth", "ping", "random"],
    "BridgesUniqueType": ["none", "hash", "ip", "cidr24", "cidr16", "cidr8", "country"],
    "AutoSelUniqueType": ["none", "hash", "ip", "cidr24", "cidr16", "cidr8", "country"],
    "FilterMode": ["none", "countries", "favorites"],
    "ServerMode": ["disabled", "relay", "exit", "bridge"],
    "ExitPolicyType": ["default", "reduced", "custom"],
    "BridgeDistribution": ["any", "https", "email", "settings", "none"],
    "VanguardLayerType": ["auto", "second", "third", "second_and_third"],
    "NodesListType": ["entry", "middle", "exit", "exclude"],
    "FallbackDirsType": ["builtin", "user"],
    "LogLevel": ["debug", "info", "notice", "warn", "err"],
    "AutoScanType": ["auto", "new_and_failed", "new_and_alive", "new_and_bridges", "new"],
    "AutoSelRoutersAfterScanType": ["disabled", "any", "full", "partial", "new"],
    "AutoSelPriority": ["balanced", "weight", "ping", "random"],
    "ExtractDelimiterType": ["auto", "newline", "comma"],
    "BridgesFileFormat": ["auto", "torrc", "normal"],
    "CheckIpProxyType": ["auto", "socks", "http"],
    "RequestBridgesType": ["vanilla", "obfs4", "webtunnel"],
    "SeparateType": ["none", "month", "day", "week"],
    "ScrollBars": ["vertical", "horizontal", "both", "none"],
    "CurrentTrafficPeriod": ["minute", "five_minutes", "fifteen_minutes", "thirty_minutes",
                             "hour", "three_hours", "six_hours", "twelve_hours", "day"],
    "LastPlace": ["options", "log", "status", "circuits", "routers"],
    "LogAutoDelType": ["never", "startup", "day", "three_days", "week", "two_weeks",
                       "month", "three_months", "six_months", "year"],
}

TOR = {
    "Main.UseConflux": "ConfluxEnabled", "Main.ConfluxPriority": "ConfluxClientUX",
    "Main.AuthMethod": "CookieAuthentication", "Main.ControlPassword": "HashedControlPassword",
    "Main.HashedControlPassword": "HashedControlPassword",
    "Main.ConnectionPadding": "ConnectionPadding, ReducedConnectionPadding",
    "Main.CircuitPadding": "CircuitPadding, ReducedCircuitPadding",
    "Log.LogLevel": "Log", "Log.SafeLogging": "SafeLogging",
    "Network.UseBridges": "UseBridges, Bridge", "Network.BridgesType": "Bridge",
    "Network.BridgesList": "Bridge", "Network.PreferredBridge": "Bridge",
    "Network.UsePreferredBridge": "Bridge", "Network.UseBridgesLimit": "Bridge",
    "Network.BridgesLimit": "Bridge", "Network.UseProxy": "Socks4Proxy, Socks5Proxy, HTTPSProxy",
    "Network.ProxyType": "Socks4Proxy, Socks5Proxy, HTTPSProxy",
    "Network.ProxyAddress": "Socks4Proxy, Socks5Proxy, HTTPSProxy",
    "Network.ProxyPort": "Socks4Proxy, Socks5Proxy, HTTPSProxy",
    "Network.ProxyUser": "Socks5ProxyUsername, HTTPSProxyAuthenticator",
    "Network.ProxyPassword": "Socks5ProxyPassword, HTTPSProxyAuthenticator",
    "Network.UseReachableAddresses": "ReachableAddresses",
    "Network.ReachableAddresses": "ReachableAddresses",
    "Filter.FilterMode": "EntryNodes, MiddleNodes, ExitNodes",
    "Filter.EntryNodes": "EntryNodes", "Filter.MiddleNodes": "MiddleNodes",
    "Filter.ExitNodes": "ExitNodes",
    "Server.ServerMode": "ORPort, BridgeRelay, ExitRelay",
    "Server.BridgeType": "ServerTransportPlugin, ServerTransportListenAddr",
    "Server.TransportPort": "ServerTransportListenAddr",
    "Server.UseServerTransportOptions": "ServerTransportOptions",
    "Server.ExitPolicyType": "ExitPolicy, ReducedExitPolicy",
    "Server.CustomExitPolicy": "ExitPolicy", "Server.ListenIPv6": "ORPort",
    "Lists.UseHiddenServiceVanguards": "HSLayer2Nodes, HSLayer3Nodes",
    "Lists.VanguardLayerType": "HSLayer2Nodes, HSLayer3Nodes",
    "Lists.UseTrackHostExits": "TrackHostExits, TrackHostExitsExpire",
    "Lists.TrackHostExits": "TrackHostExits", "Lists.TrackHostExitsExpire": "TrackHostExitsExpire",
    "Lists.UseFallbackDirs": "FallbackDir", "Lists.FallbackDirsType": "FallbackDir",
}


def main(source):
    text = (source / "Main.pas").read_text(encoding="utf-8-sig")
    consttext = (source / "ConstData.pas").read_text(encoding="utf-8-sig")
    constants = {}
    for key, value in re.findall(r"^\s*(\w+)\s*=\s*([^\n]+);", consttext, re.M):
        try:
            constants[key] = literal(value, {})
        except ValueError:
            pass
    controls = {}
    current = None
    for line in (source / "Main.dfm").read_text(encoding="utf-8-sig").splitlines():
        match = re.match(r"\s*object (\w+): (\w+)", line)
        if match:
            current = controls.setdefault(match[1], {"class": match[2]})
        match = re.match(r"\s*(Checked|Down|Position|Min|Max|Text|ItemIndex) = (.+)", line)
        if match and current is not None:
            try:
                current[match[1]] = literal(match[2], constants)
            except ValueError:
                pass
    # Delphi identifiers are case-insensitive (HttpTunnel vs HTTPTunnel callers).
    canonical = {name.lower(): name for name in controls}
    for _, args, _ in calls(text, ["GetSettings", "SetSettings", "SaveProxyPorts"]):
        for arg in args:
            if arg.lower() in canonical:
                controls[arg] = controls[canonical[arg.lower()]]
    entries, legacy, unresolved = {}, set(), []
    allcalls = list(calls(text, ["GetSettings", "SetSettings", "DeleteSettings",
                                "SetConfigBoolean", "SetConfigInteger", "SetConfigString"]))
    for kind, args, line in allcalls:
        if 6349 <= line <= 6814:
            if len(args) > 1 and args[0].startswith("'") and args[1].startswith("'"):
                legacy.add((literal(args[0], constants), literal(args[1], constants)))
            continue
        if len(args) < 2 or not args[0].startswith("'"):
            continue
        section = literal(args[0], constants)
        if args[1].startswith("'"):
            key = literal(args[1], constants)
            control = ""
        elif args[1] in controls:
            control = args[1]
            key = re.sub(r"^(cbx|cb|ud|ed|mi|sb)", "", canonical[control.lower()])
        else:
            continue  # Collection/dynamic keys handled explicitly below.
        item = entries.setdefault((section, key), {"control": control, "lines": [], "tor": TOR.get(f"{section}.{key}", "")})
        item["lines"].append(line)
        if control:
            item["control"] = control
        if kind == "GetSettings":
            try:
                if not control:
                    default = literal(args[2], constants)
                elif control.startswith("ud"):
                    c = controls[control]
                    default = c.get("Position", 0)
                    item["range"] = (c.get("Min", 0), c.get("Max", 100))
                elif control.startswith("ed"):
                    default = controls[control].get("Text", "")
                elif control.startswith("mi"):
                    default = literal(args[3], constants) if len(args) > 3 else True
                elif control.startswith("cbx"):
                    default = literal(args[3], constants) if len(args) > 3 else 0
                else:
                    default = controls[control].get("Checked" if control.startswith("cb") else "Down", False)
                item["default"] = default
            except ValueError as error:
                unresolved.append((section, key, str(error)))
        if control and control.startswith(("ud", "cb", "sb")) and not control.startswith("cbx"):
            if len(args) > 3 and args[3] == "True":
                item["tor"] = key
    # Dynamic SaveProxyPorts parameters: the only two callers, both bind to loopback.
    for _, args, _ in calls(text, ["SaveProxyPorts"]):
        if len(args) < 3 or args[0] not in controls:
            continue
        for control in args[:3]:
            key = re.sub(r"^(cbx|cb|ud)", "", canonical[control.lower()])
            c = controls[control]
            item = entries.setdefault(("Network", key), {"control": control, "lines": []})
            item["default"] = c.get("Position", 0) if control.startswith("ud") else (
                c.get("Checked", False) if control.startswith("cbUse") else constants["LOOPBACK_ADDRESS"])
            if control.startswith("ud"):
                item["range"] = (c.get("Min", 0), c.get("Max", 100))
            item["tor"] = args[0][2:]
    # Non-literal expressions and settings only written by shutdown/events.
    overrides = {
        ("Main", "Language"): 1049, ("Main", "ConfigVersion"): 17,
        ("Main", "SortListData"): "", ("Main", "SortGridData"): "",
        ("Network", "ExitChainHost"): "127.0.0.1",
        ("Network", "BridgesList"): "", ("Server", "BridgeType"): "",
    }
    for (section, key), default in overrides.items():
        entries.setdefault((section, key), {"control": "", "lines": [], "tor": TOR.get(f"{section}.{key}", "")})["default"] = default
    ranges = {
        "Main.Language": (0, 65535), "Main.ConfigVersion": (1, 17), "Main.OptionsPage": (0, 6),
        "AutoSelNodes.AutoSelNodesType": (0, 15), "Filter.TplSave": (0, 7),
        "Filter.TplLoad": (0, 7), "Circuits.PurposeFilter": (0, 262143),
        "Circuits.UpdateInterval": (0, 4000), "Scanner.LastFullScanDate": (0, 9223372036854775807),
        "Scanner.LastPartialScanDate": (0, 9223372036854775807),
        "Scanner.LastPartialScansCounts": (0, 2147483647),
        "Status.TotalDL": (0, 9223372036854775807), "Status.TotalUL": (0, 9223372036854775807),
        "Status.TotalStartDate": (0, 9223372036854775807),
    }
    for key in ["UseFavoritesEntry", "UseFavoritesMiddle", "UseFavoritesExit", "UseExcludeNodes"]:
        ranges["Lists." + key] = (0, 1)
    for (section, key), item in entries.items():
        if f"{section}.{key}" in ranges:
            item["range"] = ranges[f"{section}.{key}"]
        if section == "Server" and key in [
                "Nickname", "ContactInfo", "Address", "ORPort", "RelayBandwidthRate",
                "RelayBandwidthBurst", "MaxAdvertisedBandwidth", "MaxMemInQueues", "NumCPUs",
                "PublishServerDescriptor", "DirReqStatistics", "HiddenServiceStatistics",
                "AssumeReachable", "DirCache", "IPv6Exit", "BridgeDistribution", "MyFamily"]:
            item["tor"] = key
        if section == "Server" and key.startswith("Use") and key[3:] in ["Address", "NumCPUs", "MaxMemInQueues", "RelayBandwidth", "MyFamily"]:
            item["tor"] = {"RelayBandwidth": "RelayBandwidthRate, RelayBandwidthBurst, MaxAdvertisedBandwidth"}.get(key[3:], key[3:])
        if section == "Routers" and key in ["EntryNodes", "MiddleNodes", "ExitNodes", "ExcludeNodes"]:
            item["tor"] = key
        if section == "Lists" and key in ["UseFavoritesEntry", "UseFavoritesMiddle", "UseFavoritesExit", "UseExcludeNodes"]:
            item["tor"] = key.replace("UseFavorites", "") + "Nodes" if key != "UseExcludeNodes" else "ExcludeNodes"
        if "default" not in item:
            raise ValueError(f"Missing default: {section}.{key} {item}")
    print(f"{len(entries)} current settings; {len(legacy - set(entries))} migration-only keys")
    # Defaults.ini allows duplicate keys; retain every raw bridge/fallback line.
    defaults = defaultdict(list)
    section = ""
    for line in (source / "Defaults.ini").read_text(encoding="utf-8-sig").splitlines():
        if line.startswith("["):
            section = line[1:-1]
        elif "=" in line:
            defaults[section].append(line.split("=", 1))
    for key, value in defaults["UserOverrides"]:
        entries[("UserOverrides", key)]["default"] = value
    # LoadBuiltinBridges selects the first list when no saved selection exists.
    entries[("Network", "BridgesList")]["default"] = defaults["Bridges"][0][0]
    tor_options = defaultdict(list)
    for kind, args, line in calls(text, ["GetTorConfig", "SetTorConfig", "AddTorConfig"]):
        if args[0].startswith("'"):
            tor_options[literal(args[0], constants)].append(f"{kind}:{line}")
    generate(entries, legacy, defaults, tor_options)


def generate(entries, legacy, defaults, tor_options):
    target = ROOT / "crates/tcp-core/src/settings"
    target.mkdir(parents=True, exist_ok=True)
    sections = defaultdict(list)
    for (section, key), item in sorted(entries.items()):
        sections[section].append((key, item))
    schema, specs = ["//! Generated from ResetOptions, FormCreate and Main.dfm; see tools/gen_settings.py.", "use super::*;", ""], []
    enums = ["//! Stable names for Delphi combobox choices; generated by tools/gen_settings.py.", "use serde::{Deserialize, Serialize};", ""]
    doc = ["# Settings map (Delphi → TOML)", "",
           "Generated by `tools/gen_settings.py --source <main-checkout>/source`.",
           "Program settings use new TOML only; no Settings.ini migration. `config_version` is at the root.",
           "Defaults are ResetOptions/GetSettings defaults, including Main.dfm ResetValue and explicit combobox defaults.",
           "Ranges are inclusive. Combobox enum order matches Delphi ItemIndex; menu enums omit separators.",
           "The torrc column describes **derived writes**, not another independent program setting.",
           "An empty torrc column means program-only. Settings::save does not itself modify torrc.",
           "Ports/CPU/memory may need additional runtime limits (UpdateSystemInfo caps CPUs and available RAM).",
           "Language's deterministic default is Russian (1049); Delphi instead picks the OS locale.",
           "Defaults.ini UserOverrides override ConstData fallbacks, including DownloadUrl.",
           f"Inventory: {len(entries)} current fixed keys, 7 collections, {len(legacy - set(entries))} migration-only keys.",
           "Network.BridgesList defaults to the first Defaults.ini list (obfs4), as LoadBuiltinBridges does.",
           "The new log retention enum includes one year; Delphi erroneously rejected its own year menu item on reload.",
           "", "| TOML path | Type | Default | Range / choices | Delphi section/key (control) | torrc option(s) |",
           "|---|---|---|---|---|---|"]
    for key, choices in ENUMS.items():
        variants = [v.title().replace("_", "") for v in choices]
        enums += ["#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]", f"pub enum {key} {{"]
        enums += [f"    #[serde(rename = {q(choice)})]\n    {variant}," for choice, variant in zip(choices, variants)]
        enums += ["}", ""]
    for section, fields in sections.items():
        schema += [f"section! {{ {section}Settings {{"]
        for key, item in fields:
            value, ty = item["default"], None
            if key in ENUMS:
                choices = ENUMS[key]
                value = choices[value - 1 if key == "RequestBridgesType" else value]
                ty, expression = key, f"{key}::{value.title().replace('_', '')}"
                spec_choices = choices
            else:
                spec_choices = []
                if isinstance(value, bool):
                    ty, expression = "bool", str(value).lower()
                elif isinstance(value, int):
                    ty, expression = ("SettingMask", f"SettingMask({value})") if key in [
                        "AutoSelNodesType", "PurposeFilter", "TplSave", "TplLoad"] else ("i64", str(value))
                else:
                    ty, expression = "String", f"{q(value)}.into()"
            path = f"{snake(section)}.{snake(key)}" if key != "ConfigVersion" else "config_version"
            if key != "ConfigVersion":
                schema.append(f"    {snake(key)}: {ty} = {expression},")
            bounds = item.get("range")
            if bounds or spec_choices:
                minv, maxv = bounds or (0, 0)
                specs.append(f"    FieldSpec {{ path: {q(path)}, min: {minv}, max: {maxv}, choices: &{q(spec_choices)} }},")
            shown = q(value).replace("|", "\\|")
            limit = ", ".join(spec_choices) if spec_choices else (f"{bounds[0]}..{bounds[1]}" if bounds else "—")
            reference = f"{section}/{key}" + (f" ({item['control']})" if item["control"] else "")
            doc.append(f"| `{path}` | `{ty}` | `{shown}` | {limit} | {reference} | {item.get('tor', '')} |")
        schema += ["} }", ""]
    schema += ["pub(super) const FIELD_SPECS: &[FieldSpec] = &[", *specs, "];", ""]
    (target / "schema.rs").write_text("\n".join(schema), encoding="utf-8")
    (target / "choices.rs").write_text("\n".join(enums), encoding="utf-8")
    generate_defaults(defaults)
    doc += ["", "## Collections (not fixed INI keys)", "",
            "| TOML path | Type/default | Delphi storage | torrc |", "|---|---|---|---|",
            "| `bridges` | array of raw strings / [] | Bridges/0…n | Bridge |",
            "| `fallback_dirs` | array of raw strings / [] | FallbackDirs/0…n | FallbackDir |",
            "| `transports` | array of TransportSettings / builtin table | Transports/0…n | ClientTransportPlugin, ServerTransportPlugin |",
            "| `server_transport_options` | map of transport → raw options / obfs4 iat-mode=0 | ServerTransportOptions/<name> | ServerTransportOptions |",
            "| `hidden_services` | array of HiddenServiceSettings / [] | HiddenServices/0…n (name;version;intros;streams;enabled;ports) | HiddenServiceDir, HiddenServiceVersion, HiddenServicePort, HiddenServiceNumIntroductionPoints, HiddenServiceMaxStreams |",
            "| `templates` | map of ID → raw template string / {} | Templates/<timestamp> | — |",
            "| `exit_proxies` | array of ExitProxySettings / [] | ExitProxies/0…n (host,port,user,password,active) | — (local SOCKS5 chain) |",
            "| `main.sort_grid_data`, `main.sort_list_data` | raw ordering / empty uses DEFAULT_GRID_SORT_DATA / DEFAULT_MEMO_SORT_DATA | Main/SortGridData, SortListData | — |",
            "", "### Collection fields", "",
            "- `transports[]`: `names` (array of strings), `handler` (string), `kind` (client/server/both), `state` (auto/enabled/disabled), `params` (string), `params_enabled` (bool); Defaults.ini supplies defaults.",
            "- `hidden_services[]`: `name` (string), `version` (3 only), `introduction_points` (3, range 3..20), `max_streams` (0=unlimited, range 0..65535), `enabled` (true), `ports` (array).",
            "- `hidden_services[].ports[]`: `address` (127.0.0.1), `real_port` (80, 1..65535), `virtual_port` (80, 1..65535).",
            "- `exit_proxies[]`: `host` (empty), `port` (1080, 1..65535), `user`/`password` (empty), `active` (false; at most one active). Credentials are plaintext, not Delphi's reversible hex; saved files are private on Unix.",
            "", "## torrc-only / derived options", "",
            "These are not separate Settings.ini preferences; their values are derived from the schema, runtime paths, or existing torrc:",
            "`DataDirectory`, `GeoIPFile`, `GeoIPv6File`, `ClientOnionAuthDir`, `DisableNetwork`,",
            "`__OwningControllerProcess`, `MiddleNodes`, `HSLayer2Nodes`, `HSLayer3Nodes`,",
            "`BridgeRelay`, `ExitRelay`, `ReducedExitPolicy`, `ClientTransportPlugin`,",
            "`ServerTransportPlugin`, `ServerTransportListenAddr`, `HiddenServiceDir`,",
            "`HiddenServiceVersion`, `HiddenServicePort`, `HiddenServiceNumIntroductionPoints`,",
            "`HiddenServiceMaxStreams`, `CookieAuthentication`, `CookieAuthFile`, `Log`.",
            "Existing unrelated torrc options remain the responsibility of the comment-preserving torrc editor.",
            "", "### Every literal GetTorConfig/SetTorConfig/AddTorConfig option", "",
            "References are Main.pas line numbers. Calls at 6349–6814 are historical INI migration only.",
            "Dynamic writes are SOCKSPort/HTTPTunnelPort (SaveProxyPorts), ORPort (SetServerPort),",
            "and the SaveTor=true controls already marked in the table above.", "",
            "| torrc option | Delphi call sites |", "|---|---|"]
    doc += [f"| `{key}` | {', '.join(sites)} |" for key, sites in sorted(tor_options.items())]
    doc += [
            "", "## Removed migration-only INI keys", "",
            "Only used in UpdateConfigVersion; intentionally not part of the new TOML format:", ""]
    doc += [f"- `{section}/{key}`" for section, key in sorted(legacy - set(entries))]
    (ROOT / "docs/SETTINGS_MAP.md").write_text("\n".join(doc) + "\n", encoding="utf-8")


def generate_defaults(defaults):
    lines = ["# Generated from Defaults.ini by tools/gen_settings.py."]
    bridges = defaultdict(list)
    for key, value in defaults["Bridges"]:
        bridges[key].append(value)
    lines += ["fallback_dirs = " + q([v for _, v in defaults["FallbackDirs"]]), "", "[bridges]"]
    lines += [f"{q(k)} = {q(v)}" for k, v in bridges.items()]
    lines += ["", "[server_transport_options]"]
    lines += [f"{q(k)} = {q(v)}" for k, v in defaults["ServerTransportOptions"]]
    lines += ["", "[user_overrides]"]
    lines += [f"{snake(k)} = {q(v)}" for k, v in defaults["UserOverrides"]]
    for _, value in defaults["Transports"]:
        parts = value.split("|")
        lines += ["", "[[transports]]", "names = " + q(parts[0].split(",")),
                  "handler = " + q(parts[1]),
                  "kind = " + q(["client", "server", "both"][int(parts[2])]),
                  "state = " + q(["auto", "enabled", "disabled"][int(parts[3])]),
                  "params = " + q(parts[4] if len(parts) > 4 else ""),
                  "params_enabled = " + str(len(parts) > 5 and parts[5] == "1").lower()]
    result = "\n".join(lines) + "\n"
    import tomllib
    assert len(tomllib.loads(result)["transports"]) == len(defaults["Transports"])
    dest = ROOT / "assets/defaults"
    dest.mkdir(parents=True, exist_ok=True)
    (dest / "defaults.toml").write_text(result, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT.parent / "source")
    main(parser.parse_args().source)
