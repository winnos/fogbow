"""Native SVG regression: run after scripts/shots.sh <label> find-bar
replace find-no-results find-invalid-regex find-in-selection.

Usage: python3 crates/tempest-ui/tests/find-glyphs.py target/shots/<label>
Requires Pillow. Test windows have no SVG asset source, so inspect the real
application's captures, converting their display profile to sRGB first.
"""
from io import BytesIO
import json
from pathlib import Path
import sys
import unittest

from PIL import Image, ImageCms

SHOTS = Path(sys.argv.pop(1))
THEMES = Path(__file__).resolve().parents[1] / "theme"
SCENES = ("find-bar", "replace", "find-no-results", "find-invalid-regex", "find-in-selection")


class FindGlyphs(unittest.TestCase):
    def test_every_find_glyph_paints_in_its_state_colour(self):
        for appearance in ("dark", "light"):
            colours = json.loads((THEMES / f"squall-{appearance}.json").read_text())["color"]
            for scene in SCENES:
                with self.subTest(scene=scene, appearance=appearance):
                    with Image.open(SHOTS / f"{scene}-{appearance}.png") as original:
                        scale = original.width / 1440
                        self.assertEqual(original.height, round(900 * scale))
                        image = ImageCms.profileToProfile(
                            original,
                            ImageCms.ImageCmsProfile(BytesIO(original.info["icc_profile"])),
                            ImageCms.createProfile("sRGB"),
                            outputMode="RGB",
                        )

                    def ink(name, box, token, background):
                        rgb = tuple(bytes.fromhex(colours[token][1:]))
                        bg = tuple(bytes.fromhex(colours[background][1:]))
                        direction = tuple(a - b for a, b in zip(rgb, bg))
                        norm = sum(channel * channel for channel in direction)
                        region = image.crop(tuple(round(value * scale) for value in box))
                        count = 0
                        for y in range(region.height):
                            for x in range(region.width):
                                pixel = region.getpixel((x, y))
                                delta = tuple(a - b for a, b in zip(pixel, bg))
                                alpha = sum(a * b for a, b in zip(delta, direction)) / norm
                                residual = max(abs(a - alpha * b) for a, b in zip(delta, direction))
                                # Thin strokes are antialiased; require substantial coverage
                                # along the expected token/background blend, not full opacity.
                                count += 0.35 <= alpha <= 1.05 and residual <= 5
                        with self.subTest(glyph=name, token=token):
                            self.assertGreaterEqual(count, 3 * scale * scale, f"{name}: no {token} SVG ink")

                    for index, name in enumerate(("case", "word", "regex", "scope")):
                        selected = (name == "regex" and scene == "find-invalid-regex") or (
                            name == "scope" and scene == "find-in-selection"
                        )
                        token = "text.primary" if selected else "text.muted"
                        if name == "scope" and scene != "find-in-selection":
                            token = "text.disabled"
                        ink(name, (560 + 24 * index, 82, 574 + 24 * index, 96), token, "fill.active" if selected else "surface.editor")
                    ink("close", (1412, 82, 1426, 96), "text.secondary", "surface.chrome")
                    if scene == "find-invalid-regex":
                        ink("error circle-x", (664, 82, 678, 96), "diag.error", "surface.chrome")
                        nav_x = 858
                    else:
                        nav_x = 768
                    nav_token = "text.disabled" if scene in ("find-no-results", "find-invalid-regex") else "text.secondary"
                    for index, name in enumerate(("previous", "next")):
                        ink(name, (nav_x + 6 + 30 * index, 82, nav_x + 20 + 30 * index, 96), nav_token, "surface.chrome")


if __name__ == "__main__":
    unittest.main()
