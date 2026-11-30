#!/usr/bin/env python3
"""Generate Tempest's Shear artwork or check the checked-in SVGs."""

import argparse
from pathlib import Path


OUTPUT = Path(__file__).resolve().parents[1] / "crates/tempest-ui/assets/brand"
MARK = (
    "M 8 16 H 40 C 48 16 54 13 60 7 L 57 19 C 55 25 50 28 43 28 H 38 "
    "C 34 28 32 30 30 35 L 22 55 H 9 L 18 34 C 19 31 21 29 23 28 H 4 Z"
)
OCHRE = "#8A6300"
LIGHT_INK = "#1A1F2B"
FONT_STACK = "system-ui, -apple-system, BlinkMacSystemFont, 'Helvetica Neue', Helvetica, Arial, sans-serif"

# The eight cubics meet the straight sides with zero curvature.
TILE = (
    "M 36 5 H 92 C 104 5 110 5 116.5 11.5 C 123 18 123 24 123 36 "
    "V 92 C 123 104 123 110 116.5 116.5 C 110 123 104 123 92 123 "
    "H 36 C 24 123 18 123 11.5 116.5 C 5 110 5 104 5 92 "
    "V 36 C 5 24 5 18 11.5 11.5 C 18 5 24 5 36 5 Z"
)
CANVAS = 1024
TILE_SIZE = 824
TILE_MIN = (CANVAS - TILE_SIZE) / 2
TILE_SCALE = TILE_SIZE / 118
# Move the draft mark half the distance from its area centroid to the tile centre.
MARK_X = TILE_MIN + (12.8 + 3.0 - 5) * TILE_SCALE
MARK_Y = TILE_MIN + (13.6 + 2.5 - 5) * TILE_SCALE
MARK_SCALE = 1.6 * TILE_SCALE


def svg(width, height, title, body):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}" role="img">\n'
        f"  <title>{title}</title>\n"
        f"{body}\n"
        "</svg>\n"
    ).encode("utf-8")


def glyph(fill, transform=""):
    placement = f' transform="{transform}"' if transform else ""
    return f'  <g fill="{fill}"{placement}>\n    <path d="{MARK}"/>\n  </g>'


def icon():
    tile_offset = TILE_MIN - 5 * TILE_SCALE
    tile_transform = f"translate({tile_offset:.8f} {tile_offset:.8f}) scale({TILE_SCALE:.8f})"
    mark_transform = f"translate({MARK_X:.8f} {MARK_Y:.8f}) scale({MARK_SCALE:.8f})"
    return svg(
        CANVAS, CANVAS, "Tempest Shear app icon",
        '  <defs>\n'
        '    <linearGradient id="tile" x1="0" x2="0" y1="0" y2="1" '
        'gradientUnits="objectBoundingBox">\n'
        '      <stop stop-color="#2B313D"/>\n'
        '      <stop offset="1" stop-color="#1C212A"/>\n'
        '    </linearGradient>\n'
        '  </defs>\n'
        f'  <path d="{TILE}" fill="url(#tile)" stroke="#465066" stroke-width="1.2" '
        f'transform="{tile_transform}"/>\n'
        f'{glyph("#F2D04B", mark_transform)}',
    )


def lockup():
    return svg(
        248, 64, "Tempest Shear wordmark lockup",
        f'{glyph(OCHRE, "translate(9.6 9.6) scale(.7)")}\n'
        f'  <text x="67" y="45" fill="{LIGHT_INK}" font-family="{FONT_STACK}" '
        'font-size="36" font-weight="600" letter-spacing="-.5">Tempest</text>',
    )


def mark_outline():
    """Flatten the mark's absolute SVG commands for the area and margin check."""
    tokens = iter(MARK.split())
    points = []
    for command in tokens:
        if command in ("M", "L"):
            points.append((float(next(tokens)), float(next(tokens))))
        elif command == "H":
            points.append((float(next(tokens)), points[-1][1]))
        elif command == "C":
            start = points[-1]
            controls = [(float(next(tokens)), float(next(tokens))) for _ in range(3)]
            for step in range(1, 65):
                t = step / 64
                u = 1 - t
                points.append(tuple(
                    u**3 * a + 3 * u**2 * t * b + 3 * u * t**2 * c + t**3 * d
                    for a, b, c, d in zip(start, *controls)
                ))
        elif command == "Z":
            points.append(points[0])
        else:
            raise ValueError(f"Unsupported mark command: {command}")
    return [(MARK_X + x * MARK_SCALE, MARK_Y + y * MARK_SCALE) for x, y in points]


def check_geometry():
    points = mark_outline()
    twice_area = first_moment_x = first_moment_y = 0.0
    for (x, y), (next_x, next_y) in zip(points, points[1:]):
        cross = x * next_y - next_x * y
        twice_area += cross
        first_moment_x += (x + next_x) * cross
        first_moment_y += (y + next_y) * cross
    cx, cy = (moment / (3 * twice_area) for moment in (first_moment_x, first_moment_y))
    xs, ys = zip(*points)
    left, top, right, bottom = min(xs), min(ys), max(xs), max(ys)
    print(f"Icon mark centroid ({cx:.2f}, {cy:.2f}), bounds ({left:.2f}, {top:.2f})–({right:.2f}, {bottom:.2f})")
    tile_max = TILE_MIN + TILE_SIZE
    margins = (left - TILE_MIN, top - TILE_MIN, tile_max - right, tile_max - bottom)
    return (
        max(abs(cx - CANVAS / 2), abs(cy - CANVAS / 2)) <= 0.03 * TILE_SIZE
        and min(margins) >= 0.09 * TILE_SIZE
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--output", type=Path, default=OUTPUT)
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    vectors = {
        "tempest-mark.svg": svg(64, 64, "Tempest Shear template", glyph("currentColor")),
        "tempest-mark-color.svg": svg(64, 64, "Tempest Shear mark", glyph(OCHRE)),
        "tempest-wordmark.svg": lockup(),
        "tempest-app-icon.svg": icon(),
    }
    if not args.check:
        args.output.mkdir(parents=True, exist_ok=True)
        for name, data in vectors.items():
            (args.output / name).write_bytes(data)
        return 0

    ok = check_geometry()
    if not ok:
        print("Icon mark centroid or margins are outside the approved grid")
    for name, data in vectors.items():
        path = OUTPUT / name
        if not path.is_file() or path.read_bytes() != data:
            print(f"Brand source differs: {path}")
            ok = False
    if ok:
        print("brand ok")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
