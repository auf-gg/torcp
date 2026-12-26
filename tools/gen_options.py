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
                       "left": 0, "top": 0, "width": 0, "height": 13, "right": False}
            controls[current["name"]] = current
            stack.append(current)
            continue
        if re.match(r"^\s*Alignment = taRightJustify", line) and stack:
            stack[-1]["right"] = True
        m = re.match(r"^\s*(Left|Top|Width|Height) = (-?\d+)", line)
        if m and stack:
            stack[-1][m.group(1).lower()] = int(m.group(2))
        if re.match(r"^\s*end$", line) and stack:
            stack.pop()
    for c in controls.values():
        top = c["top"]
        left = c["left"]
        for p in c["parents"]:
            if controls[p]["type"] == "TGroupBox":
                top += controls[p]["top"]
                left += controls[p]["left"]
        c["abs_top"], c["abs_left"] = top, left
    return controls


def parse_languages(text):
    captions, lists, hints = {}, {}, {}
    for m in re.finditer(r"Tcp\.(\w+)\.(?:Caption|TextHint)\s*:=\s*(?:Load|TransStr)\('(\d+)'", text):
        captions.setdefault(m.group(1), m.group(2))
    for m in re.finditer(r"LoadList\(Tcp\.(\w+),\s*'(\d+)'", text):
        lists.setdefault(m.group(1), m.group(2))
    for m in re.finditer(r"Tcp\.(\w+)\.TextHint(?:\.Text)?\s*:=\s*(?:Load|TransStr)\('(\d+)'", text):
        hints.setdefault(m.group(1), m.group(2))
    return captions, lists, hints


# Unit labels next to a TUpDown (lbSeconds1, lbSpeed4...) and the unit each name stands for.
UNIT_LABEL = re.compile(r"^lb(Seconds|Miliseconds|Hours|Count|SizeMb|Speed)(\d*)$")
UNITS = {"Seconds": "Seconds", "Miliseconds": "Milliseconds", "Hours": "Hours", "Count": "Count",
         "SizeMb": "MiB"}
# lbSpeed1/2/4 read Prefixes[1] + '/s' (KiB/s), lbSpeed3/5 Prefixes[2] + '/s' (MiB/s).
SPEED_UNITS = {"1": "KiBps", "2": "KiBps", "4": "KiBps", "3": "MiBps", "5": "MiBps"}


def unit_of(name):
    """The unit a label such as lbSeconds1 shows, or None for any other label."""
    m = UNIT_LABEL.match(name)
    if not m:
        return None
    kind, number = m.groups()
    return SPEED_UNITS.get(number, "KiBps") if kind == "Speed" else UNITS[kind]


def bounds(c):
    return c["abs_left"], c["abs_top"], c["width"], c["height"]


def field_bounds(controls, control):
    """The place of a field; a number is a TEdit with its TUpDown on the right."""
    c = controls[control]
    edit = controls.get("ed" + control[2:]) if c["type"] == "TUpDown" else None
    if not edit:
        return bounds(c)
    return edit["abs_left"], edit["abs_top"], c["abs_left"] + c["width"] - edit["abs_left"], edit["height"]


def label_field(label, controls, placed):
    """The settings path of the field a label belongs to: the next one on its row, or the one
    right before a unit. Empty when the label stands alone."""
    best = None
    for path, control, (left, top, width, height) in placed:
        if controls[control]["parents"] != label["parents"] or controls[control]["type"] == "TCheckBox":
            continue
        if abs(top + height / 2 - label["abs_top"] - 6.5) > 7:
            continue
        gap = (label["abs_left"] - left - width if unit_of(label["name"])
               else left - label["abs_left"] - label["width"])
        if 0 <= gap <= 12 and (best is None or gap < best[0]):
            best = (gap, path)
    return best[1] if best else ""


