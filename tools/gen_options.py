#!/usr/bin/env python3
"""Generate crates/tcp-gui/src/ui/options/spec.rs: one entry per program setting with the
Options tab, group box, widget kind, range/choices and Delphi string IDs for its label and
combobox items. Sources: Main.dfm (layout), Languages.pas (string IDs), docs/SETTINGS_MAP.md.

Usage: python3 tools/gen_options.py --source <checkout>/source
"""
import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TABS = {
    "tsMain": "General", "tsNetwork": "Network", "tsFilter": "Filter", "tsServer": "Server",
    "tsHs": "HiddenServices", "tsLists": "Lists", "tsOther": "Other",
}


def parse_dfm(text):
    controls = {}
    stack = []
    current = None
    for line in text.splitlines():
        m = re.match(r"^(\s*)(?:object|inherited) (\w+): (\w+)", line)
        if m:
            depth = len(m.group(1)) // 2
            stack = stack[:depth]
            current = {"name": m.group(2), "type": m.group(3), "parents": [s["name"] for s in stack],
                       "left": 0, "top": 0, "abs_top": 0}
            controls[current["name"]] = current
            stack.append(current)
            continue
        m = re.match(r"^\s*(Left|Top) = (-?\d+)", line)
        if m and stack:
            stack[-1][m.group(1).lower()] = int(m.group(2))
        if re.match(r"^\s*end$", line) and stack:
            stack.pop()
    for c in controls.values():
        top = c["top"]
        left = c["left"]
        for p in c["parents"]:
            if p in controls and not p.startswith(("ts", "pg")):
                top += controls[p]["top"]
                left += controls[p]["left"]
        c["abs_top"], c["abs_left"] = top, left
    return controls


def parse_languages(text):
    captions, lists = {}, {}
    for m in re.finditer(r"Tcp\.(\w+)\.(?:Caption|TextHint)\s*:=\s*(?:Load|TransStr)\('(\d+)'", text):
        captions.setdefault(m.group(1), m.group(2))
    for m in re.finditer(r"LoadList\(Tcp\.(\w+),\s*'(\d+)'", text):
        lists.setdefault(m.group(1), m.group(2))
    return captions, lists


def parse_map(text):
    rows = []
    for line in text.splitlines():
        if not line.startswith("| `"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 6:
            continue
        path = cells[0].strip("`")
        ty = cells[1].strip("`")
        rng = cells[3]
        delphi = cells[4]
        m = re.search(r"\((\w+)\)", delphi)
        control = m.group(1) if m else None
        rows.append((path, ty, rng, control))
    return rows


def rust_str(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--source", required=True)
    args = ap.parse_args()
    src = Path(args.source)
    controls = parse_dfm((src / "Main.dfm").read_text(encoding="utf-8-sig", errors="replace"))
    captions, lists = parse_languages((src / "Languages.pas").read_text(encoding="utf-8-sig"))
    rows = parse_map((ROOT / "docs" / "SETTINGS_MAP.md").read_text(encoding="utf-8"))

    entries = []
    for path, ty, rng, control in rows:
        if control and control not in controls:
            # Case-insensitive match (SETTINGS_MAP keeps Delphi's identifier spelling).
            control = next((n for n in controls if n.lower() == control.lower()), control)
        if not control or control not in controls:
            continue
        c = controls[control]
        tab = next((TABS[p] for p in c["parents"] if p in TABS), None)
        if tab is None:
            continue
        group = next((p for p in reversed(c["parents"]) if p.startswith("gb")), "")
        group_id = captions.get(group, "")
        base = re.sub(r"^(ud|ed|cbx|cb|me|sb|rb)", "", control)
        label_id = OVERRIDES.get(control) or captions.get(control, "")
        if control in OVERRIDES:
            pass
        elif not label_id or control.startswith(("ud", "ed", "cbx", "me")):
            label_id = captions.get("lb" + base, label_id)
        if not label_id and control not in OVERRIDES:
            # nearest caption-bearing label to the left on the same row
            best = None
            for other in controls.values():
                if other["type"] != "TLabel" or other["name"] not in captions:
                    continue
                if other["parents"] != c["parents"]:
                    continue
                if abs(other["abs_top"] - c["abs_top"]) <= 8 and other["abs_left"] < c["abs_left"]:
                    if best is None or other["abs_left"] > best["abs_left"]:
                        best = other
            if best:
                label_id = captions[best["name"]]
        if ty == "bool":
            kind = "Kind::Bool"
        elif ty == "i64":
            m = re.match(r"(-?\d+)\.\.(-?\d+)", rng)
            lo, hi = (m.group(1), m.group(2)) if m else ("i64::MIN", "i64::MAX")
            kind = f"Kind::Int {{ min: {lo}, max: {hi} }}"
        elif ty == "String":
            kind = "Kind::Multiline" if control.startswith("me") else "Kind::Text"
        elif ty == "SettingMask":
            continue
        else:
            choices = [x.strip() for x in rng.split(",") if x.strip() and x.strip() != "—"]
            if not choices:
                continue
            list_id = lists.get(control, "")
            kind = "Kind::Choice { list_id: %s, choices: &[%s] }" % (
                rust_str(list_id), ", ".join(rust_str(x) for x in choices))
        entries.append((TABS_ORDER.index(tab), c["abs_top"], c["abs_left"], tab, group, group_id,
                        path, kind, label_id, control))

    entries.sort(key=lambda e: (e[0], e[1], e[2]))
    out = ["// @generated by tools/gen_options.py from Main.dfm, Languages.pas and docs/SETTINGS_MAP.md.",
           "// Do not edit by hand.", "", "use super::spec_types::*;", "",
           "pub const FIELDS: &[Field] = &["]
    for _, top, left, tab, group, group_id, path, kind, label_id, control in entries:
        out.append(
            f"    Field {{ tab: Tab::{tab}, group: {rust_str(group)}, group_id: {rust_str(group_id)}, "
            f"path: {rust_str(path)}, kind: {kind}, label_id: {rust_str(label_id)}, control: {rust_str(control)} }},")
    out.append("];")
    dest = ROOT / "crates" / "tcp-gui" / "src" / "ui" / "options" / "spec.rs"
    dest.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{len(entries)} fields -> {dest}")


# Controls whose label cannot be derived from Languages.pas: Delphi string IDs where one
# fits, otherwise port-only `gui.*` IDs (Russian texts live in tcp-gui's i18n shim).
OVERRIDES = {
    "cbxAuthMethod": "128",
    "cbUseSOCKS": "225",
    "cbxSOCKSHost": "gui.host",
    "udSOCKSPort": "153",
    "cbUseHTTPTunnel": "593",
    "cbxHTTPTunnelHost": "gui.host",
    "udHTTPTunnelPort": "153",
    "cbxExitChainHost": "gui.host",
    "udExitChainPort": "153",
    "cbxBridgesList": "gui.bridges.list",
    "cbxExitPolicyType": "gui.exit_policy",
    "udAutoSelEntryCount": "gui.entry",
    "udAutoSelMiddleCount": "gui.middle",
    "udAutoSelExitCount": "gui.exit",
    "udAutoSelFallbackDirCount": "gui.fallback_dirs",
    "sbAutoSelUniqueByNodeType": "gui.unique_by_type",
    "sbBridgesFileReadOnly": "gui.read_only",
}

TABS_ORDER = ["General", "Network", "Filter", "Server", "HiddenServices", "Lists", "Other"]

if __name__ == "__main__":
    main()
