"""Draws the Downbeat logo: python3 design/logo/draw.py

One strong beat and the three weaker ones after it, together a D.
"""

from math import asin, cos, degrees, pi, sin, sqrt
from pathlib import Path

HERE = Path(__file__).parent
GROUND, BEAT, REST = "#202328", "#339CFF", "#E5EBF2"

TOP, BOTTOM = 28, 228
BAR = (34, 90)  # left and right edge of the strong beat
CENTRE = 128  # of the curve, vertically
OUTER = (BOTTOM - TOP) / 2


def n(x):
    return f"{x:.2f}".rstrip("0").rstrip(".")


def pt(x, y):
    return f"{n(x)} {n(y)}"


class Curve:
    """The weaker beats: a half ring, with short straight ends towards the strong beat."""

    def __init__(self, weight, gap, straight, corner, pieces):
        self.gap, self.corner = gap, corner
        self.left = BAR[1] + gap
        self.x = self.left + straight
        self.inner = OUTER - weight
        if pieces == 1:
            self.path = self.end(None)
        else:
            # Where to cut, as an angle from the horizontal, so all three pieces are equally long.
            middle = OUTER - weight / 2
            end = (pi - (straight + gap / 2) / middle) / 3
            cut = pi / 2 - end
            self.path = self.end(cut) + self.piece(cut) + self.end(cut, flip=True)

    def corner_at(self, radius, cut, side, inside):
        """A rounded corner of a ring at a cut: its points on the ring and on the cut."""
        r = radius + self.corner if inside else radius - self.corner
        off = self.gap / 2 + self.corner
        angle = cut + side * asin(off / r)
        along = sqrt(r * r - off * off)
        across = side * self.gap / 2
        ring = (self.x + radius * cos(angle), CENTRE - radius * sin(angle))
        edge = (
            self.x + along * cos(cut) - across * sin(cut),
            CENTRE - along * sin(cut) - across * cos(cut),
        )
        return ring, edge

    def piece(self, cut):
        """The middle piece, between the cuts above and below."""
        ro, eo = self.corner_at(OUTER, cut, -1, False)
        ri, ei = self.corner_at(self.inner, cut, -1, True)
        down = lambda p: (p[0], 2 * CENTRE - p[1])
        c, o, i = n(self.corner), n(OUTER), n(self.inner)
        return (
            f"M{pt(*ro)}A{o} {o} 0 0 1 {pt(*down(ro))}"
            f"A{c} {c} 0 0 1 {pt(*down(eo))}L{pt(*down(ei))}A{c} {c} 0 0 1 {pt(*down(ri))}"
            f"A{i} {i} 0 0 0 {pt(*ri)}A{c} {c} 0 0 1 {pt(*ei)}L{pt(*eo)}A{c} {c} 0 0 1 {pt(*ro)}Z"
        )

    def end(self, cut, flip=False):
        """The upper piece, up to the cut, or the whole curve if there's none."""
        c, o, i = n(self.corner), n(OUTER), n(self.inner)
        y = (lambda v: 2 * CENTRE - v) if flip else (lambda v: v)
        s, u = (0, 1) if flip else (1, 0)
        top, low = TOP, CENTRE - self.inner
        k = self.corner
        out = f"M{pt(self.left + k, y(top))}H{n(self.x)}"
        if cut is None:
            out += f"A{o} {o} 0 0 1 {pt(self.x, BOTTOM)}H{n(self.left + k)}"
            out += f"A{c} {c} 0 0 1 {pt(self.left, BOTTOM - k)}V{n(CENTRE + self.inner + k)}"
            out += f"A{c} {c} 0 0 1 {pt(self.left + k, CENTRE + self.inner)}H{n(self.x)}"
            out += f"A{i} {i} 0 0 0 {pt(self.x, low)}"
        else:
            ro, eo = self.corner_at(OUTER, cut, 1, False)
            ri, ei = self.corner_at(self.inner, cut, 1, True)
            f = lambda p: pt(p[0], y(p[1]))
            out += f"A{o} {o} 0 0 {s} {f(ro)}A{c} {c} 0 0 {s} {f(eo)}L{f(ei)}"
            out += f"A{c} {c} 0 0 {s} {f(ri)}A{i} {i} 0 0 {u} {pt(self.x, y(low))}"
        out += f"H{n(self.left + k)}A{c} {c} 0 0 {s} {pt(self.left, y(low - k))}"
        return out + f"V{n(y(top + k))}A{c} {c} 0 0 {s} {pt(self.left + k, y(top))}Z"


def write(name, curve, scale):
    left, right = BAR
    corner = curve.corner
    bar = (
        f'x="{left}" y="{TOP}" width="{right - left}" height="{BOTTOM - TOP}" rx="{n(corner)}"'
    )
    edge = curve.x + OUTER
    shift = (left + edge) / 2 - 128  # centres the whole mark
    (HERE / f"{name}-mark.svg").write_text(
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256">\n'
        "  <title>Downbeat</title>\n"
        f'  <g transform="translate({n(-shift)} 0)">\n'
        f"    <rect {bar}/>\n"
        f'    <path d="{curve.path}"/>\n'
        "  </g>\n</svg>\n"
    )
    x, y = 512 - (128 + shift) * scale, 512 - 128 * scale
    (HERE / f"{name}-icon.svg").write_text(
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">\n'
        "  <title>Downbeat</title>\n"
        f'  <rect x="100" y="100" width="824" height="824" rx="185" fill="{GROUND}"/>\n'
        f'  <g transform="translate({pt(x, y)}) scale({n(scale)})">\n'
        f'    <rect fill="{BEAT}" {bar}/>\n'
        f'    <path fill="{REST}" d="{curve.path}"/>\n'
        "  </g>\n</svg>\n"
    )


write("downbeat", Curve(weight=42, gap=18, straight=16, corner=9, pieces=3), 2.6)
# For 32 pixels and less, where the cuts would blur: a single curve, drawn larger.
write("downbeat-small", Curve(weight=46, gap=24, straight=10, corner=9, pieces=1), 3)
