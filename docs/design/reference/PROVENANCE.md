# Provenance of the design reference mockups

Fogbow was formerly named Tempest.

The 111 PNG files in this directory are the approved M1 and M2 design mockups
for Fogbow, made while it was formerly named Tempest, hence their `tempest-m*` file names.
They are not screenshots of the application.
[The visual review](../../visual-review.md) compares application captures
against them.

The maintainer rendered them with mock generators written for this project.
Each generator builds an HTML page from the shipped Squall theme tokens in
`crates/fogbow-ui/theme/`, the bundled IBM Plex Mono font and the bundled
Lucide icons, and screenshots the page in headless Chrome at 1440×900.

The generators are kept in the maintainer's design archive and are not part of
this repository. The same archive holds the `design/pr4`, `design/pr5` and
`design/pr6` `build_mock.py` glyph sources named in
[the bundled asset manifest](../../../crates/fogbow-ui/assets/README.md).

The mockups are original project work, licensed MIT OR Apache-2.0 like the rest
of Fogbow. The font and icons visible in them are covered by
[the third-party notices](../../../THIRD-PARTY-NOTICES.md).
