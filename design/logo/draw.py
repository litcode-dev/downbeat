"""Draws the Downbeat logo, a play button that points down: python3 design/logo/draw.py"""

from math import sqrt
from pathlib import Path

HERE = Path(__file__).parent
GROUND, BLUE = "#181A1D", "#339CFF"
SIDE, CORNER = 236, 30  # of the triangle, before its corners are rounded


def triangle():
    """An equilateral triangle in a 256 square, a little low so it looks centred."""
    height = SIDE * sqrt(3) / 2
    top, tip = 128 - 0.42 * height, 128 + 0.58 * height
    left, right = 128 - SIDE / 2, 128 + SIDE / 2
    cut = CORNER * sqrt(3)  # from a corner to where its rounding starts
    dx, dy = cut / 2, cut * sqrt(3) / 2  # the same, along a slanted side
    arc = f"A{CORNER} {CORNER} 0 0 1"
    return (
        f"M{left + cut:.2f} {top:.2f}H{right - cut:.2f}"
        f"{arc} {right - dx:.2f} {top + dy:.2f}L{128 + dx:.2f} {tip - dy:.2f}"
        f"{arc} {128 - dx:.2f} {tip - dy:.2f}L{left + dx:.2f} {top + dy:.2f}"
        f"{arc} {left + cut:.2f} {top:.2f}Z"
    )


def write(name, size, body):
    (HERE / name).write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">\n'
        f"  <title>Downbeat</title>\n{body}</svg>\n"
    )


write("downbeat-mark.svg", 256, f'  <path d="{triangle()}"/>\n')
write(
    "downbeat-icon.svg",
    1024,
    f'  <rect x="100" y="100" width="824" height="824" rx="185" fill="{GROUND}"/>\n'
    f'  <path transform="translate(204.8 204.8) scale(2.4)" fill="{BLUE}" d="{triangle()}"/>\n',
)
