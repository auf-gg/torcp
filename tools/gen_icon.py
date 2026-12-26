#!/usr/bin/env python3
"""Draws the application icon: a shield with "tor" above "rs" and a glow from its centre.

    python3 tools/gen_icon.py

Writes crates/tcp-gui/assets/icons/shield-<state>.png (64x64) for the window and the tray,
shield.svg for the Linux packages, shield.ico for the Windows executable and proxy.png (20x20, white), the image of the Proxy
button. Needs rsvg-convert and ImageMagick.
"""

import pathlib
import subprocess

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/tcp-gui/assets/icons"

# Glow of each state: centre and edge colour.
STATES = {
    "stopped": ("#6b7280", "#374151"),
    "connecting": ("#fbbf24", "#92400e"),
    "running": ("#34e36f", "#0b6b2c"),
    "error": ("#ff5a4f", "#8a1111"),
}

SHIELD = "M32 1.5 L60 9.5 V31 C60 46.5 48.5 57.5 32 62.5 C15.5 57.5 4 46.5 4 31 V9.5 Z"

# Letters as strokes: no font is needed and they stay legible at 16 px.
LETTERS = """
<path d="M17 12.5 V25.5 Q17 29 21 29 M11.5 17.5 H21.5"/>
<ellipse cx="32" cy="23" rx="6" ry="6"/>
<path d="M44 29.5 V16.5 M44 22 Q45.5 17.5 51.5 17.5"/>
<path d="M22.5 50.5 V37.5 M22.5 43 Q24 38.5 30 38.5"/>
<path d="M43 39.5 Q40.5 38 38.5 38 Q34.6 38 34.6 40.7 Q34.6 43.2 38.7 43.9 Q43 44.7 43 47.4 Q43 50 38.8 50 Q36 50 34 48.5"/>
"""


# A globe with an arrow that leaves it.
PROXY = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
<g fill="none" stroke="#ffffff" stroke-width="1.6">
<path d="M14.6 6.1 A6.7 6.7 0 1 0 14.6 13.9"/>
<ellipse cx="8.2" cy="10" rx="2.9" ry="6.7"/><path d="M1.5 10 H18.6 M15.6 6.9 L18.7 10 L15.6 13.1"/>
</g></svg>"""


def svg(center: str, edge: str) -> str:
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<defs><radialGradient id="glow" gradientUnits="userSpaceOnUse" cx="32" cy="32" r="33">
<stop offset="0" stop-color="{center}"/><stop offset="0.55" stop-color="{edge}"/>
<stop offset="1" stop-color="#0b1220"/></radialGradient></defs>
<path d="{SHIELD}" fill="url(#glow)" stroke="{center}" stroke-width="3" stroke-linejoin="round"/>
<g fill="none" stroke="#ffffff" stroke-width="4.6" stroke-linecap="round" stroke-linejoin="round">{LETTERS}</g>
</svg>"""


def render(image: str, size: int) -> bytes:
    command = ["rsvg-convert", "-w", str(size), "-h", str(size)]
    return subprocess.run(command, input=image.encode(), capture_output=True, check=True).stdout


def main() -> None:
    for state, colors in STATES.items():
        (OUT / f"shield-{state}.png").write_bytes(render(svg(*colors), 64))
    (OUT / "shield.svg").write_text(svg(*STATES["running"]) + "\n")
    (OUT / "proxy.png").write_bytes(render(PROXY, 20))
    # The file icon has no state: the green shield of a working connection.
    command = ["magick", "png:-", "-define", "icon:auto-resize=256,64,48,32,24,16", str(OUT / "shield.ico")]
    subprocess.run(command, input=render(svg(*STATES["running"]), 256), check=True)


if __name__ == "__main__":
    main()
