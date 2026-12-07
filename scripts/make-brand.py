#!/usr/bin/env python3
"""Generate the four Fogbow Strata SVGs or check the checked-in artwork."""

import argparse
import math
from pathlib import Path


OUTPUT = Path(__file__).resolve().parents[1] / "crates/tempest-ui/assets/brand"
FONT_STACK = "system-ui, -apple-system, BlinkMacSystemFont, 'Helvetica Neue', Helvetica, Arial, sans-serif"
LIGHT_INK = "#1A1F2B"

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
BOW_X, BOW_Y = 32, 36
OUTER_RADIUS, INNER_RADIUS = 28, 18


def num(value):
    text = f"{round(value, 2):.2f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def pt(x, y):
    return f"{num(x)} {num(y)}"


def arc_to(cx, cy, radius, start, end):
    """Draw a semicircle with two cubic segments of 90 degrees each."""
    sweep = (end - start) / 2
    k = 4 / 3 * math.tan(math.radians(sweep) / 4)
    segments = []
    for index in range(2):
        a0 = math.radians(start + sweep * index)
        a1 = math.radians(start + sweep * (index + 1))
        p0 = (cx + radius * math.cos(a0), cy + radius * math.sin(a0))
        p3 = (cx + radius * math.cos(a1), cy + radius * math.sin(a1))
        c1 = (p0[0] - k * radius * math.sin(a0), p0[1] + k * radius * math.cos(a0))
        c2 = (p3[0] + k * radius * math.sin(a1), p3[1] - k * radius * math.cos(a1))
        segments.append(f"C {pt(*c1)} {pt(*c2)} {pt(*p3)}")
    return " ".join(segments)


def mist_band(left, top, right, bottom):
    radius = (bottom - top) / 2
    return " ".join([
        f"M {pt(left + radius, top)} L {pt(right - radius, top)}",
        arc_to(right - radius, top + radius, radius, 270, 450),
        f"L {pt(left + radius, bottom)}",
        arc_to(left + radius, top + radius, radius, 90, 270),
        "Z",
    ])


def strata():
    bow = " ".join([
        f"M {pt(BOW_X - OUTER_RADIUS, BOW_Y)}",
        arc_to(BOW_X, BOW_Y, OUTER_RADIUS, 180, 360),
        f"L {pt(BOW_X + INNER_RADIUS, BOW_Y)}",
        arc_to(BOW_X, BOW_Y, INNER_RADIUS, 360, 180),
        "Z",
    ])
    return bow, mist_band(4, 40, 46, 48), mist_band(18, 52, 60, 60)


def svg(width, height, title, body):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}" role="img">\n'
        f"  <title>{title}</title>\n"
        f"{body}\n"
        "</svg>\n"
    ).encode("utf-8")


def bow_gradient(inside, middle, outside):
    inner_at = INNER_RADIUS / OUTER_RADIUS
    mid_at = (INNER_RADIUS + OUTER_RADIUS) / 2 / OUTER_RADIUS
    return (
        f'    <radialGradient id="bow" cx="{BOW_X}" cy="{BOW_Y}" r="{OUTER_RADIUS}" '
        'gradientUnits="userSpaceOnUse">\n'
        f'      <stop offset="{num(inner_at)}" stop-color="{inside}"/>\n'
        f'      <stop offset="{num(mid_at)}" stop-color="{middle}"/>\n'
        f'      <stop offset="1" stop-color="{outside}"/>\n'
        "    </radialGradient>\n"
    )


def template(paths):
    body = "\n".join(f'    <path d="{path}"/>' for path in paths)
    return f'  <g fill="currentColor">\n{body}\n  </g>'


def coloured(paths, mist_colours, transform=""):
    placement = f' transform="{transform}"' if transform else ""
    body = "\n".join(
        f'    <path fill="{colour}" d="{path}"/>'
        for path, colour in zip(paths, ("url(#bow)", *mist_colours))
    )
    return f"  <g{placement}>\n{body}\n  </g>"


