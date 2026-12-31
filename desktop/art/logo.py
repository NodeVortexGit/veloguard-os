#!/usr/bin/env python3
"""logo.py FONT.otf OUTDIR — VeloGuardOS's logo as vectors, after the drawn one
on the default wallpaper: the shield (blue left, orange right), its V, the AI
hexagon.

  veloguard.svg             the emblem alone
  veloguard-text-dark.svg   emblem and name side by side, for a dark background

and into the two login screens under desktop/login/, which draw the network
themselves so that it can light up:

  shield-left.png, shield-right.png   the shield without its network, cut at
                                      x = 0 (rsvg-convert renders them)

(GNOME's names for them: /etc/os-release says LOGO=veloguard, and its About page
looks for these; its login screen is told by 99_veloguard.gschema.override.)

The name is outlines, not text (Inter Display Bold, SIL OFL): it looks the same
wherever it's drawn. Needs fonttools and rsvg-convert; run it again only to
change the logo.
(c) VeloGuardOS — IVELINYTBG1
"""
import math
import subprocess
import sys
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

LOGIN_SCREENS = ("sddm/veloguard", "gnome/veloguard-login@veloguardos")
BLUE, ORANGE = ("#5fe3ff", "#1b9bff", "#0b5fd0"), ("#ffc04a", "#ff8a1c", "#f0560a")


def gradient(name, colors, x1, y1, x2, y2):
    stops = "".join(f'<stop offset="{i / (len(colors) - 1):g}" stop-color="{c}"/>' for i, c in enumerate(colors))
    return f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">{stops}</linearGradient>'


def half(s, side):
    """One half of the shield at scale s (1: the outer edge); side -1 left, 1 right."""
    p = lambda x, y: f"{side * x * s:.2f} {y * s:.2f}"
    return f"M{p(0, -104)}C{p(26, -82)} {p(58, -71)} {p(94, -69)}C{p(97, -5)} {p(76, 62)} {p(0, 108)}Z"


def shield():
    """The emblem without its network: the two shields, the V, the hexagon's ground."""
    v = lambda side: f"M{side * 72} -44L{side * 72} -18L0 86L0 52L{side * 50} -26Z"
    return (f'<path d="{half(1, -1)}" fill="url(#blue)"/><path d="{half(1, 1)}" fill="url(#orange)"/>'
            f'<path d="{half(.86, -1)}" fill="#0a1424"/><path d="{half(.86, 1)}" fill="#0d1a2e"/>'
            f'<path d="{v(-1)}" fill="url(#left)"/><path d="{v(1)}" fill="url(#right)"/>'
            f'<circle cx="0" cy="-18" r="41" fill="#0b1728"/>')


def emblem():
    node = [(46 * math.sin(math.radians(60 * i)), -18 - 46 * math.cos(math.radians(60 * i))) for i in range(6)]
    ring = "".join(f'<path d="M{a[0]:.2f} {a[1]:.2f}L{b[0]:.2f} {b[1]:.2f}"/>' for a, b in zip(node, node[1:] + node[:1]))
    rays = "".join(f'<path d="M{x * .74:.2f} {-18 + (y + 18) * .74:.2f}L{x * .36:.2f} {-18 + (y + 18) * .36:.2f}"/>' for x, y in node)
    dots = "".join(f'<circle cx="{x:.2f}" cy="{y:.2f}" r="7.2"/>' for x, y in node)
    return (shield() +
            f'<g fill="none" stroke="#fff" stroke-width="4.6" stroke-linecap="round">{ring}{rays}</g>'
            f'<g fill="#0b1728" stroke="#fff" stroke-width="4.6">{dots}</g><circle cx="0" cy="-18" r="9.5" fill="#fff"/>')


DEFS = (gradient("blue", BLUE, -90, -90, -10, 100) + gradient("orange", ORANGE, 10, -90, 90, 60)
        + gradient("left", (BLUE[1], ORANGE[1], ORANGE[0]), 0, -44, 0, 86) + gradient("right", (BLUE[0], ORANGE[1], ORANGE[2]), 0, -44, 0, 86))


def halves(out):
    """Each half 106 x 212 units (the shield's height), 1320 px high."""
    for side, x in (("left", -106), ("right", 0)):
        svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} -104 106 212" width="660" height="1320">'
               f"<defs>{DEFS}</defs>{shield()}</svg>")
        subprocess.run(["rsvg-convert", "-o", out / f"shield-{side}.png"], input=svg.encode(), check=True)


def words(font, size, parts):
    """The parts' outlines on one baseline at 0, kerned, and their width: [(path, fill)]."""
    glyphs, cmap, k = font.getGlyphSet(), font.getBestCmap(), size / font["head"].unitsPerEm
    x, out = 0.0, []
    for text, fill in parts:
        d = ""
        for ch in text:
            g = glyphs[cmap[ord(ch)]]
            pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
            g.draw(TransformPen(pen, (k, 0, 0, -k, x, 0)))
            d += pen.getCommands()
            x += g.width * k - size * .012
        out.append((d, fill))
    return out, x


def main(font_file, outdir):
    out = Path(outdir)
    login = Path(__file__).resolve().parent.parent / "login"
    for folder in LOGIN_SCREENS:
        halves(login / folder)
    head = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="{}" width="{}" height="{}"><title>VeloGuardOS</title>'
    (out / "veloguard.svg").write_text(head.format("-110 -110 220 224", 220, 224) + f"<defs>{DEFS}</defs>{emblem()}</svg>\n")
    parts, width = words(TTFont(font_file), 100, [("Velo", "url(#velo)"), ("Guard", "url(#guard)"), ("OS", "#f4f8fc")])
    name = "".join(f'<path d="{d}" fill="{f}"/>' for d, f in parts)
    defs = DEFS + gradient("velo", BLUE[:2], 0, -74, 0, 4) + gradient("guard", ORANGE[:2], 0, -74, 0, 4)
    w = 140 + width
    (out / "veloguard-text-dark.svg").write_text(
        head.format(f"0 0 {w:.0f} 128", f"{w / 2:.0f}", 64) + f'<defs>{defs}</defs><g transform="translate(60 62) scale(.56)">{emblem()}</g>'
        f'<g transform="translate(130 100)">{name}</g></svg>\n')


if __name__ == "__main__":
    main(*sys.argv[1:3])
