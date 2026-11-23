"""Native regression for language cards and the problems widget: run after
scripts/shots.sh <label> problems deprecated hover-doc.

Usage: python3 crates/tempest-ui/tests/language-scenes.py target/shots/<label>
Requires Pillow. Test windows have no SVG asset source and lay text out
differently, so inspect the real application's captures, converting their
display profile to sRGB first.
"""
from io import BytesIO
import json
from pathlib import Path
import sys
import unittest

from PIL import Image, ImageCms

SHOTS = Path(sys.argv.pop(1))
THEMES = Path(__file__).resolve().parents[1] / "theme"
# Content columns of each scene's card, inside its padding and left of its scrollbar.
CARDS = {"hover-doc": (476, 976, 330, 620), "deprecated": (414, 900, 480, 900)}


def load(scene, appearance):
    with Image.open(SHOTS / f"{scene}-{appearance}.png") as original:
        assert original.size == (1440, 900), f"{scene}-{appearance}: {original.size}"
        return ImageCms.profileToProfile(
            original,
            ImageCms.ImageCmsProfile(BytesIO(original.info["icc_profile"])),
            ImageCms.createProfile("sRGB"),
            outputMode="RGB",
        )


def rgb(colours, token):
    return tuple(bytes.fromhex(colours[token][1:]))


def distance(a, b):
    return max(abs(x - y) for x, y in zip(a, b))


def card_rows(pixels, left, right, top, bottom, background):
    """Rows of the card in the search box: mostly card background, joined across short gaps."""
    rows = [
        y
        for y in range(top, bottom)
        if sum(distance(pixels[x, y], background) <= 1 for x in range(left, right)) >= (right - left) / 2
    ]
    first = last = rows[0]
    for y in rows[1:]:
        if y - last > 40:
            break
        last = y
    return first, last


class LanguageScenes(unittest.TestCase):
    def test_problem_chevrons_paint_in_their_text_colour(self):
        for appearance in ("dark", "light"):
            colours = json.loads((THEMES / f"squall-{appearance}.json").read_text())["color"]
            image = load("problems", appearance)
            ink, bg = rgb(colours, "text.secondary"), rgb(colours, "surface.raised")
            direction = tuple(a - b for a, b in zip(ink, bg))
            norm = sum(channel * channel for channel in direction)
            for name, box in (("previous", (1377, 84, 1391, 98)), ("next", (1399, 84, 1413, 98))):
                region = image.crop(box)
                count = 0
                for y in range(region.height):
                    for x in range(region.width):
                        delta = tuple(a - b for a, b in zip(region.getpixel((x, y)), bg))
                        alpha = sum(a * b for a, b in zip(delta, direction)) / norm
                        residual = max(abs(a - alpha * b) for a, b in zip(delta, direction))
                        count += 0.35 <= alpha <= 1.05 and residual <= 5
                with self.subTest(appearance=appearance, glyph=name):
                    self.assertGreaterEqual(count, 3, f"{name}: no text.secondary chevron ink")

    def test_card_text_flows_without_wide_gaps_and_clears_the_separator(self):
        for appearance in ("dark", "light"):
            colours = json.loads((THEMES / f"squall-{appearance}.json").read_text())["color"]
            bg, rule = rgb(colours, "surface.raised"), rgb(colours, "border.default")
            code = rgb(colours, "hover.code-background")
            for scene, (left, right, top, bottom) in CARDS.items():
                image = load(scene, appearance)
                pixels = image.load()
                first, last = card_rows(pixels, left, right, top, bottom, bg)
                separator = None
                bands, band = [], None
                for y in range(first, last + 2):
                    row = [pixels[x, y] for x in range(left, right)] if y <= last else []
                    ink = set()
                    if row and sum(distance(p, rule) <= 6 for p in row) >= 0.9 * len(row):
                        separator = y
                    elif row and sum(distance(p, code) <= 1 for p in row) < len(row) / 4:
                        ink = {x for x, p in zip(range(left, right), row) if distance(p, bg) > 40}
                    if ink:
                        band = (band[0], y, band[2] | ink) if band else (y, y, ink)
                    elif band:
                        bands.append(band)
                        band = None
                # A text line is one band of inked rows; its words sit close together.
                for start, end, ink in bands:
                    columns = sorted(ink)
                    gap = max((b - a for a, b in zip(columns, columns[1:])), default=0)
                    with self.subTest(appearance=appearance, scene=scene, line=(start, end)):
                        self.assertLess(gap, 40, f"{scene}-{appearance} rows {start}-{end}: a {gap} px gap inside a text line")
                if scene == "deprecated":
                    with self.subTest(appearance=appearance, scene=scene):
                        self.assertIsNotNone(separator, "the diagnostic card has a separator")
                        for y in [*range(separator - 6, separator), *range(separator + 1, separator + 7)]:
                            ink = sum(distance(pixels[x, y], bg) > 40 for x in range(left, right))
                            self.assertEqual(ink, 0, f"row {y} beside the separator at {separator} has text ink")


if __name__ == "__main__":
    unittest.main()