def outline(path):
    """Flatten one closed path into a polygon for bounds and centroid checks."""
    tokens = iter(path.split())
    points = []
    for command in tokens:
        if command in ("M", "L"):
            points.append((float(next(tokens)), float(next(tokens))))
        elif command == "C":
            start = points[-1]
            controls = [(float(next(tokens)), float(next(tokens))) for _ in range(3)]
            for step in range(1, 33):
                t = step / 32
                u = 1 - t
                points.append(tuple(
                    u**3 * a + 3 * u**2 * t * b + 3 * u * t**2 * c + t**3 * d
                    for a, b, c, d in zip(start, *controls)
                ))
        elif command == "Z":
            points.append(points[0])
        else:
            raise ValueError(f"Unsupported mark command: {command}")
    return points


def bounds(outlines):
    xs, ys = zip(*(point for polygon in outlines for point in polygon))
    return min(xs), min(ys), max(xs), max(ys)


def icon_placement(outlines):
    left, top, right, bottom = bounds(outlines)
    scale = 0.64 * TILE_SIZE / max(right - left, bottom - top)
    # Optical centring: the bow is top-heavy, so sit the bounding box 2% low.
    tx = CANVAS / 2 - (left + right) / 2 * scale
    ty = CANVAS / 2 - (top + bottom) / 2 * scale + 0.02 * TILE_SIZE
    return round(tx, 2), round(ty, 2), round(scale, 2)


def icon(paths, placement):
    tx, ty, scale = placement
    body = coloured(paths, ("#C9D2E0", "#8C98AD"), f"translate({num(tx)} {num(ty)}) scale({num(scale)})")
    tile_offset = num(TILE_MIN - 5 * TILE_SCALE)
    return svg(
        CANVAS, CANVAS, "Fogbow Strata app icon",
        "  <defs>\n"
        f'{bow_gradient("#9FC0F2", "#F6F8FB", "#F2D04B")}'
        '    <linearGradient id="tile" x1="0" x2="0" y1="0" y2="1" gradientUnits="objectBoundingBox">\n'
        '      <stop stop-color="#2F3644"/>\n'
        '      <stop offset="1" stop-color="#161A21"/>\n'
        "    </linearGradient>\n"
        "  </defs>\n"
        f'  <path d="{TILE}" fill="url(#tile)" stroke="#465066" stroke-width="1.2" '
        f'transform="translate({tile_offset} {tile_offset}) scale({num(TILE_SCALE)})"/>\n'
        f"{body}",
    )


def colour_mark(paths, transform=""):
    # Pale fog between the blue inner fringe and the amber outer fringe.
    gradient = bow_gradient("#3F6FB5", "#8C9AB3", "#C98A12")
    return f'  <defs>\n{gradient}  </defs>\n{coloured(paths, ("#7D8699", "#7D8699"), transform)}'


def lockup(paths):
    return svg(
        248, 64, "Fogbow Strata wordmark lockup",
        f'{colour_mark(paths, "translate(9.6 9.6) scale(.7)")}\n'
        f'  <text x="67" y="45" fill="{LIGHT_INK}" font-family="{FONT_STACK}" '
        'font-size="36" font-weight="600" letter-spacing="-.5">Fogbow</text>',
    )


def check_geometry(outlines, placement):
    tx, ty, scale = placement
    placed = [[(tx + x * scale, ty + y * scale) for x, y in polygon] for polygon in outlines]
    twice_area = first_moment_x = first_moment_y = 0.0
    for polygon in placed:
        for (x, y), (next_x, next_y) in zip(polygon, polygon[1:]):
            cross = x * next_y - next_x * y
            twice_area += cross
            first_moment_x += (x + next_x) * cross
            first_moment_y += (y + next_y) * cross
    cx, cy = (moment / (3 * twice_area) for moment in (first_moment_x, first_moment_y))
    left, top, right, bottom = bounds(placed)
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
    paths = strata()
    outlines = [outline(path) for path in paths]
    placement = icon_placement(outlines)
    vectors = {
        "fogbow-mark.svg": svg(64, 64, "Fogbow Strata template", template(paths)),
        "fogbow-mark-color.svg": svg(64, 64, "Fogbow Strata mark", colour_mark(paths)),
        "fogbow-wordmark.svg": lockup(paths),
        "fogbow-app-icon.svg": icon(paths, placement),
    }
    if not args.check:
        args.output.mkdir(parents=True, exist_ok=True)
        for name, data in vectors.items():
            (args.output / name).write_bytes(data)
        return 0

    ok = check_geometry(outlines, placement)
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
