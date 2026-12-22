"""Draws every logo file in svg/. Then `npm run render` turns them into png/ and web/.

Run: python3 design/logo/build.py
"""

from pathlib import Path

ROOT = Path(__file__).parent
BLACK, WHITE, LIME = "#0A0A0A", "#FAFAFA", "#C6F432"
FAIL, DIM, LINE = "#FF6369", "#8A8A8A", "#2A2A2A"
FONT = 'font-family="DejaVu Sans Mono, monospace"'

# The bull is the empty space in a discus, the one Milo stood on and nobody could move him from.
SYMBOL = (
    "M54 222.4A120 120 0 1 1 202 222.4V132A56 56 0 0 0 196 46A50 50 0 0 1 146 96H110"
    "A50 50 0 0 1 60 46A56 56 0 0 0 54 132Z"
    "M92 242.5V154L111 204H145L164 154V242.5A120 120 0 0 1 92 242.5Z"
)

# Up to 24 px. The horns sit deeper, so the rim around them stays at least one pixel wide.
SYMBOL_SMALL = (
    "M58 225.5A120 120 0 1 1 198 225.5V136A50 50 0 0 0 188 58A44 44 0 0 1 144 102H112"
    "A44 44 0 0 1 68 58A50 50 0 0 0 58 136Z"
    "M98 244.2V156L114 208H142L158 156V244.2A120 120 0 0 1 98 244.2Z"
)

STEM, BASE = 19, 176


def stem(x, top):
    return f"M{x} {top}h{STEM}V{BASE}h{-STEM}Z"


def arch(x, width):
    """The curve and right leg of an m or n. `x` is the left edge of its left stem."""
    outer = width / 2
    inner = outer - STEM
    y = 87 + outer  # One unit above the stems, because round tops look shorter.
    return (
        f"M{x} {y}A{outer} {outer} 0 0 1 {x + width} {y}V{BASE}h{-STEM}V{y}"
        f"A{inner} {inner} 0 0 0 {x + STEM} {y}Z"
    )


def ring(x, outer):
    inner = outer - STEM
    y = 132
    return (
        f"M{x} {y}a{outer} {outer} 0 0 1 {2 * outer} 0a{outer} {outer} 0 0 1 {-2 * outer} 0Z"
        f"M{x + STEM} {y}a{inner} {inner} 0 0 0 {2 * inner} 0a{inner} {inner} 0 0 0 {-2 * inner} 0Z"
    )


WORD_WIDTH = 423
WORD = (
    stem(0, 88) + arch(0, 75) + arch(56, 75)
    + stem(155, 88) + f"M155 50h{STEM}v{STEM}h{-STEM}Z"
    + stem(198, 48)
    + ring(235, 45.5)
    + stem(344, 88) + arch(344, 79)
)


def path(d, color):
    return f'<path fill="{color}" d="{d}"/>'


def place(body, x, y, scale=1):
    return f'<g transform="translate({x} {y}) scale({scale})">{body}</g>'


def rect(x, y, w, h, color, radius=0, stroke=None):
    line = f' stroke="{stroke}"' if stroke else ""
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{radius}" fill="{color}"{line}/>'


def horizontal(mark, text):
    return path(SYMBOL, mark) + place(path(WORD, text), 296, 0)


def stacked(mark, text):
    return place(path(SYMBOL, mark), 84, 0) + place(path(WORD, text), 0, 236)


def app_icon(ground, mark, radius=0):
    return rect(0, 0, 256, 256, ground, radius) + place(path(SYMBOL, mark), 41, 41, 0.68)


def favicon():
    return rect(0, 0, 256, 256, BLACK, 56) + place(path(SYMBOL_SMALL, LIME), 15.4, 15.4, 0.88)


def text(x, y, size, spans):
    body = "".join(f'<tspan fill="{color}">{value}</tspan>' for value, color in spans)
    return f'<text x="{x}" y="{y}" {FONT} font-size="{size}" xml:space="preserve">{body}</text>'