def rust_bounds(b):
    return "Bounds::new(%d, %d, %d, %d)" % tuple(b)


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
    captions, lists, hints = parse_languages((src / "Languages.pas").read_text(encoding="utf-8-sig"))
    rows = parse_map((ROOT / "docs" / "SETTINGS_MAP.md").read_text(encoding="utf-8"))

    entries = []
    for path, ty, rng, control in rows:
        control = control or EXTRA_CONTROLS.get(path)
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
        group_left = controls[group]["abs_left"] if group else 0
        group_top = controls[group]["abs_top"] if group else 0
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
        hint_id = hints.get(control) or hints.get("ed" + base, "")
        entries.append((TABS_ORDER.index(tab), group_left, group_top, c["abs_top"], c["abs_left"], tab,
                        path, kind, label_id, control, field_bounds(controls, control), hint_id))

    # The order is the keyboard focus order: group by group, then row by row.
    entries.sort(key=lambda e: e[:5])
    out = ["// @generated by tools/gen_options.py from Main.dfm, Languages.pas and docs/SETTINGS_MAP.md.",
           "// Do not edit by hand.", "", "use super::spec_types::*;", "",
           "pub const FIELDS: &[Field] = &["]
    for *_, tab, path, kind, label_id, control, place, hint_id in entries:
        out.append(
            f"    Field {{ tab: Tab::{tab}, path: {rust_str(path)}, kind: {kind}, label_id: {rust_str(label_id)}, "
            f"control: {rust_str(control)}, bounds: {rust_bounds(place)}, hint_id: {rust_str(hint_id)} }},")
    out += ["];", "", "pub const GROUPS: &[Group] = &["]

    tab_of = lambda c: next((TABS[p] for p in c["parents"] if p in TABS), None)
    placed = [(e[6], e[9], e[10]) for e in entries]
    used = {control for _, control, _ in placed}
    used |= {"ed" + control[2:] for control in used if control.startswith("ud")}
    labels, places = [], []
    for name, c in controls.items():
        tab = tab_of(c)
        if tab is None or name in used:
            continue
        if c["type"] == "TGroupBox":
            out.append(f"    Group {{ tab: Tab::{tab}, title_id: {rust_str(captions.get(name, ''))}, "
                       f"bounds: {rust_bounds(bounds(c))} }},")
            continue
        unit = unit_of(name)
        if c["type"] == "TLabel" and name not in SPECIAL_LABELS and (unit or name in captions):
            text = f"Text::Unit(Unit::{unit})" if unit else f"Text::Id({rust_str(captions[name])})"
            labels.append(
                f"    Label {{ tab: Tab::{tab}, text: {text}, right: {str(c['right']).lower()}, "
                f"field: {rust_str(label_field(c, controls, placed))}, bounds: {rust_bounds(bounds(c))} }},")
        elif not (name.startswith("ed") and "ud" + name[2:] in controls):
            place = field_bounds(controls, name)
            places.append(f"    pub const {const_name(name)}: Bounds = {rust_bounds(place)};")
    out += ["];", "", "pub const LABELS: &[Label] = &[", *labels, "];", "",
            "/// Controls that are not a plain field: lists, grids, buttons and counters.",
            "#[allow(dead_code)]", "pub mod place {", "    use super::Bounds;", "", *places, "}"]
    dest = ROOT / "crates" / "tcp-gui" / "src" / "ui" / "options" / "spec.rs"
    dest.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{len(entries)} fields, {len(labels)} labels -> {dest}")


def const_name(name):
    """sgHsPorts -> SG_HS_PORTS."""
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name).upper()


# Labels whose caption depends on the state; the page draws them itself.
SPECIAL_LABELS = {"lbCreateProfile", "lbTotalMyFamily", "lbTotalHosts", "lbTotalNodesList"}

# Controls whose label cannot be derived from Languages.pas: Delphi string IDs where one
# fits, "=" and the text for a caption Main.dfm does not translate, otherwise port-only `gui.*` IDs (Russian texts live in tcp-gui's i18n shim).
OVERRIDES = {
    "cbxAuthMethod": "128",
    "cbUseSOCKS": "=SOCKS",
    "cbxSOCKSHost": "gui.host",
    "udSOCKSPort": "153",
    "cbUseHTTPTunnel": "=HTTP",
    "cbxHTTPTunnelHost": "gui.host",
    "udHTTPTunnelPort": "153",
    "cbxExitChainHost": "gui.host",
    "udExitChainPort": "153",
    "cbxBridgesList": "gui.bridges.list",
    "cbxExitPolicyType": "170",
    "udAutoSelEntryCount": "288",
    "udAutoSelMiddleCount": "289",
    "udAutoSelExitCount": "290",
    "udAutoSelFallbackDirCount": "652",
    "sbAutoSelUniqueByNodeType": "gui.unique_by_type",
    "sbBridgesFileReadOnly": "696",
}

# Settings that SETTINGS_MAP lists without a control.
EXTRA_CONTROLS = {
    "main.control_password": "edControlPassword",
    "network.bridges_file_name": "edBridgesFile",
    "lists.track_host_exits": "meTrackHostExits",
    "server.custom_exit_policy": "meExitPolicy",
    "server.my_family": "meMyFamily",
}

TABS_ORDER = ["General", "Network", "Filter", "Server", "HiddenServices", "Lists", "Other"]

if __name__ == "__main__":
    main()