def terminal():
    rows = [
        [("$ ", DIM), ("milon", WHITE)],
        [("✓ ", LIME), ("src/pet.test.ts ", WHITE), ("12 tests 41ms", DIM)],
        [("✗ ", FAIL), ("src/agenda.test.ts ", WHITE), ("3 tests 87ms", DIM)],
        [("- ", DIM), ("src/vacina.test.ts ", WHITE), ("1 test 9ms", DIM)],
    ]
    return rect(0, 0, 640, 260, "#141414", 14, LINE) + "".join(
        text(36, 66 + i * 50, 23, row) for i, row in enumerate(rows)
    )


def readme():
    bars = [(0, 420), (34, 360), (68, 470), (102, 300)]
    return (
        rect(0, 0, 640, 420, WHITE, 14)
        + place(horizontal(BLACK, BLACK), 200, 50, 0.33)
        + "".join(rect(60, 190 + y, w, 14, "#D8D8D8", 7) for y, w in bars)
        + rect(60, 350, 520, 40, "#EDEDED", 8)
        + text(76, 377, 19, [("milon", BLACK)])
    )


def board():
    """One image that shows the identity in use."""
    return (
        rect(0, 0, 1600, 1500, BLACK)
        + rect(800, 0, 800, 500, LIME)
        + rect(0, 500, 800, 500, "#161616")
        + rect(800, 500, 800, 500, "#E4E4E4")
        + rect(800, 1000, 800, 500, LIME)
        + place(path(SYMBOL, LIME), 240, 90, 1.25)
        + place(horizontal(BLACK, BLACK), 912, 160, 0.8)
        + place(terminal(), 80, 620)
        + place(readme(), 880, 540)
        + place(app_icon(BLACK, LIME, 58), 90, 1140, 0.86)
        + place(app_icon(LIME, BLACK, 58), 340, 1140, 0.86)
        + place(app_icon(WHITE, BLACK, 58), 590, 1140, 0.5)
        + place(favicon(), 590, 1300, 0.1875)
        + place(favicon(), 656, 1316, 0.125)
        + place(favicon(), 706, 1332, 0.0625)
        + place(stacked(BLACK, BLACK), 1031, 1081, 0.8)
    )


def social():
    """GitHub social preview, 1280 x 640."""
    return rect(0, 0, 1280, 640, BLACK) + place(horizontal(LIME, WHITE), 239, 171, 1.115)


FILES = {
    "symbol-black": (256, 256, path(SYMBOL, BLACK)),
    "symbol-white": (256, 256, path(SYMBOL, WHITE)),
    "symbol-lime": (256, 256, path(SYMBOL, LIME)),
    "symbol-small-black": (256, 256, path(SYMBOL_SMALL, BLACK)),
    "symbol-small-white": (256, 256, path(SYMBOL_SMALL, WHITE)),
    "symbol-small-lime": (256, 256, path(SYMBOL_SMALL, LIME)),
    "wordmark-black": (WORD_WIDTH, 256, path(WORD, BLACK)),
    "wordmark-white": (WORD_WIDTH, 256, path(WORD, WHITE)),
    "horizontal-black": (727, 256, horizontal(BLACK, BLACK)),
    "horizontal-white": (727, 256, horizontal(WHITE, WHITE)),
    "horizontal-on-dark": (727, 256, horizontal(LIME, WHITE)),
    "stacked-black": (WORD_WIDTH, 420, stacked(BLACK, BLACK)),
    "stacked-white": (WORD_WIDTH, 420, stacked(WHITE, WHITE)),
    "stacked-on-dark": (WORD_WIDTH, 420, stacked(LIME, WHITE)),
    "app-icon": (256, 256, app_icon(BLACK, LIME)),
    "favicon": (256, 256, favicon()),
    "social": (1280, 640, social()),
    "board": (1600, 1500, board()),
}

(ROOT / "svg").mkdir(exist_ok=True)
for name, (width, height, body) in FILES.items():
    (ROOT / "svg" / f"{name}.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}">'
        f"<title>milon</title>{body}</svg>\n"
    )
