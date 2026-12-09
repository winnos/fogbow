# Final visual review record

Captured 2026-11-19 on DELL P2425H main 100 Hz, scale 1×, 1440×900.
Release SHA-256: `8b7b165a96bbfe4a5548f367eb21da8a6e392c2ef7eec8ce1779a897b949c255`.
The same binary produced `target/perf/final-{a,b,c}.txt`.
Performance acceptance remains open; see [the measurement record](performance-measurement.md).

The capture paths under `target/shots/` point to locally generated files excluded from Git.

All PNG observations below are **self-checked, pending user look review**.
No scene is user-approved by this record. Live-only checks are explicitly pending.
The full-size originals are the review evidence; contact sheets only help navigation.
PNG colour checks must honour the embedded display ICC profile before comparing
with sRGB theme JSON. Keyword/type/function exact-colour pixel counts were
582/523/169 (dark) and 373/302/113 (light).

## Scene inventory

Run the existing harness on the frozen release, selecting the fixed 18-scene set:

```sh
scripts/shots.sh final specimen shell main tree-stress dialog-dirty-close syntax-tsx dialog-trust status-not-found dialog-conflict dialog-quit tooltip-live project-hidden menu-context-tree menu-project tooltip-disabled large-file menu-context-editor menu-context-tab
```

Each row below has two 1440×900 originals. The registry also has the auxiliary
`tree-long-name` scene; it is not counted in these 36 milestone PNGs.

| Scene | Dark | Light | User verdict |
|---|---|---|---|
| specimen | [PNG](../target/shots/final/specimen-dark.png) | [PNG](../target/shots/final/specimen-light.png) | pending |
| shell | [PNG](../target/shots/final/shell-dark.png) | [PNG](../target/shots/final/shell-light.png) | pending |
| main | [PNG](../target/shots/final/main-dark.png) | [PNG](../target/shots/final/main-light.png) | pending |
| tree-stress | [PNG](../target/shots/final/tree-stress-dark.png) | [PNG](../target/shots/final/tree-stress-light.png) | pending |
| dialog-dirty-close | [PNG](../target/shots/final/dialog-dirty-close-dark.png) | [PNG](../target/shots/final/dialog-dirty-close-light.png) | pending |
| syntax-tsx | [PNG](../target/shots/final/syntax-tsx-dark.png) | [PNG](../target/shots/final/syntax-tsx-light.png) | pending |
| dialog-trust | [PNG](../target/shots/final/dialog-trust-dark.png) | [PNG](../target/shots/final/dialog-trust-light.png) | pending |
| status-not-found | [PNG](../target/shots/final/status-not-found-dark.png) | [PNG](../target/shots/final/status-not-found-light.png) | pending |
| dialog-conflict | [PNG](../target/shots/final/dialog-conflict-dark.png) | [PNG](../target/shots/final/dialog-conflict-light.png) | pending |
| dialog-quit | [PNG](../target/shots/final/dialog-quit-dark.png) | [PNG](../target/shots/final/dialog-quit-light.png) | pending |
| tooltip-live | [PNG](../target/shots/final/tooltip-live-dark.png) | [PNG](../target/shots/final/tooltip-live-light.png) | pending |
| project-hidden | [PNG](../target/shots/final/project-hidden-dark.png) | [PNG](../target/shots/final/project-hidden-light.png) | pending |
| menu-context-tree | [PNG](../target/shots/final/menu-context-tree-dark.png) | [PNG](../target/shots/final/menu-context-tree-light.png) | pending |
| menu-project | [PNG](../target/shots/final/menu-project-dark.png) | [PNG](../target/shots/final/menu-project-light.png) | pending |
| tooltip-disabled | [PNG](../target/shots/final/tooltip-disabled-dark.png) | [PNG](../target/shots/final/tooltip-disabled-light.png) | pending |
| large-file | [PNG](../target/shots/final/large-file-dark.png) | [PNG](../target/shots/final/large-file-light.png) | pending |
| menu-context-editor | [PNG](../target/shots/final/menu-context-editor-dark.png) | [PNG](../target/shots/final/menu-context-editor-light.png) | pending |
| menu-context-tab | [PNG](../target/shots/final/menu-context-tab-dark.png) | [PNG](../target/shots/final/menu-context-tab-light.png) | pending |

## Bar sheet

The clause numbers follow the approved Squall bars; no clause is dropped.
Scene links cover both appearances unless marked live.

| Clause | Self-check / remaining live check | Evidence |
|---|---|---|
| U1.1 | Five regions; one title row | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U1.2 | Moved to TB.2; retained numbering | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U1.3 | Traffic lights and navigation share the native vertical centre | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U1.4 | Chrome/editor surfaces and single-pixel dividers agree in both themes | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U1.5 | Back is enabled after the real definition jump; Forward/Run dim | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U1.6 | Dark/light panel, tab, line and status edges coincide | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.1 | Labels and folder/file glyph columns align at each depth | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.2 | Nested src/session rows advance by 12 px | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.3 | Inactive selected pill has 6 px panel insets | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.4 | tree-stress: 24 px pitch, ten rows per 240 px; thumb visible | [tree-stress dark](../target/shots/final/tree-stress-dark.png) / [light](../target/shots/final/tree-stress-light.png) |
| U2.5 | Editor focus leaves tree selection inactive | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.6 | TS/TSX/JS/JSON glyph tints differ; open folders have open glyph/down chevron | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U2.7 | Long-name ellipsis and no horizontal bar: auxiliary tree-long-name captures and existing Unicode/width tests | [tree-long-name dark](../target/shots/final-aux/tree-long-name-dark.png) / [light](../target/shots/final-aux/tree-long-name-light.png) |
| U2.8 | Header reads Project | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U3.1 | Active tab joins editor and has a top accent rule | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U3.2 | Only active-tab top rule uses accent | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U3.3 | Dirty dot and read-only lock visible; label offsets preserved | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U3.4 | All three label baselines align | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| U3.5 | Inactive close controls retain their space | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.1 | Plex stems and edges crisp at 1× | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.2 | Right-aligned numbers; active row brighter; no gutter divider | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.3 | Caret is a two-pixel full-height bar between glyphs | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.4 | Current-line band spans gutter/editor; selected session has rounded ends | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.5 | Distinct syntax hues; keyword/type/function exact sRGB pixels verified in both themes after ICC conversion; syntax-tsx covers JSX | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.6 | Vietnamese comment accents render in the Plex cell grid; specimen shows the same sample in three faces | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.7 | Only overlay scrollbar thumb, no track or minimap | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.8 | LIVE P8 pending: native marked-text underline is not in these captures | Live; user check pending |
| ED.9 | Error waves remain under their ranges; specimen distinguishes the hint dots; bottom-row regression test passed | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.10 | Hover above selected row, left inset/ring/shadow and severity/source/code visible | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ED.11 | Error gutter dots are 7 px and centred on their row | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| SB.1 | 24 px strip; status text visually centred | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| SB.2 | Chrome colour, opposing groups, no pipes or coloured status blocks | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| SB.3 | 28:23 right-aligned; equal-width digit changes covered by GPUI status test | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| SB.4 | Ready state in main; complete not-found hint in status-not-found | [status-not-found dark](../target/shots/final/status-not-found-dark.png) / [light](../target/shots/final/status-not-found-light.png) |
| SB.5 | large-file: normal-colour 27 MB notice fits before 1:1 at 1440 px | [large-file dark](../target/shots/final/large-file-dark.png) / [light](../target/shots/final/large-file-light.png) |
| DLG.1 | One accent-filled primary button in each dialog | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.2 | Focus ring and gap visible on the default button | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.3 | Button row/body container share right edge | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.4 | Trust path/body use glyph-column x=520 while title x=549, matching the approved mock and Checkpoint C ruling; other dialog path/title align | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.5 | Scrim covers app chrome; native traffic lights remain undimmed per accepted DLG5 ruling | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.6 | 440 px panel, top y=198 (22%); text fits without scrolling | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| DLG.7 | Don't Trust then Trust; initial ring on Don't Trust | [dialog-trust dark](../target/shots/final/dialog-trust-dark.png) / [light](../target/shots/final/dialog-trust-light.png) |
| TB.1 | All toolbar controls share the native traffic-light centre | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| TB.2 | Title centred at the window midpoint | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| TB.3 | Back live differs from disabled Run | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| TB.4 | No toolbar accent fill | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| TB.5 | At 1440 px title does not overlap Project; narrow-window truncation remains LIVE P8 pending | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.1 | Project alone has active square | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.2 | Six disabled unfilled icons | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.3 | Icon centres share the stripe axis | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.4 | Top/bottom groups keep six-pixel edge gaps | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.5 | Stripe matches chrome/tree | [main dark](../target/shots/final/main-dark.png) / [light](../target/shots/final/main-light.png) |
| ST.6 | project-hidden: tree gone; editor starts after stripe; Project square cleared | [project-hidden dark](../target/shots/final/project-hidden-dark.png) / [light](../target/shots/final/project-hidden-light.png) |
| MN.1 | 24 px row pitch; editor/tab/project variants retain it | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.2 | Labels align; shortcut column/chevrons align | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.3 | Highlight pill inset four pixels | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.4 | Full-width separators with symmetric gap | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.5 | Disabled future rows remain unhighlighted | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.6 | One ring and shadow in both themes | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| MN.7 | Target outline visible; popup avoids its text label | [menu-context-tree dark](../target/shots/final/menu-context-tree-dark.png) / [light](../target/shots/final/menu-context-tree-light.png) |
| NM.1 | LIVE partial: all seven app menus enumerated; enabled M1 rows observed, action dispatch covered by existing tests/QA; full action walk-through pending user | Owned-process AX inventory; user check pending |
| NM.2 | AX enabled states show future rows disabled; macOS may add its own Edit/Window rows | Owned-process AX inventory; user check pending |
| NM.3 | AX key characters plus binding tests checked; user visual modifier/function-key check remains pending | Owned-process AX inventory; user check pending |
| NM.4 | Accepted ruling: native disabled rows have no tooltip; Fogbow-drawn controls retain milestone hints | Owned-process AX inventory; user check pending |
| TT.1 | Run has two lines; tooltip-live has one | [tooltip-disabled dark](../target/shots/final/tooltip-disabled-dark.png) / [light](../target/shots/final/tooltip-disabled-light.png) |
| TT.2 | Both tooltip variants stay inside the window | [tooltip-disabled dark](../target/shots/final/tooltip-disabled-dark.png) / [light](../target/shots/final/tooltip-disabled-light.png) |
| TT.3 | LIVE P8 pending: 600 ms delay and hide-on-press timing; existing tooltip tests passed | [tooltip-disabled dark](../target/shots/final/tooltip-disabled-dark.png) / [light](../target/shots/final/tooltip-disabled-light.png) |
| TT.4 | Disabled Run has no hover fill | [tooltip-disabled dark](../target/shots/final/tooltip-disabled-dark.png) / [light](../target/shots/final/tooltip-disabled-light.png) |
| DS.1 | Real regular/italic/600 Plex faces differ visibly | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.2 | Vietnamese specimen has no missing/fallback glyphs and uniform cells | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.3 | All 35 icons appear at 14/16 px without clipping | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.4 | Wavy/straight/dotted examples are distinct | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.5 | UI labels use system font, code samples use Plex | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.6 | Same dark/light layout; chrome/editor surfaces avoid pure black/white | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |
| DS.7 | Popover and dialog shells each show one ring/shadow | [specimen dark](../target/shots/final/specimen-dark.png) / [light](../target/shots/final/specimen-light.png) |

## Remaining user review

Review every scene as **Approve** or **Fix**, naming its clause when a change is
needed. Compare main/trust/tree-menu/disabled-tooltip against `docs/design/reference/`.
Expected differences remain: real fixture root entries and definition target,
actual diagnostic text, native traffic-light placement, and scrollbars appearing
only on scroll/hover. The Checkpoint C tree/status/trust fixes are present here.

P7 requires the native menu action walk-through; P8 requires real hover/press,
tooltip timing, IME underline, narrow title and appearance switching. P9 is the
user's final M1 visual verdict. No 2× Retina capture or physical input-method
retest was performed in this review.

## PR-2 settings review — 2026-11-20

User verdicts and live input checks are **pending-user**, deferred to the user
session. This is an author self-check, not CP-C approval. The scene loads a real
invalid `settings.json` from its isolated temporary config directory, opens that
file in a tab, and waits for its validation error and submitted document frame.
The invalid string value exercises the status message's ellipsis; defaults stay
in force.

Release source: `f75175c`. SHA-256:
`8a9020e98cfaca63aa6f1b13dc1648ad99362f99aac4fe357751a6731056964f`.
Captured on Color LCD / Built-in Retina Display, main, 120 Hz mode, scale 2×.
Both originals are **2880×1802**, untouched, including the extra two native
border pixels. The unmodified `scripts/shots.sh pr2 settings-error` returned 1
because it expects 2880×1800 at this scale. An explicitly approved evidence-only
wrapper retained the native dimensions and completed both captures; the harness
was not changed. Formal 1× capture on the DELL main display is pending-user.
Original failure, capture logs, hashes, copied PNGs and an HTML side-by-side are
preserved under
`<plans>/reports/cook-b11-evidence/` (`218-shots.log`,
`capture-retina.py`, `218-final-shots-retina.log`, `shots-audit.json`, `pr2/`,
`settings-comparison.html`).
`<plans>` is the maintainer's evidence archive, which is not part of this repository.

| Scene | Dark original | Light original | User verdict |
|---|---|---|---|
| settings-error | [PNG](../target/shots/pr2/settings-error-dark.png) | [PNG](../target/shots/pr2/settings-error-light.png) | pending-user |

Mock-versus-shot comparison (displayed to fit the columns; originals unchanged):

| Theme | Approved mock | Native scene |
|---|---|---|
| Dark | ![Dark mock](design/reference/tempest-m2-dark-settings-error.png) | ![Dark native capture](../target/shots/pr2/settings-error-dark.png) |
| Light | ![Light mock](design/reference/tempest-m2-light-settings-error.png) | ![Light native capture](../target/shots/pr2/settings-error-light.png) |

The mock keeps a project document and its diagnostic hover. The requested native
scene instead shows the actual generated settings file, with the invalid value
on line 8 and the real `settings.json:8:22` type error. Its temporary absolute
path appears in the title and no project language server is started. Comments
appear muted and italic in these captures; their readability remains a user
observation, without relying on guaranteed JSON comment styling. The light
capture has a dirty indicator and `1:2`, while dark has a close control and
`1:1`; these captures do not establish a controlled physical-input comparison.

| Clause | Author self-check / remaining check | User verdict |
|---|---|---|
| CE.1 | Error item immediately precedes line:col in both PNGs; layout uses the existing 16 px gap. The existing long-message layout test preserves the caret widget's bounds. | pending-user |
| CE.2 | Whole `settings.json:8:22` location and an ellipsis are visible in both themes; the item is constrained by the existing 480 px token and long-message layout test. | pending-user |
| CE.3 | Circle-x and text use the error colour on the ordinary chrome surface, without a fill or pipe. | pending-user |
| CE.4 | Error text and line:col appear vertically centred in the same 24 px strip; precise native ±0.5 px geometry was not separately measured. | pending-user |
| CE.5 | LIVE: fix and save the invalid settings file; the item must disappear without restart. Break both config files, confirm settings error precedence, then fix settings and confirm the keymap error appears. Automated reload/precedence tests passed; the live check is deferred. | pending-user |

| Live input / observation line | User result |
|---|---|
| Edit and save `settings.json` in its tab with Gõ Nhanh; confirm the editor path preserves Vietnamese text and applies valid changes without restart. | pending-user |
| Edit and save `keymap.json` in its tab with Gõ Nhanh; confirm the editor path preserves Vietnamese text and reloads the bindings. | pending-user |
| Use a rebound key while Gõ Nhanh is composing; check the intended action and composition behaviour. | pending-user |
| Observe how the generated files' comments render and whether they remain readable; JSON comment styling is not an acceptance assumption. | pending-user |
| Open a project `settings.json` alongside the user configuration file; judge whether tabs, title and path affordances distinguish them. Observation only; no tab redesign is included. | pending-user |
| Review both settings-error PNGs against the approved mocks and CE clauses; record Approve or Fix by clause. | pending-user |
| Capture and review the formal 1× DELL-main originals. | pending-user |

The user's physical-key run at a non-default editor font size and the formal
three-batch performance record are tracked in
[the PR-2 measurement record](performance-measurement.md#pr-2-record--pending-user).
CP-C remains pending-user; no user verdict has been filled.

## PR-3 multi-caret review — 2026-11-21

Author self-check only; every user verdict and physical-input check remains
**pending-user**. CP-3B review and reconciliation remain open under the standing
manual-session deferral. The separate Gõ Nhanh gate below still blocks PR-4.

Source: `c92387c5bebafbc1bbc276a03d08de0bd912eb19`. One unchanged release
binary produced all four originals, SHA-256
`9f1c706cd077f61b4db16c30b78d2ceefc61cc7a509c31b0dc13246abc5ee3c6`.
`scripts/shots.sh pr3 multi-caret occurrences` exited 0. Actual display:
**GIGABYTE G24F, main, 1920×1080, 60 Hz, scale 1×**; all four PNGs are
**1440×900**. No 2× display was available, so these establish 1× evidence only.
No display setting was changed. Originals retain their ICC profiles and were
copied byte-for-byte to
`<plans>/reports/cook-b20-evidence/`; none was resized,
cropped, repainted or color-converted on disk. On a later 2× display, retain
and document the untouched native captures, including their actual dimensions.

### PR-3 scene inventory and mock comparison

Each row links the approved mock and its full native original side by side.
All four pairs were opened for this self-check. The real fixture has additional
tree entries and a `typescript.d.ts` definition tab; its existing unused-constant
diagnostic also differs from the mock. No static contract-P clause miss was
found. PNGs cannot establish blinking, composition or physical-key behavior.

| Scene / theme | Approved mock | Native original | User verdict |
|---|---|---|---|
| multi-caret / dark | [Mock](design/reference/tempest-m2-dark-carets.png) | [PNG](../target/shots/pr3/multi-caret-dark.png) | pending-user |
| multi-caret / light | [Mock](design/reference/tempest-m2-light-carets.png) | [PNG](../target/shots/pr3/multi-caret-light.png) | pending-user |
| occurrences / dark | [Mock](design/reference/tempest-m2-dark-occurrences.png) | [PNG](../target/shots/pr3/occurrences-dark.png) | pending-user |
| occurrences / light | [Mock](design/reference/tempest-m2-light-occurrences.png) | [PNG](../target/shots/pr3/occurrences-light.png) | pending-user |

### PR-3 bar sheet

Static observations apply to both themes. UNIT rows name the existing tests;
their results are retained with the batch's workspace-test output. LIVE rows
remain pending-user, with a PNG only as a static reference.

| Clause | Author self-check / remaining live check | Evidence | User verdict |
|---|---|---|---|
| MC-1 | Three full-line-height caret bars between glyphs on lines 25–27; each measures 2×20 physical pixels at 1×. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-2 | Line 27 is the primary caret; the two secondary bars use the dimmer secondary token in both themes. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-3 | Only primary line 27 has the band, including its gutter, and the active line-number color. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-4 | Line 26 has a quiet blue secondary `const` selection, rounded ends, and the caret at its backward head. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-5 | Status `27:9` matches the primary head. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-6 | The primary caret is the only editor accent; the other caret bars are dimmer. | [Dark](../target/shots/pr3/multi-caret-dark.png), [light](../target/shots/pr3/multi-caret-light.png) | pending-user |
| MC-7 UNIT | Inactive selections and absence of carets are checked by `unfocused_editor_paints_no_carets_and_inactive_selections`. | [Test](../crates/fogbow-ui/src/editor.rs) | pending-user |
| MC-8 UNIT | `carets_outside_the_viewport_paint_nothing` and `moving_a_secondary_caret_does_not_scroll_the_view` cover clipping and primary-only reveal. | [Tests](../crates/fogbow-ui/src/editor.rs) | pending-user |
| MC-9 LIVE | Check that all carets blink together and stay solid while typing; the held-caret scene does not prove this. | [Static reference](../target/shots/pr3/multi-caret-dark.png) | pending-user |
| OC-1 | Two selected whole-word `id` matches on lines 18/19; newest line 19 is primary, line 18 uses secondary tokens. | [Dark](../target/shots/pr3/occurrences-dark.png), [light](../target/shots/pr3/occurrences-light.png) | pending-user |
| OC-2 | Four other visible matches on lines 25/27/30/39 have neutral fills, inset 1 px outlines and rounded corners; no blue occurrence box. | [Dark](../target/shots/pr3/occurrences-dark.png), [light](../target/shots/pr3/occurrences-light.png) | pending-user |
| OC-3 | Identifier/string syntax colors remain visible inside selections and occurrence boxes. | [Dark](../target/shots/pr3/occurrences-dark.png), [light](../target/shots/pr3/occurrences-light.png) | pending-user |
| OC-4 | `SessionId` contains the query but has no box. | [Dark](../target/shots/pr3/occurrences-dark.png), [light](../target/shots/pr3/occurrences-light.png) | pending-user |
| OC-5 | The selected matches on lines 18/19 have selection paint and no occurrence outline. | [Dark](../target/shots/pr3/occurrences-dark.png), [light](../target/shots/pr3/occurrences-light.png) | pending-user |
| OC-6 UNIT | `occurrence_highlight_covers_unselected_matches_in_view_only` and `moving_the_caret_ends_the_occurrence_session` cover visibility and dismissal. | [Tests](../crates/fogbow-ui/src/caret_tests.rs) | pending-user |
| IM-1 UNIT | `marked_text_previews_at_the_primary_caret_only` checks that only the primary preview is underlined. | [Test](../crates/fogbow-ui/src/ime/tests.rs) | pending-user |
| IM-2 UNIT | `marked_text_preview_keeps_secondary_selections_in_place` checks secondary ranges during composition. | [Test](../crates/fogbow-ui/src/ime/tests.rs) | pending-user |
| IM-3 LIVE | With macOS Telex, commit `việt` at three carets and undo once to remove all three; check the primary-only underline. | [Automated companion: committing_marked_text_inserts_it_at_every_caret_in_one_undo_step](../crates/fogbow-ui/src/ime/tests.rs) | pending-user |
| IM-4 LIVE | With Gõ Nhanh, type `tiếng` at three carets and check identical text at every caret. | [Automated companion: backspace_reconstruction_yields_tiếng_at_every_caret](../crates/fogbow-ui/src/ime/tests.rs) | pending-user |
| SEL-1 UNIT | `touching_selections_paint_two_quads` checks separate rounded quads for touching ranges. | [Test](../crates/fogbow-ui/src/editor.rs) | pending-user |

### PR-3 live input checklist

The first **three Gõ Nhanh lines are the gate before PR-4**, to be performed
by the user in the same approximately five-minute session. The coordinator
records that result in `decisions-pr3-user-check.md` in the plan directory;
neither PR-4 planning nor implementation starts before that record. The other
lines remain part of CP-3B's deferred live review. Automated companions above
do not fill a physical-input result or a user verdict.

| Live input / observation line | User result |
|---|---|
| Gate before PR-4 — Gõ Nhanh on, three carets: type `tiếng việt`; all three must match with no dropped or doubled letter. | pending-user |
| Gate before PR-4 — Gõ Nhanh on: type `("tiếng việt")` character by character; the result must be exactly that text. | pending-user |
| Gate before PR-4 — Gõ Nhanh on: press ⌥↑ / ⌥↓ and check that the line moves. | pending-user |
| Gõ Nhanh on: type `useState`; no diacritics are introduced. | pending-user |
| macOS Telex on: the marked underline appears at one caret; committing `việt` inserts it at all three, and one undo removes all three (IM-3). | pending-user |
| Gõ Nhanh on: typing `tiếng` gives it at every caret (IM-4). | pending-user |
| ⌥⌘↓ reaches Fogbow and adds a caret; macOS does not take the shortcut. | pending-user |
| ⌃⇧→ / ⌃⇧← reach Fogbow on this machine. | pending-user |
| Rebind a movement action in `keymap.json`, save it, and check that the new key moves the caret. | pending-user |
| All carets blink together and stay solid while typing (MC-9). | pending-user |
| Type at many carets in a large file; highlight colors do not flicker. | pending-user |
| Review both scenes in both themes against their approved mocks and every bar clause; record Approve or Fix by clause. | pending-user |
| Capture untouched originals on a 2× display and record their native scale and dimensions. | pending-user |

## PR-4 find and replace review — 2026-11-22

Author self-check only; every user verdict and live-input line remains
**pending-user**. CP-4B review and reconciliation remain open. The six input
lines labelled **Gate before PR-5** below must be checked by the user before
PR-5 planning or implementation starts.

Release source: `a01fec1274ae982d9258f5c97206808b615e20e7`, including the glyph
colours, focused-edge precedence and scene-caret fixes. One unchanged
`target/release/fogbow` produced all ten originals, SHA-256:
`5b7b8350378089d058acf6fd1be76c65076b1d645696409e3bea5f2858360e42`.
`scripts/shots.sh pr4-b28 find-bar replace find-no-results find-invalid-regex find-in-selection`
exited 0. The shell runner used an evidence-local `python3` wrapper that adds
`-B`; no native script built the application.

Actual display: **GIGABYTE G24F main, 1920×1080 at 60 Hz, scale 1×**; the
other attached display is DELL P2419H, also 1920×1080 at 60 Hz. All ten PNGs
are **1440×900 at 1×**. No 2× display is attached; 2× capture remains
pending-user. No display setting was changed. Originals retain their embedded
ICC profiles and were copied byte-for-byte, with their app logs, to
`<plans>/reports/cook-b28-evidence/pr4/`.
None was resized, cropped, repainted, re-encoded or colour-converted on disk.
The evidence directory holds the capture log, display inventory, SHA-256
manifest, per-image audit and a side-by-side comparison HTML. Pixel checks
convert the ICC profile to sRGB in memory before comparing theme tokens.

### PR-4 scene inventory and mock comparison

The five scenes are `find-bar`, `replace`, `find-no-results`,
`find-invalid-regex` and `find-in-selection`, each in both themes. Every
native original below was opened against its approved mock. The real fixture
has extra tree entries, a `typescript.d.ts` definition tab and an existing
unused-constant diagnostic. Its text metrics also differ slightly from the
mock; none of these differences fails a bar clause. No static clause miss was
found. The reference-only `find-controls` mocks ([dark](design/reference/tempest-m2-dark-find-controls.png),
[light](design/reference/tempest-m2-light-find-controls.png)) have no scene.

| Scene / theme | Approved mock | Untouched native original | User verdict |
|---|---|---|---|
| find-bar / dark | [Mock](design/reference/tempest-m2-dark-find.png) | [PNG](../target/shots/pr4-b28/find-bar-dark.png) | pending-user |
| find-bar / light | [Mock](design/reference/tempest-m2-light-find.png) | [PNG](../target/shots/pr4-b28/find-bar-light.png) | pending-user |
| replace / dark | [Mock](design/reference/tempest-m2-dark-replace.png) | [PNG](../target/shots/pr4-b28/replace-dark.png) | pending-user |
| replace / light | [Mock](design/reference/tempest-m2-light-replace.png) | [PNG](../target/shots/pr4-b28/replace-light.png) | pending-user |
| find-no-results / dark | [Mock](design/reference/tempest-m2-dark-find-no-results.png) | [PNG](../target/shots/pr4-b28/find-no-results-dark.png) | pending-user |
| find-no-results / light | [Mock](design/reference/tempest-m2-light-find-no-results.png) | [PNG](../target/shots/pr4-b28/find-no-results-light.png) | pending-user |
| find-invalid-regex / dark | [Mock](design/reference/tempest-m2-dark-find-invalid-regex.png) | [PNG](../target/shots/pr4-b28/find-invalid-regex-dark.png) | pending-user |
| find-invalid-regex / light | [Mock](design/reference/tempest-m2-light-find-invalid-regex.png) | [PNG](../target/shots/pr4-b28/find-invalid-regex-light.png) | pending-user |
| find-in-selection / dark | [Mock](design/reference/tempest-m2-dark-find-in-selection.png) | [PNG](../target/shots/pr4-b28/find-in-selection-dark.png) | pending-user |
| find-in-selection / light | [Mock](design/reference/tempest-m2-light-find-in-selection.png) | [PNG](../target/shots/pr4-b28/find-in-selection-light.png) | pending-user |

### PR-4 bar sheet

Static self-checks apply to both themes. UNIT evidence names the tests run
with the workspace gates; it does not settle a LIVE observation. The native
glyph regression also passes all 72 rest/on/disabled glyph appearances.

| Clause | Author self-check / remaining live check | Evidence | User verdict |
|---|---|---|---|
| FB-1 | Pass — the chrome bar spans the editor column between tabs and text. One find row or two replace rows precede the same first document line. | [Find dark](../target/shots/pr4-b28/find-bar-dark.png), [light](../target/shots/pr4-b28/find-bar-light.png); [replace dark](../target/shots/pr4-b28/replace-dark.png), [light](../target/shots/pr4-b28/replace-light.png) | pending-user |
| FB-2 | Pass — only the focused field has the 2 px ring and a visible caret. The replace scene's find field has a normal hairline and no caret. The image audit measures a 2×18 px caret in every focused field, including invalid regex. | [Find dark](../target/shots/pr4-b28/find-bar-dark.png), [light](../target/shots/pr4-b28/find-bar-light.png); [replace dark](../target/shots/pr4-b28/replace-dark.png), [light](../target/shots/pr4-b28/replace-light.png); `invalid_fields_use_the_focus_ring_only_while_focused` | pending-user |
| FB-3 | Pass — the selected regex/scope glyph has an active box and inset outline; rest toggles have no box. | [Regex dark](../target/shots/pr4-b28/find-invalid-regex-dark.png), [light](../target/shots/pr4-b28/find-invalid-regex-light.png); [scope dark](../target/shots/pr4-b28/find-in-selection-dark.png), [light](../target/shots/pr4-b28/find-in-selection-light.png); `toggle_by_key_and_by_click_agree` | pending-user |
| FB-4 | Pass — scenes read `3 of 12`, `2 of 3`, `2 of 4` and `No results`. Empty and capped states are covered by `counter_shows_the_current_index_and_total`, `match_list_stops_at_the_limit_and_the_counter_says_so` and `empty_query_clears_highlights_and_counter`. | [Find](../target/shots/pr4-b28/find-bar-dark.png), [replace](../target/shots/pr4-b28/replace-light.png), [scope](../target/shots/pr4-b28/find-in-selection-dark.png), [no results](../target/shots/pr4-b28/find-no-results-light.png); [tests](../crates/fogbow-ui/src/find_tests.rs) | pending-user |
| FB-5 | Pass — `No results` is plain secondary text; invalid regex has a red circle-x and `Look-around is not supported`. Both have no highlights and dim arrows. | [No results dark](../target/shots/pr4-b28/find-no-results-dark.png), [light](../target/shots/pr4-b28/find-no-results-light.png); [invalid dark](../target/shots/pr4-b28/find-invalid-regex-dark.png), [light](../target/shots/pr4-b28/find-invalid-regex-light.png); `lookaround_pattern_says_it_is_not_supported`, `invalid_pattern_shows_its_message_and_no_highlights` | pending-user |
| FB-6 UNIT / LIVE | Pass (UNIT) — `toggle_tooltip_shows_the_effective_shortcut` and `regex_tooltip_states_the_limit` check effective keys and the regex limit. Hover every control to check native tooltip placement, title/key and the regex second line. | [Tests](../crates/fogbow-ui/src/find_tests.rs); LIVE pending-user | pending-user |
| FB-7 UNIT / LIVE | Pass (UNIT) — `marked_text_in_the_find_field_is_underlined_and_not_in_the_document` and `marked_text_in_the_find_field_searches_the_visible_query` cover the underline and visible-query results. Check native Telex underline, candidate placement and updates while marked. | [Tests](../crates/fogbow-ui/src/find_tests.rs); LIVE pending-user | pending-user |
| FM-1 | Pass — visible noncurrent matches have the warm match fill; `typing_a_query_highlights_every_visible_match` and `matches_outside_the_viewport_paint_nothing` cover completeness/clipping. | [Dark](../target/shots/pr4-b28/find-bar-dark.png), [light](../target/shots/pr4-b28/find-bar-light.png); [tests](../crates/fogbow-ui/src/find_tests.rs) | pending-user |
| FM-2 | Pass — exactly one match has the current fill and accent outline; `current_match_uses_its_own_tokens` checks both themes. | [Find dark](../target/shots/pr4-b28/find-bar-dark.png), [light](../target/shots/pr4-b28/find-bar-light.png); [replace](../target/shots/pr4-b28/replace-dark.png), [scope](../target/shots/pr4-b28/find-in-selection-light.png) | pending-user |
| FM-3 | Pass — type/identifier, comment and local-variable matches retain their syntax colours inside the fill. | [Dark](../target/shots/pr4-b28/find-bar-dark.png), [light](../target/shots/pr4-b28/find-bar-light.png) | pending-user |
| FM-4 | Pass — the inactive-selected current `cached`/`this` keeps its accent outline above the selection. `current_match_outline_is_painted_above_selections` verifies paint order. | [Replace dark](../target/shots/pr4-b28/replace-dark.png), [light](../target/shots/pr4-b28/replace-light.png); [scope dark](../target/shots/pr4-b28/find-in-selection-dark.png), [light](../target/shots/pr4-b28/find-in-selection-light.png) | pending-user |
| FM-5 UNIT | Pass — `match_fill_is_painted_below_selections_and_text` verifies that a focused-editor selection covers the match fill while the current outline stays above it. | [Test](../crates/fogbow-ui/src/find_tests.rs) | pending-user |
| FS-1 | Pass — the faint indigo scope covers method lines 18–34, including blank lines and line ends, without entering the gutter. Only the four `this` matches inside it are highlighted. `scope_ranges_paint_the_scope_token`, `scope_tint_covers_blank_lines_inside_the_scope` and `find_in_selection_keeps_only_matches_inside_the_selection` verify geometry and filtering. | [Dark](../target/shots/pr4-b28/find-in-selection-dark.png), [light](../target/shots/pr4-b28/find-in-selection-light.png); [tests](../crates/fogbow-ui/src/find_tests.rs) | pending-user |
| FR-1 UNIT | Pass — `replace_row_is_hidden_for_a_read_only_document` checks the absent replace row. | [Test](../crates/fogbow-ui/src/replace_tests.rs) | pending-user |

The capped-counter root ruling is also self-checked: `counter_marks_a_capped_list`
expects `3 of 20000+`; `counter_beyond_the_list_has_no_index` expects `20000+`.
Both use the same Count renderer as the pictured counters: `ui.sm`,
`text.secondary`, tabular figures and the reserved counter width, with no
error glyph. The shorter no-index text fits that approved counter style.
This combines the [state tests](../crates/fogbow-ui/src/state/find.rs) and
[shared renderer](../crates/fogbow-ui/src/find.rs) with the pictured style;
there is no separate capped-counter scene or new mock. The refusal text
`Too many matches to replace (100000+)` is covered by
`replace_all_above_the_cap_changes_nothing_and_says_so` in the
[replace tests](../crates/fogbow-ui/src/replace_tests.rs).

### PR-4 live input checklist

The first **six lines are the Gate before PR-5**, to be performed by the user
in an approximately five-minute Gõ Nhanh / Telex session. The coordinator
records the result in `decisions-pr4-user-check.md` in the plan directory.
No PR-5 planning or cook starts before that record. The remaining lines
belong to the deferred CP-4B live review. Automated tests and static PNGs do
not fill a physical-input result or a user verdict.

| Live input / observation line | User result |
|---|---|
| Gate before PR-5 — Gõ Nhanh on: type `tiếng việt` in the find field; it must give exactly that text. | pending-user |
| Gate before PR-5 — Gõ Nhanh on: type `useState` in the find field; no diacritics are introduced. | pending-user |
| Gate before PR-5 — replace `user` by `người dùng` typed in the replace field; the document must contain exactly that replacement. | pending-user |
| Gate before PR-5 — macOS Telex: the underline appears in the field, the candidate window sits under it, and highlights update while the word is still underlined (FB-7). | pending-user |
| Gate before PR-5 — Tab to the replace field in the middle of a Telex word; the find-field word is committed first. | pending-user |
| Gate before PR-5 — type Vietnamese in the editor with the bar open; every highlight stays on its letters. | pending-user |
| ⌥⌘C reaches Fogbow and toggles Match Case on this machine. | pending-user |
| ⌥⌘W reaches Fogbow and toggles Match Whole Word on this machine. | pending-user |
| ⌥⌘R reaches Fogbow and toggles Use Regular Expression on this machine. | pending-user |
| ⌥⌘L reaches Fogbow and toggles Find in Selection on this machine. | pending-user |
| ⌥⏎ reaches Fogbow and selects all matches on this machine. | pending-user |
| ⌥⌘⏎ runs Replace All while the Find or Replace field has focus. | pending-user |
| Type in the editor with the bar open on a large file; highlights do not flicker. | pending-user |
| Type a query; the counter does not flicker or show `Searching…` before 200 ms. | pending-user |
| Replace All on `checker.ts` does not visibly freeze. | pending-user |
| Hover every toggle, arrow, replace button and close control; verify title/effective key, placement and the regex limit line (FB-6). | pending-user |
| Review all five scenes in both themes against their approved mocks and every bar clause; record Approve or Fix by clause. | pending-user |
| Capture untouched originals on a 2× display and record their native scale and dimensions. | pending-user |

## PR-5 language features review — 2026-11-23

Author self-check only; every user verdict and physical-input observation remains
**pending-user**. This record does not approve the visuals. The root's
`decisions-reconcile-pr5a.md` assigns the missing widget chevrons, diagnostic
separator overlap and inline-code spacing to the CP-5C fix round; they remain
**Fix** here. That ruling carries these known defects to review rather than
claiming that the visual stop condition has passed. The same ruling records
the server-data limitations below without changing the pinned server.

Release source: `66f5a95`, frozen `target/release/fogbow` SHA-256:
`b2a33188ccea4735740744003e2e061f38bc9c9b02ea801d5404a43f212d00f3`.
The following command captures the nine scenes in both themes, without building:

```sh
scripts/shots.sh pr5-b37 hover-doc signature usages file-structure file-structure-query workspace-symbols targets problems deprecated
```

The runner used an evidence-local `python3` wrapper adding `-B`. Actual display:
**GIGABYTE G24F main, 1920×1080 at 60 Hz**; DELL P2419H is also attached at
60 Hz. All 18 originals report **scale 1×, 1440×900**, despite the requested
2× capture. No 2× display is attached; that capture remains pending-user.
No display setting was changed. Native originals, embedded ICC profiles and
app logs are preserved byte-for-byte under
`<plans>/reports/cook-b37-evidence/captures/`, with a
SHA-256 manifest, capture log and display inventory in the parent directory.
No original was resized, cropped, repainted, re-encoded or colour-converted.

### PR-5 scene inventory and mock comparison

Every native original below was opened against its approved mock. Real server
wording, counts and symbols differ from the illustrative mocks. Hover/signature
use the documented interface and real overloads in `backends.ts`; targets show
its two real implementations. Structure includes local variables, and the
workspace list keeps server order. These data differences do not change the
visual contract. Reference-only states (tall/caret hover, Telex signature,
loading/empty lists, scrolling problems and stopped server) have named UNIT or
LIVE evidence in the bar sheet rather than invented native shots.

| Scene / theme | Approved mock | Untouched native original | User verdict |
|---|---|---|---|
| hover-doc / dark | [Mock](design/reference/tempest-m2-dark-hover-doc.png) | [PNG](../target/shots/pr5-b37/hover-doc-dark.png) | pending-user |
| hover-doc / light | [Mock](design/reference/tempest-m2-light-hover-doc.png) | [PNG](../target/shots/pr5-b37/hover-doc-light.png) | pending-user |
| signature / dark | [Mock](design/reference/tempest-m2-dark-signature.png) | [PNG](../target/shots/pr5-b37/signature-dark.png) | pending-user |
| signature / light | [Mock](design/reference/tempest-m2-light-signature.png) | [PNG](../target/shots/pr5-b37/signature-light.png) | pending-user |
| usages / dark | [Mock](design/reference/tempest-m2-dark-usages.png) | [PNG](../target/shots/pr5-b37/usages-dark.png) | pending-user |
| usages / light | [Mock](design/reference/tempest-m2-light-usages.png) | [PNG](../target/shots/pr5-b37/usages-light.png) | pending-user |
| file-structure / dark | [Mock](design/reference/tempest-m2-dark-file-structure.png) | [PNG](../target/shots/pr5-b37/file-structure-dark.png) | pending-user |
| file-structure / light | [Mock](design/reference/tempest-m2-light-file-structure.png) | [PNG](../target/shots/pr5-b37/file-structure-light.png) | pending-user |
| file-structure-query / dark | [Mock](design/reference/tempest-m2-dark-file-structure-query.png) | [PNG](../target/shots/pr5-b37/file-structure-query-dark.png) | pending-user |
| file-structure-query / light | [Mock](design/reference/tempest-m2-light-file-structure-query.png) | [PNG](../target/shots/pr5-b37/file-structure-query-light.png) | pending-user |
| workspace-symbols / dark | [Mock](design/reference/tempest-m2-dark-workspace-symbols.png) | [PNG](../target/shots/pr5-b37/workspace-symbols-dark.png) | pending-user |
| workspace-symbols / light | [Mock](design/reference/tempest-m2-light-workspace-symbols.png) | [PNG](../target/shots/pr5-b37/workspace-symbols-light.png) | pending-user |
| targets / dark | [Mock](design/reference/tempest-m2-dark-targets.png) | [PNG](../target/shots/pr5-b37/targets-dark.png) | pending-user |
| targets / light | [Mock](design/reference/tempest-m2-light-targets.png) | [PNG](../target/shots/pr5-b37/targets-light.png) | pending-user |
| problems / dark | [Mock](design/reference/tempest-m2-dark-problems.png) | [PNG](../target/shots/pr5-b37/problems-dark.png) | pending-user |
| problems / light | [Mock](design/reference/tempest-m2-light-problems.png) | [PNG](../target/shots/pr5-b37/problems-light.png) | pending-user |
| deprecated / dark | [Mock](design/reference/tempest-m2-dark-deprecated.png) | [PNG](../target/shots/pr5-b37/deprecated-dark.png) | pending-user |
| deprecated / light | [Mock](design/reference/tempest-m2-light-deprecated.png) | [PNG](../target/shots/pr5-b37/deprecated-light.png) | pending-user |

### PR-5 bar sheet

Shot observations apply to both themes. Passing UNIT checks do not settle LIVE
input, native glyph visibility or manual look approval. The test identifiers
below are searchable in `crates/fogbow-ui/src/` and run in the workspace suite.

| Clause | Author self-check / remaining live check | Evidence | User verdict |
|---|---|---|---|
| HC-1 | **Fix** — documentation alone has no separator, but the deprecated card's separator crosses the last diagnostic line. One card contains both sections. | [Hover dark](../target/shots/pr5-b37/hover-doc-dark.png), [light](../target/shots/pr5-b37/hover-doc-light.png); [deprecated dark](../target/shots/pr5-b37/deprecated-dark.png), [light](../target/shots/pr5-b37/deprecated-light.png); `documentation_joins_a_visible_diagnostic_card_in_place`, `card_shows_documentation_without_diagnostics` | pending-user |
| HC-2 | Pass for the clause — fenced TypeScript uses the code fill and syntax inks; inline code is monospace with no fill. **Fix** separately: paragraph text around inline code has large gaps and awkward wraps. | [Dark](../target/shots/pr5-b37/hover-doc-dark.png), [light](../target/shots/pr5-b37/hover-doc-light.png); `markdown_blocks_paint_with_their_tokens`, `a_typescript_code_block_is_coloured_with_syntax_tokens` | pending-user |
| HC-3 | Pass — the Session reference link is blue and underlined. Physical URL tooltip/click remains pending. | [Dark](../target/shots/pr5-b37/hover-doc-dark.png), [light](../target/shots/pr5-b37/hover-doc-light.png); `markdown_blocks_paint_with_their_tokens` | pending-user |
| HC-4 UNIT | Pass (UNIT) — capped height, internal thumb and pointer scrolling; no tall-card scene claimed. | `a_card_taller_than_the_limit_scrolls_under_the_pointer` | pending-user |
| HC-5 UNIT | Pass (UNIT) — below-caret placement and bottom-edge flip preserve the caret line. | `show_hover_anchors_the_card_below_the_caret_line`, `show_hover_flips_above_at_the_bottom_of_the_editor` | pending-user |
| SG-1 | Pass — the signature panel is above the caret line and leaves it uncovered. | [Dark](../target/shots/pr5-b37/signature-dark.png), [light](../target/shots/pr5-b37/signature-light.png); `popup_sits_above_the_caret_line` | pending-user |
| SG-2 | Pass — only `id: SessionId` is primary and bold within the signature label. | [Dark](../target/shots/pr5-b37/signature-dark.png), [light](../target/shots/pr5-b37/signature-light.png); `active_parameter_is_the_only_emphasised_run` | pending-user |
| SG-3 | Pass — `2 of 3` appears at the right of the label. | [Dark](../target/shots/pr5-b37/signature-dark.png), [light](../target/shots/pr5-b37/signature-light.png); `second_signature_shows_two_of_three` | pending-user |
| SG-4 LIVE | pending-user — native Telex composition must preserve the content and leave the marked text and caret line uncovered. | Live gate line 3 below | pending-user |
| US-1 | Pass (UNIT); native write-fill comparison **not demonstrated**. Read fills are visible; the pinned server supplies no Write ranges for this scene. This is the recorded server-data limitation, not a shot pass. | [Dark](../target/shots/pr5-b37/usages-dark.png), [light](../target/shots/pr5-b37/usages-light.png); `read_and_write_ranges_use_their_tokens` | pending-user |
| US-2 | Pass (UNIT) for both paint orders; selection overlap visible. Find-over-usage is **not demonstrated**: find is `#cache`, usages are `id`. | [Dark](../target/shots/pr5-b37/usages-dark.png), [light](../target/shots/pr5-b37/usages-light.png); `find_match_fill_is_painted_above_a_usage_fill`, `selection_is_painted_above_a_usage_fill` | pending-user |
| US-3 | Pass — usage text keeps its syntax ink. | [Dark](../target/shots/pr5-b37/usages-dark.png), [light](../target/shots/pr5-b37/usages-light.png) | pending-user |
| SY-1 | Pass — displayed symbol kinds have their letter glyphs and syntax inks; UNIT covers the row contract. | [Structure dark](../target/shots/pr5-b37/file-structure-dark.png), [light](../target/shots/pr5-b37/file-structure-light.png); [workspace dark](../target/shots/pr5-b37/workspace-symbols-dark.png), [light](../target/shots/pr5-b37/workspace-symbols-light.png); `a_symbol_row_paints_its_kind_glyph_name_and_secondary_text` | pending-user |
| SY-2 | Pass — children indent by level and `load` is selected for the caret's containing symbol. | [Dark](../target/shots/pr5-b37/file-structure-dark.png), [light](../target/shots/pr5-b37/file-structure-light.png); `file_structure_lists_symbols_in_document_order_with_indentation`, `the_symbol_containing_the_caret_is_selected_first` | pending-user |
| SY-3 | Pass — `ret` yields flat rows with blue matches and muted ancestors. | [Dark](../target/shots/pr5-b37/file-structure-query-dark.png), [light](../target/shots/pr5-b37/file-structure-query-light.png); `typing_filters_by_name_and_shows_ancestors_as_secondary_text` | pending-user |
| SY-4 | Pass (UNIT); relative path and line visible. Container prefix **not demonstrated** because the server supplies none for these rows. | [Dark](../target/shots/pr5-b37/workspace-symbols-dark.png), [light](../target/shots/pr5-b37/workspace-symbols-light.png); `a_row_shows_container_and_relative_path_with_line` | pending-user |
| SY-5 UNIT | Pass (UNIT) — loading, empty-file, query hint, delayed searching, no-results and unavailable rows. | `loading_row_shows_until_the_answer_arrives`, `a_file_without_symbols_says_so`, `an_empty_query_sends_nothing_and_shows_the_hint`, `searching_shows_only_after_the_delay`, `no_results_says_so`, `a_failed_structure_request_shows_unavailable`, `a_failed_symbol_request_shows_unavailable` | pending-user |
| TG-1 | Pass — path and line shown; both target lines are present because their document is open. UNIT also checks absent line text for unopened documents. | [Dark](../target/shots/pr5-b37/targets-dark.png), [light](../target/shots/pr5-b37/targets-light.png); `a_target_row_shows_the_line_text_only_for_open_documents` | pending-user |
| PW-1 | Pass for placement, count glyphs and actual counts `2 / 0`; **Fix** for the widget contents required by AM: both navigation chevrons are invisible in both themes. | [Dark](../target/shots/pr5-b37/problems-dark.png), [light](../target/shots/pr5-b37/problems-light.png); `widget_shows_error_and_warning_counts_of_the_active_document` | pending-user |
| PW-2 UNIT | Pass (UNIT) — hidden without errors/warnings, below the open find bar. | `widget_is_hidden_without_errors_or_warnings`, `widget_stays_inside_the_editor_region_with_the_find_bar_open` | pending-user |
| PW-3 UNIT / LIVE | Pass (UNIT) — action tooltip names and effective keys; physical hover remains pending-user. | `buttons_show_their_action_tooltips`; live tooltip line below | pending-user |
| PM-1 | Pass — red marks track the two actual error lines; UNIT checks proportional placement, severity inks and excluded hints. | [Dark](../target/shots/pr5-b37/problems-dark.png), [light](../target/shots/pr5-b37/problems-light.png); `one_mark_per_problem_line_at_its_proportional_height`, `marks_use_their_severity_tokens`, `hints_are_not_marked` | pending-user |
| PM-2 UNIT | Pass (UNIT) — marks remain without the thumb, and the thumb paints above them. | `marks_are_painted_while_the_thumb_is_hidden`, `the_thumb_is_painted_above_the_marks` | pending-user |
| DP-1 | Pass — `loadSession` is struck through in its own ink and keeps its diagnostic underline. | [Dark](../target/shots/pr5-b37/deprecated-dark.png), [light](../target/shots/pr5-b37/deprecated-light.png); `deprecated_tag_strikes_through_only_its_range_and_keeps_its_severity_underline` | pending-user |
| SV-1 UNIT | Pass (UNIT) — stopped then starting status, never the old stopped state after restart; live recovery remains pending. | `status_reads_starting_right_after_restart_and_never_the_old_stopped` | pending-user |

### PR-5 live input checklist

The first **seven lines are the Gate before PR-6** from the accepted plan.
Under the standing autonomous-checkpoint directive, these manual checks are
collected for the user's final M2 review and no longer gate progress. The
coordinator owns the combined `manual-checks.md` and eventual
`decisions-pr5-user-check.md`; this table keeps the full requested observations
ready without treating synthetic tests as physical-input results.

| Live input / observation line | User result |
|---|---|
| Gate before PR-6 — 1: Gõ Nhanh on: type `tiếng việt` as a string argument inside a call; the signature popup stays steady and the document contains exactly that text. | pending-user |
| Gate before PR-6 — 2: type `useState(`; the signature appears, no diacritics are introduced, and Gõ Nhanh restoring the English word causes no popup flicker. | pending-user |
| Gate before PR-6 — 3: macOS Telex composing inside a call: the signature panel leaves the marked-text underline and caret line uncovered (SG-4). | pending-user |
| Gate before PR-6 — 4: press a key while a hover card shows; it hides without losing any character of a Telex word. | pending-user |
| Gate before PR-6 — 5: type `tiếng` in File Structure; the query filters the list. | pending-user |
| Gate before PR-6 — 6: type `tiếng` in Go to Symbol; the visible query is sent and results update. | pending-user |
| Gate before PR-6 — 7: Gõ Nhanh on, rest the caret on a symbol; usages appear, and typing next to them keeps every other highlight on its letters. | pending-user |
| F1 reaches Fogbow and opens Show Hover (Fn with F1 on a laptop keyboard). | pending-user |
| F8 reaches Fogbow and runs Next Problem (Fn with F8 on a laptop keyboard). | pending-user |
| ⇧F8 reaches Fogbow and runs Previous Problem (Fn with F8 on a laptop keyboard). | pending-user |
| ⌘F12 reaches Fogbow and runs Go to Implementation. | pending-user |
| ⇧⌘F12 reaches Fogbow and runs Go to Type Definition. | pending-user |
| ⇧⌘O reaches Fogbow and opens File Structure. | pending-user |
| ⌘T reaches Fogbow and opens Go to Symbol. | pending-user |
| ⇧⌘Space reaches Fogbow and invokes Signature Help. | pending-user |
| Physical mouse: rest on a symbol, move into the card, scroll it, rest on a link and read the real URL tooltip; check allowed link opening. | pending-user |
| Physical trackpad: rest on a symbol, move into the card, scroll it, rest on a link and read the real URL tooltip. | pending-user |
| Sweep the pointer across code; no frame hitch occurs. | pending-user |
| Move the caret through usages; highlights do not flicker and reappear after ⌘/ on a line. | pending-user |
| Scrollbar problem marks stay visible while the thumb appears and disappears. | pending-user |
| Hover both widget buttons: `Previous Problem (⇧F8)` and `Next Problem (F8)` tooltips appear (PW-3). | pending-user |
| Run **Restart Language Server** with a [TypeScript-served tab](language-features.md#typescript-server-memory) active and verify diagnostics return. | pending-user |
| Quit during a restart; `pgrep -f tsserver` prints nothing. | pending-user |
| Review all nine scenes in both themes against the approved mocks and every bar clause; record Approve or Fix. | pending-user |
| Capture untouched originals on a 2× display and record the actual native scale and dimensions. | pending-user |

## PR-6 completion review — 2026-11-24

Author self-check only. Manual look approval and physical input remain
**pending-user** under the standing autonomous-checkpoint directive. Passing
UNIT checks and synthetic marked-text captures do not establish live IME behavior.

Release rebuilt at source `9f0717e286ce5777051b6d9285cfba7718d50372`;
frozen `target/release/fogbow` SHA-256:
`e518ec6250f638f2baa2d6bb6e5375709bffe69f9e52a050651009e01502cf8a`.
Its bytes match the release that produced the existing 26 originals in the
scene item at `a64174b`; no application source changed between those commits.
These originals are reused, not described as newly taken captures.

To reproduce the capture command with Python bytecode disabled:

```sh
PYTHONDONTWRITEBYTECODE=1 scripts/shots.sh pr6 completion-member completion-doc completion-doc-narrow completion-flip completion-with-signature completion-auto-import completion-deprecated completion-long completion-telex completion-multi-caret snippet-session completion-tsx completion-empty
```

All originals are **2880×1800 at scale 2×**, with owned bounds exactly
**1440×900 points**. The main display is the built-in Color LCD, 3024×1964
Retina; the DELL P2319H at 60 Hz and DELL P2425H at 100 Hz are secondary.
The captures and embedded color profiles are untouched: no crop, resize,
resampling, repaint, color conversion or re-encoding. Byte-for-byte evidence
copies, app logs, owned-window sidecars and a SHA-256 manifest are retained in
`<plans>/reports/cook-b46-evidence/`.
The native size validator and manifest comparison pass for all 26 originals.

### PR-6 scene inventory and mock comparison

Every original below was opened beside its approved mock, in both themes.
The 13 capture scenes are the inventory below. Member names, details, module
paths, document contents, after-insets and the illustrated candidate window
are illustrative in the mocks. Real pinned-server data is retained in the shots.
The fourteenth scene, the kind sheet, is reference-only and carried by KS-1 UNIT:
[dark](design/reference/tempest-m2-dark-completion-kind-sheet.png) and
[light](design/reference/tempest-m2-light-completion-kind-sheet.png).
The accepted plan requests 26 native PNGs, not a manufactured kind-sheet capture.

| Scene / theme | Approved mock | Untouched native original | User verdict |
|---|---|---|---|
| completion-member / dark | [Mock](design/reference/tempest-m2-dark-completion-member.png) | [PNG](../target/shots/pr6/completion-member-dark.png) | pending-user |
| completion-member / light | [Mock](design/reference/tempest-m2-light-completion-member.png) | [PNG](../target/shots/pr6/completion-member-light.png) | pending-user |
| completion-doc / dark | [Mock](design/reference/tempest-m2-dark-completion-doc.png) | [PNG](../target/shots/pr6/completion-doc-dark.png) | pending-user |
| completion-doc / light | [Mock](design/reference/tempest-m2-light-completion-doc.png) | [PNG](../target/shots/pr6/completion-doc-light.png) | pending-user |
| completion-doc-narrow / dark | [Mock](design/reference/tempest-m2-dark-completion-doc-narrow.png) | [PNG](../target/shots/pr6/completion-doc-narrow-dark.png) | pending-user |
| completion-doc-narrow / light | [Mock](design/reference/tempest-m2-light-completion-doc-narrow.png) | [PNG](../target/shots/pr6/completion-doc-narrow-light.png) | pending-user |
| completion-flip / dark | [Mock](design/reference/tempest-m2-dark-completion-flip.png) | [PNG](../target/shots/pr6/completion-flip-dark.png) | pending-user |
| completion-flip / light | [Mock](design/reference/tempest-m2-light-completion-flip.png) | [PNG](../target/shots/pr6/completion-flip-light.png) | pending-user |
| completion-with-signature / dark | [Mock](design/reference/tempest-m2-dark-completion-with-signature.png) | [PNG](../target/shots/pr6/completion-with-signature-dark.png) | pending-user |
| completion-with-signature / light | [Mock](design/reference/tempest-m2-light-completion-with-signature.png) | [PNG](../target/shots/pr6/completion-with-signature-light.png) | pending-user |
| completion-auto-import / dark | [Mock](design/reference/tempest-m2-dark-completion-auto-import.png) | [PNG](../target/shots/pr6/completion-auto-import-dark.png) | pending-user |
| completion-auto-import / light | [Mock](design/reference/tempest-m2-light-completion-auto-import.png) | [PNG](../target/shots/pr6/completion-auto-import-light.png) | pending-user |
| completion-deprecated / dark | [Mock](design/reference/tempest-m2-dark-completion-deprecated.png) | [PNG](../target/shots/pr6/completion-deprecated-dark.png) | pending-user |
| completion-deprecated / light | [Mock](design/reference/tempest-m2-light-completion-deprecated.png) | [PNG](../target/shots/pr6/completion-deprecated-light.png) | pending-user |
| completion-long / dark | [Mock](design/reference/tempest-m2-dark-completion-long.png) | [PNG](../target/shots/pr6/completion-long-dark.png) | pending-user |
| completion-long / light | [Mock](design/reference/tempest-m2-light-completion-long.png) | [PNG](../target/shots/pr6/completion-long-light.png) | pending-user |
| completion-telex / dark | [Mock](design/reference/tempest-m2-dark-completion-telex.png) | [PNG](../target/shots/pr6/completion-telex-dark.png) | pending-user |
| completion-telex / light | [Mock](design/reference/tempest-m2-light-completion-telex.png) | [PNG](../target/shots/pr6/completion-telex-light.png) | pending-user |
| completion-multi-caret / dark | [Mock](design/reference/tempest-m2-dark-completion-multi-caret.png) | [PNG](../target/shots/pr6/completion-multi-caret-dark.png) | pending-user |
| completion-multi-caret / light | [Mock](design/reference/tempest-m2-light-completion-multi-caret.png) | [PNG](../target/shots/pr6/completion-multi-caret-light.png) | pending-user |
| snippet-session / dark | [Mock](design/reference/tempest-m2-dark-snippet-session.png) | [PNG](../target/shots/pr6/snippet-session-dark.png) | pending-user |
| snippet-session / light | [Mock](design/reference/tempest-m2-light-snippet-session.png) | [PNG](../target/shots/pr6/snippet-session-light.png) | pending-user |
| completion-tsx / dark | [Mock](design/reference/tempest-m2-dark-completion-tsx.png) | [PNG](../target/shots/pr6/completion-tsx-dark.png) | pending-user |
| completion-tsx / light | [Mock](design/reference/tempest-m2-light-completion-tsx.png) | [PNG](../target/shots/pr6/completion-tsx-light.png) | pending-user |
| completion-empty / dark | [Mock](design/reference/tempest-m2-dark-completion-empty.png) | [PNG](../target/shots/pr6/completion-empty-dark.png) | pending-user |
| completion-empty / light | [Mock](design/reference/tempest-m2-light-completion-empty.png) | [PNG](../target/shots/pr6/completion-empty-light.png) | pending-user |

### PR-6 bar sheet

Shot observations apply to both themes. All 14 clauses have a result below;
behavior that a still image cannot demonstrate has searchable named tests.
No failing self-check was found. A future failing self-check must read **Fix**
and stop acceptance; pending-user is reserved for the deferred live review.

| Clause | Author self-check / remaining live check | Evidence | User verdict |
|---|---|---|---|
| CP-1 | Pass — list below the caret line, label at the word start, kind glyphs, blue matched graphemes, selected first row and ten visible rows. | [Dark](../target/shots/pr6/completion-member-dark.png), [Light](../target/shots/pr6/completion-member-light.png); `popup_sits_below_the_line_with_the_label_at_the_word_start`; `matched_graphemes_use_picker_match` | pending-user |
| CP-2 | Pass — right-side panel, top alignment and gap, mono resolved detail, separator, markdown and fenced code fill. | [Dark](../target/shots/pr6/completion-doc-dark.png), [Light](../target/shots/pr6/completion-doc-light.png); `the_documentation_panel_shows_the_resolved_detail_and_markdown` | pending-user |
| CP-3 | Pass — panel stacks below and left-aligns with the list; neither the list nor caret line is covered. | [Dark](../target/shots/pr6/completion-doc-narrow-dark.png), [Light](../target/shots/pr6/completion-doc-narrow-light.png); `the_documentation_panel_stacks_under_the_list_without_room_beside_it` | pending-user |
| CP-4 | Pass — list flips above the bottom caret line; signature help is suppressed. The resolved-detail panel stays beside the list. | [Dark](../target/shots/pr6/completion-flip-dark.png), [Light](../target/shots/pr6/completion-flip-light.png); `popup_flips_above_near_the_bottom_and_hides_signature_help` | pending-user |
| CP-5 | Pass — signature above, list and its detail panel below; no rectangle overlap. | [Dark](../target/shots/pr6/completion-with-signature-dark.png), [Light](../target/shots/pr6/completion-with-signature-light.png); `completion_and_signature_help_show_together` | pending-user |
| CP-6 | Pass for the visible list — selected format row names ./format as its module detail. Accept plus import and one-step undo are UNIT evidence; physical input is live line 7. | [Dark](../target/shots/pr6/completion-auto-import-dark.png), [Light](../target/shots/pr6/completion-auto-import-light.png); `accepting_an_unimported_export_adds_its_import_in_the_same_transaction`; `undo_removes_the_text_and_the_import_together` | pending-user |
| CP-7 | Pass — selected loadSession is struck through in its own ink; resolved detail is legible. The unselected-row case is UNIT evidence. | [Dark](../target/shots/pr6/completion-deprecated-dark.png), [Light](../target/shots/pr6/completion-deprecated-light.png); `a_deprecated_row_is_struck_through` | pending-user |
| CP-8 | Pass — the long label ends in an ellipsis at maximum list width; ten of twelve rows and an internal thumb show. The pinned server supplies no inline detail for this property; simultaneous long-label/detail clearance is UNIT evidence. | [Dark](../target/shots/pr6/completion-long-dark.png), [Light](../target/shots/pr6/completion-long-light.png); `a_long_label_ends_in_an_ellipsis`; `only_visible_rows_are_laid_out` | pending-user |
| CP-9 LIVE | Pass (UNIT and synthetic preedit shot); pending-user for real Telex — marked ế leaves the line uncovered. The shot alone does not prove unchanged rows across frames or a native candidate window. | [Dark](../target/shots/pr6/completion-telex-dark.png), [Light](../target/shots/pr6/completion-telex-light.png); `an_open_popup_keeps_rows_and_selection_during_a_composition`; `marked_text_sends_no_request_and_does_not_filter` | pending-user |
| CP-10 | Pass for the primary anchor — one popup at the primary of three carets; lower carets are occluded by the list in these shots. Three-caret state and equal accepted text are UNIT evidence; physical Telex is live line 5. | [Dark](../target/shots/pr6/completion-multi-caret-dark.png), [Light](../target/shots/pr6/completion-multi-caret-light.png); `several_carets_keep_the_popup_at_the_primary`; `accept_replaces_the_same_word_at_every_caret` | pending-user |
| SN-1 | Pass — two accepted format calls, both value stops selected with violet outlines above selection, both options stops filled. Each stop has two ranges. | [Dark](../target/shots/pr6/snippet-session-dark.png), [Light](../target/shots/pr6/snippet-session-light.png); `placeholder_fills_and_the_active_outline_use_their_tokens_and_paint_order`; `a_snippet_at_two_carets_gives_each_stop_two_ranges` | pending-user |
| CP-11 | Pass — view.tsx shows the title property glyph below the attribute word; its string type is in the adjacent resolved panel. The server supplies no inline row detail here; row-detail rendering is covered with CP-8 UNIT evidence. | [Dark](../target/shots/pr6/completion-tsx-dark.png), [Light](../target/shots/pr6/completion-tsx-light.png); `tsx_attribute_completion_accepts_and_its_snippet_steps` | pending-user |
| CP-12 | Pass — one muted No suggestions row below the caret line at label x, with no glyph or selectable item. | [Dark](../target/shots/pr6/completion-empty-dark.png), [Light](../target/shots/pr6/completion-empty-light.png); `the_manual_empty_answer_shows_no_suggestions` | pending-user |
| KS-1 UNIT | Pass (UNIT) — every kind uses the approved glyph and ink; unknown kinds use the variable glyph. The kind sheet is a reference, not a native scene. | [Dark mock](design/reference/tempest-m2-dark-completion-kind-sheet.png), [light mock](design/reference/tempest-m2-light-completion-kind-sheet.png); `every_completion_kind_maps_to_its_glyph_and_ink` | pending-user |

### PR-6 live input checklist

These eight lines are copied to the PR-6 section of the external
`manual-checks.md` for the user's final M2 session. Results must be Approve,
Fix or pending-user; none is blank. No OS shortcut or input-source setting
was changed for this record.

| Live input / observation line | User result |
|---|---|
| 1: Type a Telex word inside a member completion: rows, selection and position stay steady while marked text exists, with no request or filtering. | pending-user |
| 2: With Gõ Nhanh and the popup open, rewrite tieng → tiếng, including a rewrite spread over several frames; no lost text or popup flicker. | pending-user |
| 3: Type English identifiers with Gõ Nhanh on; no unwanted diacritics or changed accepted identifier. | pending-user |
| 4: Press physical ⌃Space with the macOS input-source shortcut on and off; Trigger Completion reaches Fogbow in each configuration. | pending-user |
| 5: Accept at three carets with Telex; matching text is inserted at each caret and the primary remains primary. | pending-user |
| 6: Tab and Shift-Tab through a snippet with Vietnamese placeholder text, including mirrored stops; final Tab reaches $0 and ends the session. | pending-user |
| 7: Accept an auto-import, then undo once; both the inserted call and the import disappear together. | pending-user |
| 8: Observe where the macOS candidate window lands over the list; it may cover the top-left and the list must not move (D-7). | pending-user |
| Look review of all 14 reference scenes in both Squall themes against these originals and KS-1 UNIT evidence. | pending-user |

## PR-8 workbench review — 2026-11-25

Author self-check of the supplied release originals. Visual findings are
recorded below. User look approval and the hands-on checklist remain
**pending-user**.

The Manager built the release at source
`710690cf6cdfb1a2d03e82ed98dff1d16faf8c7f`. The frozen
`target/release/fogbow` SHA-256 is
`394352a3c03572e2dac5b70cc790a43cf40fd1e79756eeb3ef041a59b4ff9282`.
The hash matches all 22 capture sidecars.

Manager capture command, from the worktree root with the prepared fixture:

```sh
env -u MallocNanoZone PATH="$PWD/fixtures/ts-sample/node_modules/.bin:$PATH" PYTHONDONTWRITEBYTECODE=1 FOGBOW_SHOTS_BINARY=target/release/fogbow scripts/shots.sh pr8 tree-new-file tree-rename tree-rename-telex tree-rename-error status-file status-file-readonly typescript-picker typescript-picker-untrusted menu-open-recent dialog-trash tree-reveal
```

All 22 originals decode as **2880×1800 PNGs at 2×**, with sidecar window
bounds of **1440×900 points** and embedded ICC profiles. The review used
the supplied originals without changing the binary or the captures.

### PR-8 scene inventory and mock comparison

The 18 D1 mocks are in the main checkout under
`plans/261119-1733-m2-daily-coding/design/pr8/`. The matching file is
`tempest-m2-{dark,light}-<scene>.png` at 1440×900. Each pair was opened
side by side, with a closer look at the affected widget. The two D2
additions, Trash and Reveal, were checked against the approved behavior
and visual conventions. D1 supplied no dedicated mocks for those scenes.

| Scene | Dark original / author verdict | Light original / author verdict | Clause | User verdict |
|---|---|---|---|---|
| `tree-new-file` | [PNG](../target/shots/pr8/tree-new-file-dark.png) · Difference (low) | [PNG](../target/shots/pr8/tree-new-file-light.png) · Difference (low) | W03 inline row | pending-user |
| `tree-rename` | [PNG](../target/shots/pr8/tree-rename-dark.png) · Difference (low) | [PNG](../target/shots/pr8/tree-rename-light.png) · Difference (low) | W03 inline row, selection | pending-user |
| `tree-rename-telex` | [PNG](../target/shots/pr8/tree-rename-telex-dark.png) · Difference (low), live candidate pending | [PNG](../target/shots/pr8/tree-rename-telex-light.png) · Difference (low), live candidate pending | W03 inline row, composition | pending-user |
| `tree-rename-error` | [PNG](../target/shots/pr8/tree-rename-error-dark.png) · **Fix (medium)** | [PNG](../target/shots/pr8/tree-rename-error-light.png) · **Fix (medium)** | W03 validation | pending-user |
| `status-file` | [PNG](../target/shots/pr8/status-file-dark.png) · Pass | [PNG](../target/shots/pr8/status-file-light.png) · Pass | W06 order, C09 running version | pending-user |
| `status-file-readonly` | [PNG](../target/shots/pr8/status-file-readonly-dark.png) · Pass | [PNG](../target/shots/pr8/status-file-readonly-light.png) · Pass | W06 read-only state | pending-user |
| `typescript-picker` | [PNG](../target/shots/pr8/typescript-picker-dark.png) · **Fix (low)** | [PNG](../target/shots/pr8/typescript-picker-light.png) · **Fix (low)** | C09 picker hierarchy | pending-user |
| `typescript-picker-untrusted` | [PNG](../target/shots/pr8/typescript-picker-untrusted-dark.png) · **Fix (low)** | [PNG](../target/shots/pr8/typescript-picker-untrusted-light.png) · **Fix (low)** | C09 picker hierarchy, trust | pending-user |
| `menu-open-recent` | [PNG](../target/shots/pr8/menu-open-recent-dark.png) · **Fix (medium)** | [PNG](../target/shots/pr8/menu-open-recent-light.png) · **Fix (medium)** | W10 toolbar submenu | pending-user |
| `dialog-trash` | [PNG](../target/shots/pr8/dialog-trash-dark.png) · Visible clauses pass | [PNG](../target/shots/pr8/dialog-trash-light.png) · Visible clauses pass | W03 dirty Trash, S2 | pending-user |
| `tree-reveal` | [PNG](../target/shots/pr8/tree-reveal-dark.png) · Visible clauses pass | [PNG](../target/shots/pr8/tree-reveal-light.png) · Visible clauses pass | E10 reveal | pending-user |
| Native File › Open Recent (AppKit, screenshot-only clause) | No AppKit image supplied | No AppKit image supplied | W10 native submenu | pending-user |

### PR-8 bar sheet

The findings apply to both Squall themes. The preceding table links the
release evidence. The D1 contrast report records 1,244 passing checks and
zero failures for its token pairs. The disabled Project row and trust
reason are informational at 2.48:1 in dark and 2.35:1 in light. The
contrast report measures the specified token pairs. The visual review
records cases where the release uses a different text hierarchy.

| Clause | Author self-check / remaining live check | User verdict |
|---|---|---|
| W03 inline placement, field and focus | **Difference (low)** — release uses one TypeScript icon at the sibling indent and a field that fills the remaining tree width. The mock has two glyphs, an inset field and a selection band behind the edit row. In New File, the release adds a distinct row above its siblings, shows `snapshot.ts` with the caret after the name, and leaves `store.ts` active. Rename replaces the file row in place. The focus border and editor fill are visible in both themes. | pending-user |
| W03 stem selection | Pass for the clause — `store` is highlighted and `.ts` stays outside the selection. The common field layout difference is recorded above. | pending-user |
| W03 marked text and candidate | Pass for the synthetic underline — `tiế` is underlined inside the field and `.ts` remains outside the mark. The mock illustrates a candidate popup below the field. The release scene injects marked text and shows no OS candidate popup. Placement, Enter, click-away and Escape at the physical IME remain live lines 1–2. | pending-user |
| W03 collision error | **Fix (medium)** — the red border, retained `types.ts` text and red message below the row are visible. The native copy, “An item with this name already exists”, cuts off mid-word at default tree width. The mock’s `types.ts`-specific message is also clipped. The validation clause needs a fully readable reason in the default panel. | pending-user |
| W03 ignore and refresh | Both captures of the standard fixture omit `node_modules`. Watcher updates, ignore-rule changes and rename effects occur over time. Related tests include `editing_gitignore_hides_the_newly_ignored_row` and `new_file_from_the_tree_menu_creates_opens_and_selects_it`. | pending-user |
| W03 dirty Trash (S2) | Visible clauses pass — a single modal dims the editor and shows the unsaved count and path plus **Cancel** and **Move to Trash and discard**. Cancel has the yellow focus ring. The scratch path is shortened with the filename still visible. Finder Trash, Put Back and physical Enter remain live line 3. | pending-user |
| W06 file segments and order | Pass — `LF`, `UTF-8` and `4 spaces` precede the full 27 MB notice, which is immediately before the caret position. The release uses the actual large fixture and a caret value of `1:1`. The mock uses illustrative editor contents and `28:18`. | pending-user |
| W06 read-only and switches | Pass for the visible clauses — `CRLF`, `Not UTF-8`, `4 spaces` and the lock appear in order before `1:1`. The scratch fixture uses CRLF, an allowed variant of the mock’s LF, and appears under its temporary path. Tooltip copy and active-tab changes are live line 7. | pending-user |
| C09 running version | Pass — the left server widget shows the ready dot and `TypeScript 5.9.3`. The still image shows the running-version label. Restart and settings preservation remain live line 6. | pending-user |
| C09 trusted and untrusted picker | Picker position, heading, three rows and right-aligned `Current` match D1. Trusted Project is selected and current. In the untrusted scene, Automatic is selected and current, and the dimmed Project row shows `Requires a trusted folder`. **Fix (low)** — in the trusted Project row and both enabled server rows, version/path details are part of the primary label ink with dash or parentheses. D1 gives those details separate secondary ink. Trust gating and the S9 rollback stay in live line 6. | pending-user |
| W10 toolbar Open Recent | The parent menu shows the four expected actions, divider, ⌘O and submenu arrow. The child menu opens beside Open Recent and shows `jest-sample`, `cypress-sample`, then `karma-sample`; the release highlights the first child. **Fix (medium)** — names and parent paths share a single primary-ink label. The real path strings are longer than D1’s examples, and the ellipses remove the parent suffix that helps distinguish projects with the same name. D1 gives the paths their own muted, right-aligned labels. | pending-user |
| W10 native menu and folder chooser | AppKit File › Open Recent is a screenshot-only clause in the approved design. The supplied `menu-open-recent` PNGs show the in-app toolbar menu. Native menu appearance, the actual menu click and the folder chooser remain unverified. Related coverage includes `the_recent_project_action_is_available_and_reaches_the_window` and `cancelling_the_folder_chooser_changes_nothing`. See live lines 4–5. | pending-user |
| E10 revealed row (N5) | Visible clauses pass — the Project panel is open, `src/session` is expanded and `store.ts` is selected in view. A still image shows the end state. Scroll, keyboard focus and the physical shortcut are live line 8. Related coverage includes `reveal_expands_ancestors_selects_and_scrolls_to_the_active_file`. | pending-user |

### PR-8 final release comparison — 2026-11-25

The `710690c` comparison above records the first D3 pass. The final
self-check compares all 22 captures with the 18 current D1 mocks in both
Squall themes, using whole windows and widget details at the same logical
scale. Trash and Reveal have no dedicated D1 mocks, so their verdicts cover
the visible design clauses. All user verdicts are pending.

| Capture set under `target/shots/` | Release source commit | Binary SHA-256 from capture sidecars | PNGs |
|---|---|---|---|
| `pr8-final/` | `ba63f988de4584e1baa67b4b69c75be9e20d38fc` | `111f08d53bfb5429376ceaa0a039d08c2f1e2e312d03656397117ba64ea7ffc6` | 12 at 2880×1800 (2×) |
| `pr8-final-rest3/` | `ba63f988de4584e1baa67b4b69c75be9e20d38fc` | `111f08d53bfb5429376ceaa0a039d08c2f1e2e312d03656397117ba64ea7ffc6` | 6 at 2880×1800 (2×) |
| `pr8-final-picker/` | `8f8fa716fa73fc06bf5ae30b369d582e57adf44e` | `c72b1f7f57894e406aced96d68298f31eec8088b5c2589a0cffa3ffaa17c6eb1` | 4 at 1440×900 (1×) |

Every capture shows a 1440×900-point window. The picker scenes timed out
at `ba63f98`. At `8f8fa71`, scene readiness identifies picker rows by SDK
source and both scenes captured in both themes. The main display changed
before that run, yielding 1× picker PNGs. The picker verdicts cover the
visible layout and text hierarchy. Judge the picker at 2× live during
look approval.

| Scene | Squall Dark | Squall Light | Final clause comparison |
|---|---|---|---|
| `tree-new-file` | [PNG](../target/shots/pr8-final/tree-new-file-dark.png) · Difference (low) | [PNG](../target/shots/pr8-final/tree-new-file-light.png) · Difference (low) | W03. A distinct `snapshot.ts` row appears above its siblings with a focus border. The light capture shows the caret after the name. The caret is absent from the dark still, as in the first dark capture. `store.ts` remains active. The inline field layout still differs from D1. |
| `tree-rename` | [PNG](../target/shots/pr8-final/tree-rename-dark.png) · Difference (low) | [PNG](../target/shots/pr8-final/tree-rename-light.png) · Difference (low) | W03. The focused editor replaces `store.ts` in place. The `store` stem is selected and `.ts` stays outside the selection. The inline field layout still differs from D1. |
| `tree-rename-telex` | [PNG](../target/shots/pr8-final/tree-rename-telex-dark.png) · Difference (low), candidate pending | [PNG](../target/shots/pr8-final/tree-rename-telex-light.png) · Difference (low), candidate pending | W03. The synthetic underline marks `tiế` and `.ts` stays outside the mark. The inline field layout still differs from D1. The mock’s OS candidate window needs live input. |
| `tree-rename-error` | [PNG](../target/shots/pr8-final/tree-rename-error-dark.png) · Difference (low) | [PNG](../target/shots/pr8-final/tree-rename-error-light.png) · Difference (low) | W03. The red border retains `types.ts` and the full “Name already exists” message fits below the row. The release caret sits at the stem boundary as in the first capture. D1 draws it after the full name. The inline field layout also differs. |
| `status-file` | [PNG](../target/shots/pr8-final/status-file-dark.png) · Pass | [PNG](../target/shots/pr8-final/status-file-light.png) · Pass | W06/C09. `LF`, `UTF-8` and `4 spaces` precede the full 27 MB notice immediately before the caret position. The ready dot and `TypeScript 5.9.3` appear at left. The actual large-file fixture shows `1:1`. D1 illustrates `28:18`. |
| `status-file-readonly` | [PNG](../target/shots/pr8-final/status-file-readonly-dark.png) · Pass | [PNG](../target/shots/pr8-final/status-file-readonly-light.png) · Pass | W06. `CRLF`, `Not UTF-8`, `4 spaces` and the lock precede `1:1`. CRLF is the allowed alternative to the mock’s LF. The active `bad-utf8.ts` tab shows a lock and the window title gives its scratch path. |
| `typescript-picker` | [PNG](../target/shots/pr8-final-picker/typescript-picker-dark.png) · Pass at 1× | [PNG](../target/shots/pr8-final-picker/typescript-picker-light.png) · Pass at 1× | C09. The heading and three rows match D1. Project is selected and marked `Current` at right. The Project path and version and the launcher version use secondary ink. |
| `typescript-picker-untrusted` | [PNG](../target/shots/pr8-final-picker/typescript-picker-untrusted-dark.png) · Pass at 1× | [PNG](../target/shots/pr8-final-picker/typescript-picker-untrusted-light.png) · Pass at 1× | C09. The same heading and row order are visible. Automatic is selected and marked `Current` at right. The dimmed Project row carries `Requires a trusted folder`. The enabled launcher’s version uses secondary ink. |
| `menu-open-recent` | [Debug PNG](../target/shots/pr8-recent-names-debug/menu-open-recent-dark.png) · **Resolved at 1× in debug** | [Debug PNG](../target/shots/pr8-recent-names-debug/menu-open-recent-light.png) · **Resolved at 1× in debug** | W10. Four toolbar actions, the divider, ⌘O and the submenu arrow match D1. The child menu opens alongside Open Recent, highlights its first row and preserves the order. `4f5e614` restores all three project names in full. The muted parent paths ellipsize at the start and retain `m2-pr8-workbench/fixtures`. The release capture of `menu-open-recent` at the final head is pending the Manager release gate and the user live look approval. |
| `dialog-trash` | [PNG](../target/shots/pr8-final-rest3/dialog-trash-dark.png) · Visible clauses pass | [PNG](../target/shots/pr8-final-rest3/dialog-trash-light.png) · Visible clauses pass | W03/S2. One dimming modal shows the dirty-file count and a path ending in `session/store.ts`. Cancel has the yellow focus ring and the discard action is visible. |
| `tree-reveal` | [PNG](../target/shots/pr8-final-rest3/tree-reveal-dark.png) · Visible clauses pass | [PNG](../target/shots/pr8-final-rest3/tree-reveal-light.png) · Visible clauses pass | E10. The Project panel is open with `src/session` expanded and `store.ts` selected in view. |
| Native File › Open Recent (AppKit) | Evidence missing | Evidence missing | W10. AppKit appearance and the actual menu click remain pending as part of live line 5. |

| D3 finding | Final result in both themes |
|---|---|
| W03 collision message truncation | **Resolved in the capture.** “Name already exists” fits the default panel and matches the updated mock. The full-message hover tooltip remains unverified. |
| W10 Open Recent path treatment | **Resolved for the path labels.** Muted parent labels have their own column and ellipsize at the start, leaving the suffix readable. The overall scene has the new name-truncation finding below. |
| C09 picker metadata ink | **Resolved at 1×.** Trusted Project details and both enabled launcher versions use secondary ink as in the updated mocks. |
| W03 inline field layout | **Unresolved (low).** All four inline scenes use a single aligned icon, a field filling the remaining width and no selection band behind the edit row. D1 shows two glyphs, a more inset field and a band. |

**W10 project-name truncation (medium). Resolved by `4f5e614`.** The
earlier release PNGs show `jest-sa…`, `cypress-s…` and `karma-s…`.
[Squall Dark](../target/shots/pr8-final-rest3/menu-open-recent-dark.png) ·
[Squall Light](../target/shots/pr8-final-rest3/menu-open-recent-light.png)

The GPUI layout test `recent_project_rows_keep_full_names_and_truncate_paths`
passes with the fix. Both 1440×900 (1×) debug PNGs linked in the scene row
show `jest-sample`, `cypress-sample` and `karma-sample` in full, with start
ellipses on the muted parent paths and `m2-pr8-workbench/fixtures` visible
in each row.

The standard fixture tree omits `node_modules` in the visible rows.
Watcher refresh and ignore-rule changes, the collision tooltip, the OS
candidate and other interactions still require live checks.

### PR-8 live input checklist

The external M2 `manual-checks.md` carries these rows for the user's final
review. Record Approve, Fix or pending-user.

| Live input / observation line | User result |
|---|---|
| 1. **New File** — With Gõ Nhanh and Telex, compose `tiếng việt.ts` in the tree. Check the underline and candidate window at the row. With a mark active, Enter commits only the mark and the next Enter creates and opens the correctly named file. In fresh attempts, click away while composing and check the complete valid name is created, then press Escape while composing and check no file or stray text appears. | pending-user |
| 2. **Rename** — With Gõ Nhanh and Telex, check the stem is preselected and composing replaces it while preserving `.ts`. Try Enter with a mark then Enter again, click-away with a mark, and Escape with a mark in separate attempts. Check the first Enter commits only the mark, click-away validates the complete name, and Escape leaves the original file and tab with no stray text. Check candidate placement at the row. | pending-user |
| 3. **Trash and Put Back** — In a disposable project, move a file and a folder to Trash, verify both in Finder Trash, and use Finder’s Put Back to restore them. Check that no Automation prompt appears. For a modified open file, check the two-button dialog opens with Cancel focused, bare Enter cancels, and explicit Move to Trash and discard closes the tab. | pending-user |
| 4. **Folder chooser** — Press ⌘O, verify the native panel selects one folder, and check Cancel leaves the project and tabs in place. Choose a new folder and verify the same window updates its title and tree and shows the new folder’s trust prompt. With a dirty tab, verify Cancel in the save prompt keeps the old project. | pending-user |
| 5. **Open Recent** — In AppKit File › Open Recent, inspect populated and empty states. Check at most ten most-recent-first `name — ~/parent` entries, a disabled empty submenu and the same rows in the toolbar. Click an entry to switch the current window. Choose a missing folder and verify the notice and removal from both menus. | pending-user |
| 6. **TypeScript version and rollback (S9)** — Open Select TypeScript Version…, choose Project in a trusted folder and verify tsserver restarts and the widget reports the running version. Check that `settings.json` keeps comments and other keys. In an untrusted folder, verify Project is disabled with its reason and no project-local server starts. Choose **Automatic before running an older build or reverting C09**, and verify it removes `typescript.tsdk` from the shared settings file. Older builds reject that key. | pending-user |
| 7. **File status** — Switch between a valid CRLF file, an LF file and a read-only invalid UTF-8 file. Check the ending, encoding, configured indentation, lock and reason tooltips. With a large file active, check the notice is immediately before the caret position. Close all document tabs and check the file segments disappear. | pending-user |
| 8. **Reveal (N5)** — Open a nested file with the tree hidden. Run Reveal in Project Tree from the command palette and check that the panel opens, ancestors expand, and the selected file scrolls into view and receives tree focus. Try physical ⌥F1 (Option-F1). On a Mac laptop without fn-lock, it may open Display settings via the brightness key. The palette is the primary route. | pending-user |
| 9. **Look approval** — Review the PR-8 release originals in both themes against the D1 mocks and the clause findings above. Review AppKit File › Open Recent separately. | pending-user |

## PR-7 folding review — 2026-11-26

The merged release at `db721a3` supplied all 20 fold captures. The
`target/release/fogbow` SHA-256 was recorded before capture and verified
afterward.

```text
2ac79a46c7bcbd8e83dab2d376734527e98e13e07d0bc8a24522ec654bbb1fba
```

### Capture setup

The recorded 1× set used the GIGABYTE G24F as main at 1920×1080 and
60 Hz. Each untouched PNG is 1440×900 pixels for a 1440×900-point owned
window. The sidecars record native scale and binary identity. The driver
matched a submitted fold generation to each scene before reporting ready,
including the preview generation for Telex. The DELL P2419H was the
secondary 1× display. The original PNGs, capture manifest and comparison
logs are archived under
`<plans>/reports/cook-b59-evidence/`.

The **2× visual slot is NOT RUN (display)**. At final review, use a native
2× display with the 1440×900-point app window. With the prepared fixture
and the binary frozen and hashed before capture, run the scene set in
both themes via [the capture runner](../scripts/shots.py).

```sh
shasum -a 256 "$FOGBOW_SHOTS_BINARY"
env -u MallocNanoZone FOGBOW_MEASURE=1 scripts/shots.sh pr7-2x \
  fold-collapsed fold-closer-on-body-row fold-chevrons-hover fold-nested \
  fold-jsx-imports-comment fold-diagnostic fold-selection fold-telex \
  fold-caret-placeholder fold-zoom
```

Set `FOGBOW_SHOTS_BINARY` to the frozen executable and put
`fixtures/ts-sample/node_modules/.bin` on `PATH` before running these
commands. Keep the 20 original 2880×1800 PNGs, their sidecars and fold
submission logs. Record the actual scale and native dimensions. The
[performance slots](performance-measurement.md#pr-7-folding-performance-record)
use a separate setup with the DELL P2425H as main at 100 Hz.

### Scene comparison

Both themes were checked against the approved folding mocks with the
closer-spacing amendment. The product scenes use the prepared session
fixture and small purpose-built documents. File contents, line numbers,
tabs and shell readouts consequently differ in some scenes. The approved
mocks are under
`<plans>/261119-1733-m2-daily-coding/design/pr7/`.

| Scene | Dark original | Light original | Findings in both themes |
|---|---|---|---|
| `fold-collapsed` | [PNG](../target/shots/pr7/fold-collapsed-dark.png) | [PNG](../target/shots/pr7/fold-collapsed-light.png) | The function and object have opaque capsules with a distinct gap between ellipsis and brace. The folded `if` shows an ellipsis alone. The next visible row is `} else {`. The numbered gutter retains physical rows and the chevrons sit between the numbers and text. |
| `fold-closer-on-body-row` | [PNG](../target/shots/pr7/fold-closer-on-body-row-dark.png) | [PNG](../target/shots/pr7/fold-closer-on-body-row-light.png) | The row ending in a call and closing brace is hidden. The capsule contains the ellipsis and brace only. The gutter jumps from row 1 to row 4, where the next statement is visible. |
| `fold-chevrons-hover` | [PNG](../target/shots/pr7/fold-chevrons-hover-dark.png) | [PNG](../target/shots/pr7/fold-chevrons-hover-light.png) | Right-facing folded chevrons and down-facing expandable chevrons share the same gutter strip. The hovered chevron at `async load` has more contrast. The diagnostic card and red markers leave that strip legible. The mock annotates the full-row target, which the platform mouse test exercises. Pointer entry and the strip boundaries remain live checks. |
| `fold-nested` | [PNG](../target/shots/pr7/fold-nested-dark.png) | [PNG](../target/shots/pr7/fold-nested-light.png) | The outer header and adjacent `function next` stay visible with expandable chevrons. The inner loop retains its right-facing chevron and brace capsule, and the following return row is visible. |
| `fold-jsx-imports-comment` | [PNG](../target/shots/pr7/fold-jsx-imports-comment-dark.png) | [PNG](../target/shots/pr7/fold-jsx-imports-comment-light.png) | The grouped imports start on the first row of a multi-row import and use an ellipsis alone. The comment retains `*/` and the JSX element retains `</div>` inside their capsules, spaced from the ellipsis. |
| `fold-diagnostic` | [PNG](../target/shots/pr7/fold-diagnostic-dark.png) | [PNG](../target/shots/pr7/fold-diagnostic-light.png) | The hidden error gives the brace capsule a distinct error tint. The red marker on the same header stays in the diagnostic lane, separate from the right-facing chevron. The scrollbar has an error mark for the hidden range and a separate mark for the fixture's visible diagnostic. |
| `fold-selection` | [PNG](../target/shots/pr7/fold-selection-dark.png) | [PNG](../target/shots/pr7/fold-selection-light.png) | The selection spans the hidden block, reaches the next visible row and leaves the opaque capsule legible. The native fixture has a separate primary caret and current-line band on row 7. A multi-line primary selection suppresses that band under the editor's existing rule. |
| `fold-telex` | [PNG](../target/shots/pr7/fold-telex-dark.png) | [PNG](../target/shots/pr7/fold-telex-light.png) | The underlined `tiế` stays on the header. Compared with the caret scene, the capsule shifts right and the folded body stays hidden. The candidate window shown in the mock needs the live Gõ Nhanh check. |
| `fold-caret-placeholder` | [PNG](../target/shots/pr7/fold-caret-placeholder-dark.png) | [PNG](../target/shots/pr7/fold-caret-placeholder-light.png) | The caret remains at the header end to the left of the capsule, with a visible gap. The physical row number, current-line band and folded chevron align on that row. |
| `fold-zoom` | [PNG](../target/shots/pr7/fold-zoom-dark.png) | [PNG](../target/shots/pr7/fold-zoom-light.png) | At maximum editor zoom, the pills and internal spacing grow with the type. The chevrons remain centered inside the 16 px gutter strip with clear separation from the numbers and text. The strip stays the width of the existing gutter padding and its height follows the zoomed row. |

The same binary recaptured `main`, `multi-caret`, `completion-member`
and `problems`. All eight no-fold originals matched the corresponding
same-display CP-7M baseline pixel for pixel. The reference comparison
and originals are in the capture archive.

### PR-7 live input checklist

| Live input or observation | User result |
|---|---|
| **Gõ Nhanh on a folded header.** Compose with Telex at the header end. Check the underlined mark and the capsule sliding right. Escape preserves the fold. Committing at the anchor unfolds it. | pending-user |
| **Gõ Nhanh below a fold.** Compose on the first visible row below a fold. Check that the mark and committed text stay on that row and the fold above survives. | pending-user |
| **Candidate window.** Check that the live macOS candidate window opens under the visible composition row at the header and below the fold. | pending-user |
| **Physical keys.** On the user's input source, press ⌥⌘[, ⌥⌘], ⇧⌥⌘[ and ⇧⌥⌘] for Fold, Unfold, Fold All and Unfold All. | pending-user |
| **Trackpad.** Click chevrons toward the top and bottom of their full-row strip at default and maximum zoom. Check the boundary with line numbers, the diagnostic lane and text, and check that hover ink follows the pointer. Click the capsule and check that it unfolds without moving the caret or starting selection. | pending-user |
| **New Line Below.** Run it on a folded header and check that it unfolds and opens the new line directly beneath the header. | pending-user |
| **Look approval.** Compare both themes of all ten scenes with the approved mocks, then review the pending native 2× set when available. | pending-user |

## M4 run surfaces review — 2026-11-26

Compare all 15 scenes in Squall Dark and Squall Light using the same release
binary. The mocks are under `plans/261126-0010-m4-ui-terminal-run/design/` in
the main checkout, named `tempest-m4-{dark,light}-<scene>.png`. The scenes use
fixed transcripts and UI state. Live process and input checks follow below.
[Scene registry](../crates/fogbow-ui/src/state/scenes.rs) · [Capture script](../scripts/shots.py)

### M4 scene inventory

| Scene | Squall Dark | Squall Light | Visible check |
|---|---|---|---|
| `dock-empty` | pending-user | pending-user | Run opens below the editor with a readable empty state. |
| `dock-terminal` | pending-user | pending-user | One shell tab, prompt, coloured listing, cursor and all 16 ANSI colours. |
| `dock-terminal-untrusted` | pending-user | pending-user | The terminal header shows **Untrusted folder · shell only**. |
| `dock-terminal-telex` | pending-user | pending-user | The marked `tiếng` is underlined at the terminal caret. |
| `dock-terminal-selection` | pending-user | pending-user | Two session tabs and a continuous selection across multiple rows. |
| `run-running` | pending-user | pending-user | Running `build` shows a frozen elapsed time, ANSI output and enabled Stop. |
| `run-failed` | pending-user | pending-user | Successful `build` tab and selected `test` tab showing **Exited 1** and failure output. |
| `npm-scripts` | pending-user | pending-user | Two package groups, a selected script and available run controls. |
| `npm-scripts-untrusted` | pending-user | pending-user | Scripts remain visible with disabled run controls and a readable trust notice. |
| `run-dialog-script` | pending-user | pending-user | A Script entry is selected, with Name, Package and Script controls. |
| `run-dialog-command-invalid` | pending-user | pending-user | The Command entry has a blank command line, error icon and validation message. |
| `run-dialog-telex` | pending-user | pending-user | The Name field shows the underlined mark `chạy thử`. |
| `run-selector-menu` | pending-user | pending-user | Saved `build`, dimmed temporary `dev`, Edit Configurations and Save Configuration. |
| `run-dev-server` | pending-user | pending-user | Vite banner in the console, `http://localhost:5173/` in the header and Open in Browser. |
| `services` | pending-user | pending-user | npm scripts and Commands groups, different run states, selected dev server URL and embedded console. |

### M4 bar sheet

| Surface | Check in both themes | User verdict |
|---|---|---|
| Dock | Compare the full-width dock above the status bar. Check alignment of the resize edge, tool tabs, selected tab indicator and hide control. Check that the editor remains usable at both height limits. | pending-user |
| Terminal | Check cell alignment, all ANSI swatches, cursor, selection and marked-text underline against the mocks. At fractional scale, look for seams between adjoining cell backgrounds. Check Vietnamese, CJK and emoji alignment live. | pending-user |
| Run | Check that the active tab, elapsed time, exit state, Stop and Rerun are easy to identify. Compare progress redraw and colour from both streams live. | pending-user |
| npm Scripts | Check package hierarchy, selected script and action alignment. In the untrusted scene, check the disabled controls and trust notice. | pending-user |
| Configurations | Check the modal, selected entry, field focus, validation icon and readable error. Check the toolbar menu’s selected row and the temporary row’s quieter treatment. Native candidate position and focus changes are live checks. | pending-user |
| Dev server and Services | Check the URL against the console transcript. Check group headings, status text, selected row, row controls and console alignment. | pending-user |

### Existing scene baselines

Compare the selector label and the nine-button stripe wherever the existing
scenes show the workbench. Check `tooltip-disabled` for the Run tooltip on the
`toolbar-run` control. Check `specimen` for the 16 added ANSI swatches and six
added icons.

| Existing captures | Scenes |
|---|---|
| Workbench and project | `shell`, `main`, `tree-stress`, `tree-long-name`, `project-hidden`, `tree-new-file`, `tree-rename`, `tree-rename-telex`, `tree-rename-error`, `tree-reveal`, `status-file`, `status-file-readonly`, `status-not-found`, `syntax-tsx`, `large-file` |
| Navigation and editing | `hover-doc`, `signature`, `usages`, `file-structure`, `file-structure-query`, `workspace-symbols`, `targets`, `problems`, `deprecated`, `find-bar`, `replace`, `find-no-results`, `find-invalid-regex`, `find-in-selection`, `multi-caret`, `occurrences` |
| Pickers and completion | `palette`, `quick-open`, `recent-files`, `go-to-line`, `switcher`, `completion-member`, `completion-doc`, `completion-doc-narrow`, `completion-flip`, `completion-with-signature`, `completion-auto-import`, `completion-deprecated`, `completion-long`, `completion-telex`, `completion-multi-caret`, `snippet-session`, `completion-tsx`, `completion-empty`, `typescript-picker`, `typescript-picker-untrusted` |
| Menus, dialogs and tooltips | `settings-error`, `menu-project`, `menu-open-recent`, `menu-context-tab`, `menu-context-editor`, `menu-context-tree`, `dialog-trust`, `dialog-quit`, `dialog-conflict`, `dialog-dirty-close`, `dialog-trash`, `tooltip-live`, `tooltip-disabled` |
| Theme specimen | `specimen` |

### M4 live input checklist

These lines mirror the main checkout’s milestone `manual-checks.md`. Record
Approve, Fix or pending-user.

| Live input or observation | User result |
|---|---|
| 2. **Dock** — Try ⌥F12, ⌘4 and ⇧Esc from the editor, tree and find bar. Drag the top edge to both limits and resize the window with the dock tall. Check focus after each key. | pending-user |
| 3. **Terminal output** — Launch from Finder and check the interactive login shell’s `.zshrc` PATH. Try `ls -G`, `git log --color`, `vim`, `htop` and `less` for ANSI, alternate-screen behaviour and resize reflow. Switch to an untrusted folder with Terminal visible. Check the notice and New session button before explicitly starting the shell. | pending-user |
| 4. **Throughput** — Run `yes` for ten seconds and `cat` a file of at least 100 MB. Check frame drops, dock resize, terminal scroll, editor typing and the 10,000-line scrollback cap. | pending-user |
| 5. **Teardown** — Run a foreground `sleep 1000` in a fresh session for each attempt. Close the session, switch folders and quit. Verify the sleep process is gone after each. | pending-user |
| 6. **Terminal with Gõ Nhanh** — Launch the release from Finder and compose `echo tiếng việt`. Check the underline and candidate position at the cursor. Enter with a mark commits the text and the command stays on the prompt until the next Enter. Try Esc with a mark and focus loss with a fresh mark, which should commit once. Check the native `insertText:` and `insertNewline:` path. | pending-user |
| 7. **Terminal with Telex** — Repeat line 6 with macOS Telex. Include a word that uses Backspace replacement and check that the replacement arrives in order. | pending-user |
| 8. **Shell keys** — Try ⌃R, ⌃C, ⌃D, ⌃Z, ⌥←, ⌥→, ⌘← and ⌘→. Check Esc in vim and less and function keys in htop. | pending-user |
| 9. **Leave Terminal** — Try ⇧Esc and ⌥F12. Check that focus returns to the editor. Record the physical keys needed on a laptop without fn-lock. | pending-user |
| 9a. **Menu fall-through** — While Terminal has focus, press ⇧F8, F8, F12, ⌃G, ⌃R and ⌥F1. Verify nothing changes outside Terminal. | pending-user |
| 10. **Clipboard and scroll** — Drag across terminal rows and copy into the editor. Paste a multiline command into zsh and check it waits for submission. Check wheel scrolling in history and arrow events in the alternate screen. | pending-user |
| 11. **Menu equivalents** — In Terminal, try ⌘T, ⇧⌘], ⇧⌘[, ⌘K, ⌘C and ⌘W. Check that editor tabs and selection stay in place. In Run, verify ⌘C, ⌘V and ⌘A leave the editor alone. | pending-user |
| 12. **PATH from Finder** — Launch the release from Finder with nvm in `.zshrc` and verify npm is found. Try a shell profile that exceeds five seconds and check the fallback PATH notice. | pending-user |
| 13. **Run colour** — Run real npm, pnpm, Vite and webpack scripts. Check colour on stdout and stderr and progress bars redrawing in place. | pending-user |
| 14. **Stop and Rerun** — Use ⌘F2 and ⌘R. Check that the same Run tab clears, shows elapsed time and then exit status. Close a running result and check its process group is gone. | pending-user |
| 15. **npm Scripts** — Check workspace package grouping and run by Enter and double-click. In an untrusted folder, check that scripts stay visible and the disabled play button’s tooltip explains trust. | pending-user |
| 16. **Configuration Name IME** — With Gõ Nhanh and Telex, compose `chạy thử`. Check underline and candidate position. Enter with a mark commits once and leaves the dialog open. Esc with a fresh mark clears it before closing the dialog. | pending-user |
| 17. **Command line IME** — With both input methods, compose `echo tiếng Việt`. Check underline and candidate position. Enter commits once and leaves the dialog open. Repeat with Tab and check focus moves to Working directory. | pending-user |
| 18. **Working directory IME** — With both input methods, compose `thư mục`. Check underline and candidate position. Enter commits once and leaves the dialog open. Repeat with Tab, ⇧Tab and a click on another field. | pending-user |
| 19. **Configuration file** — Create, edit and delete entries. Check OK saves and closes, Apply saves and stays open, and Cancel preserves the last saved bytes. Check malformed input shows a position and stays untouched until save. Verify a JSONC save rewrites the file and drops comments. | pending-user |
| 20. **Toolbar run** — Launch a selection with ▶ and ⇧F10. Run it again while active and check the same tab restarts. Run an npm script, check its dimmed Temporary row and persist it with Save Configuration. Check trust tooltips on the play button and configuration rows in an untrusted folder. | pending-user |
| 21. **Physical run shortcuts** — Verify ⌃⌥R and ⇧F10 reach Fogbow on the laptop keyboard. | pending-user |
| 22. **Dev server** — Start Vite and webpack-dev-server one at a time. Check the Run URL, Open in Browser and HMR after editing a file. Record the server PID, group and port. Press ⌘F2 and verify the group is gone and the port can be bound again. | pending-user |
| 23. **Services** — Start two scripts, a command and a dev server. Open Services with ⌘8 and check grouping, states and the selected console. Use the server row’s Open in Browser, Stop and Rerun. Repeat Stop for Vite and webpack-dev-server and check the recorded groups are gone and ports are free. | pending-user |
| 24. **Existing scenes** — Compare the pre-M4 release originals with the new ones for the toolbar selector, stripe and Run tooltip. | pending-user |

## M4 Git UI review — 2026-11-26

### Git scene inventory

| Scene | Dark original | Light original | Findings in both themes |
|---|---|---|---|
| `git-worktree-trust` | pending-manager | pending-manager | The second trust prompt names the enclosing repository and explains that approval also trusts its root as a project folder. |
| `dialog-trust` | pending-manager | pending-manager | The folder-trust body now mentions Git hooks and configuration. |
| `git-gutter-markers` | pending-manager | pending-manager | Added, modified, deleted and staged runs are distinct. A marker, error dot and folded chevron share the refresh header. The flush header represents a hidden change. |
| `git-hunk-popup` | pending-manager | pending-manager | The change opens next to its row and shows the removed and added lines with both actions enabled. |
| `git-diff-side-by-side` | pending-manager | pending-manager | Rows align across both columns. Empty cells use the filler tint. The header names the comparison. |
| `git-diff-unified` | pending-manager | pending-manager | Removed lines appear above their additions. Both line number gutters remain visible. |
| `git-merge-view` | pending-manager | pending-manager | Ours, Result and Theirs show two pending chunks. The result has an editor gutter and the connector controls align to each chunk. |
| `git-merge-resolved` | pending-manager | pending-manager | Both chunks show the resolved tint and the result is available to mark resolved. |
| `git-branches-popup` | pending-manager | pending-manager | The picker opens under the branch widget. Local and Remote headings separate the rows. |
| `git-branch-actions` | pending-manager | pending-manager | Checkout, New Branch from the chosen branch and Delete share the same anchor. |
| `git-branch-new` | pending-manager | pending-manager | The branch name field shows the Telex mark and creation hint. |
| `git-widget-off` | pending-manager | pending-manager | The toolbar identifies the repository trust decision. |
| `git-sync-progress` | pending-manager | pending-manager | The spinner and status bar show a fetch from origin at 42 percent. |
| `git-sync-error` | pending-manager | pending-manager | A rejected push explains the divergence and offers Update Project. |
| `git-clone-dialog` | pending-manager | pending-manager | The URL field has focus, the Directory follows the source, and Browse and Clone are available. |
| `git-clone-progress` | pending-manager | pending-manager | The local clone shows Git progress and keeps Cancel visible. |
| `git-clone-invalid` | pending-manager | pending-manager | The missing parent explains why Clone is disabled. |
| `git-commit-window` | pending-manager | pending-manager | Staged, Unstaged and Unversioned rows appear above the message. A mixed checkbox shows a partially staged file, and the full-height Git preview shows one checked line. |
| `git-commit-composing` | pending-manager | pending-manager | The second message line shows the marked Telex text. |
| `git-commit-amend` | pending-manager | pending-manager | Amend is selected and the message shows the current commit text. |

### Git bar sheet

| Surface | Visual check | Result |
|---|---|---|
| Repository trust prompt | The repository path, folder-trust disclosure and focused Don't Trust button are legible in both Squall themes. | pending-manager |
| Change gutter | The bar and hollow outline stay separate from right-aligned numbers, diagnostic dots and the full-row fold strip. The lane appears on repository discovery. | pending-manager |
| Hunk popup | The focused button is visible and the diff backgrounds distinguish old and new lines in both Squall themes. Markers covered by the displayed hunk carry an outline. | pending-manager |
| Diff tab | The header stays in place while rows scroll. Both columns move horizontally together. The layout toggle preserves the top source line. | pending-manager |
| Merge tab | Chunk bands use `merge.conflict-background` and `merge.resolved-background`. The current controls use `fill.selected` and `focus.ring`. Hover uses `fill.hover`. Accept and ignore symbols use `text.primary` and `diag.error` respectively. Both themes check symbol contrast and the chunk fills against `surface.editor`. | pending-manager |
| Branch widget and picker | The branch and project labels fit beside the centered title. The picker stays anchored and the group headings do not receive focus. | pending-manager |
| Git sync | The spinner replaces the branch icon while Git runs. Remote, phase and percentage fit beside the caret position. | pending-manager |
| Clone dialog | Both fields and their labels align. The focus outline, disabled Clone button and validation message stay legible. | pending-manager |
| Commit dock | The panel uses `surface.chrome`. Checkboxes use `border.default` or `focus.ring` and `fill.selected` for checked and mixed states. The error strip uses `diag.error`. Git status letters use `git.added`, `git.modified`, `git.deleted`, `diag.error` and `text.muted`, checked against the dock and selected row in both themes. | pending-manager |
| Commit preview | Hunk headers use `diff.filler-background` and `editor.line-number-active`. The focused hunk uses `focus.ring`. Changed lines reuse the unified diff fills and the Commit checkbox states. The preview fills the dock from top to bottom. | pending-manager |

### Git live input checklist

| Live input or observation | User result |
|---|---|
| Open and trust a subfolder of an untrusted worktree. Check that the second prompt names the worktree root and that Escape declines it. | pending-user |
| Compose “tiếng” on a changed row, then verify the mark, gutter bar and neighboring fold chevron stay aligned when the text commits. | pending-user |
| Click a changed row while composing “tiếng”. Check that the mark commits before the popup opens. Verify Tab, Enter, Escape and an outside click in the popup. | pending-user |
| Open Show Diff from a changed file and from the hunk popup. Check layout switching, F7, Shift-F7 and horizontal trackpad scrolling in both layouts. | pending-user |
| Open a conflict in each theme, scroll across chunks with sides of different lengths, and compose “tiếng” in the result. Check the candidate position and Enter during composition. Apply a side, undo it, then check Edit as Text and Mark Resolved. | pending-user |
| Search and name a branch with Telex in both themes. Check the marked text and candidate position. The first Enter commits the mark. A second Enter opens the selected branch action list or creates the branch. | pending-user |
| Fetch and update a file remote, then cancel a held push. Verify the status line, the Cancel row, and the focused next step after a rejected push or a stopped merge. | pending-user |
| Compose “tiếng” in URL and Directory. Check that Escape drops the mark and keeps the dialog open, Tab commits before moving focus, and Enter commits before Clone can start. Clone a local repository and verify the Open and Not Now choices. | pending-user |
| In Scopes Settings Name and Pattern and in the scope picker filter, compose “tiếng” with Gõ Nhanh and Telex. Check the mark and candidate position. Try Enter, Escape and Tab in separate compositions. Enter and Tab commit in place before any action. Escape clears the mark and keeps the surface open. In Settings the count waits for committed input. | pending-user |
| Compose “tiếng” on the second line of a commit message. Check the candidate position. Enter, Cmd-Enter and Tab first commit the mark. Escape drops it and keeps the field focused. With a terminal session open, Cmd-V pastes into the message. | pending-user |
| Stage and unstage one hunk, then check and apply individual changed lines. Try the Space and Option-Cmd-A shortcuts. Double-click staged and unstaged rows, including a deleted file, and verify the comparison named in each read-only tab. | pending-user |

## M3 Search and Usages review — 2026-11-26

### Search scene inventory

| Scene | Dark original | Light original | Findings in both themes |
|---|---|---|---|
| `find-in-files-results` | pending-manager | pending-manager | File groups with one collapsed and a selected occurrence struck through after exclusion. |
| `find-in-files-empty` | pending-manager | pending-manager | Query stays visible with the No matches status. |
| `find-in-files-searching` | pending-manager | pending-manager | Searching… above partial results. |
| `find-in-files-telex` | pending-manager | pending-manager | Query displays marked tiếng. |
| `find-window-pinned-tabs` | pending-manager | pending-manager | Two pinned tabs show locks, the active tab has a read-only header, and an unpinned tab stays visible. |
| `find-window-preview` | pending-manager | pending-manager | The selected match has an outline, and a nearby match shares the source context. |
| `replace-in-files-preview` | pending-manager | pending-manager | Included rows show old → new. The excluded row alone is muted and struck through. The source pane shows the selected change in context. |
| `replace-in-files-outcome` | pending-manager | pending-manager | The outcome counts two changed files and one stale file. The stale results stay in the tree and Save All is available. |
| `scopes-settings` | pending-manager | pending-manager | Scopes lists the five built-ins and the saved scopes. The selected `src không test` pattern shows a settled preview count. |
| `scopes-settings-invalid` | pending-manager | pending-manager | The Broken row is marked invalid and the pattern field shows the parser's positioned error. |
| `scopes-find-picker` | pending-manager | pending-manager | Find shows results for `export`. The anchored picker checks `src không test` and gives disabled reasons for Changed Files and Broken. |
| `find-usages-results` | pending-manager | pending-manager | Read, Write and Import badges and counts, one collapsed group, and a selected write with its source preview. |
| `find-usages-empty` | pending-manager | pending-manager | All Places scope and the empty message for unusedHelper. |
| `usages-popup` | pending-manager | pending-manager | Eight uses from three files, with the second row selected below the caret. Check the path, usage kind and highlighted symbol in each row. |
| `usages-popup-analysing` | pending-manager | pending-manager | The symbol and Project files scope stay visible while Analysing… fills the results area. |
| `search-everywhere-all` | pending-manager | pending-manager | Check source order and More rows while scrolling through the fixed sections. |
| `search-everywhere-classes` | pending-manager | pending-manager | Classes is active. Class, interface and enum glyphs identify the workspace symbol results. |
| `search-everywhere-text` | pending-manager | pending-manager | Text is active. Highlighted snippets and file names with line numbers stay legible. |
| `search-everywhere-telex` | pending-manager | pending-manager | The query shows tiếng with its composition underline. |

### Search bar sheet

| Surface | Pass bar | State |
|---|---|---|
| Find dock header and tree | The query, toggles, mask and directory scope share one row. At the normal dock minimum, two full result rows fit. The compact layout hides the status before clipping results. | pending-manager |
| Find tabs | The active tab is distinct, long queries truncate, and the lock and three controls stay legible. | pending-manager |
| Find preview | Code and line numbers line up, the current match outline is distinct, and the pane fills the height beside the tree. | pending-manager |
| Find Usages | Kind letters remain distinct on selected rows, and each folder or package path stays legible beside the occurrence count. | pending-manager |
| Search Everywhere | The active tab is distinct from the row selection, section labels stay readable as results scroll, and long text previews truncate beside their locations. | pending-manager |

### Search live input checklist

| Input | Action | State |
|---|---|---|
| Find query, mask, and directory | Compose tiếng using Gõ Nhanh / Telex. Confirm the candidate window sits below the active field. Enter and Tab commit the mark with focus unchanged. Escape cancels the mark and leaves Find open. | pending-user |
| Find tabs | Pin a search, run a second query, and rerun after editing a matching file. With Find focused, ⌘W closes the search tab and keeps the editor tab open. | pending-user |
| Find preview | Select a match and move with ⌘⌥↓ or ⌘⌥↑. Use Tab and the page keys to scroll, then Enter to open the source. Narrow the window until the tree fills the dock. | pending-user |
| Replacement field | Compose tiếng using Gõ Nhanh / Telex. Check the candidate position. Enter and Tab commit in place. Escape cancels the mark and keeps the Find window open. | pending-user |
| Project replace | Test the inline warning and cancel. Confirm a replace across an open unsaved file and a closed file, undo the open file, and check the outcome for an externally edited file. | pending-user |
| Find Usages | Press ⌥F7 on a symbol in a TypeScript project and compare Read, Write and Import with the source. Use Enter or F4 to open the previewed usage, then rerun after inserting a line above the origin. | pending-user |
| Search Everywhere query | Compose tiếng in each tab. Enter and Tab commit the mark in place. Escape clears the mark and keeps the popup open. | pending-user |

## M5 Debug and Test UI review — 2026-11-26

### M5 scene inventory

| Scene | Dark original | Light original | Findings in both themes |
|---|---|---|---|
| `gutter-breakpoints` | pending-manager | pending-manager | An enabled disc shares the folded function header with a warning dot, a Git change bar and a chevron. The lower line shows a muted disc. |
| `debug-window-paused` | pending-manager | pending-manager | The Debugger tab shows two frames and the stepping controls are enabled. |
| `debug-console` | pending-manager | pending-manager | The Console tab shows two lines of session output in a monospace font. |
| `debug-window-empty` | pending-manager | pending-manager | The Debugger tab shows “No debug session” and disabled controls. |
| `debug-paused-line` | pending-manager | pending-manager | The paused line spans the editor. The arrow sits over the verified disc, and the previous row shows an unverified ring. |
| `debug-variables` | pending-manager | pending-manager | A selected frame and stopped thread sit beside a variable tree with expanded locals and an expanded object. Names, values and types remain legible on the selected row. |
| `debug-watches` | pending-manager | pending-manager | Watch expressions, their values and an evaluation error appear above the scope rows. |
| `debug-watch-telex` | pending-manager | pending-manager | The inline watch field shows the marked text “tiếng” above the scope rows. |
| `debug-evaluate` | pending-manager | pending-manager | The Evaluate panel is centered near the top of the editor and shows the expression, value and type. |
| `debug-evaluate-telex` | pending-manager | pending-manager | The focused Evaluate field shows the Telex mark “tiếng”. |
| `debug-quick-evaluate` | pending-manager | pending-manager | The value card is anchored to the selected expression and shows an expandable object. |
| `debug-hover-value` | pending-manager | pending-manager | Hovering the member name displays the paused value and type of `config.host`. |
| `tests-gutter-icons` | pending-manager | pending-manager | Idle, passed, failed, skipped and running icons appear in one lane. The folded header also shows a breakpoint, diagnostic dot, Git bar and chevron. |
| `tests-gutter-menu` | pending-manager | pending-manager | The highlighted Run choice sits next to the folded checkout suite's run icon. |
| `tests-window-results` | pending-manager | pending-manager | The tree shows pass, fail, skip and running glyphs with aligned durations. |
| `tests-window-failed-output` | pending-manager | pending-manager | The selected failure shows its message, source link and console lines. |
| `tests-window-empty` | pending-manager | pending-manager | The Tests tab shows “No test results”. |
| `tests-window-search-telex` | pending-manager | pending-manager | The search field shows the Telex mark “tiếng” and the matching test path. |
| `tests-subject-chooser` | pending-manager | pending-manager | The chooser shows the matched test and spec paths with the first row selected. |
| `tests-gutter-menu-debug` | pending-manager | pending-manager | The gutter menu highlights Debug directly below Run. |
| `debug-test-paused` | pending-manager | pending-manager | The Debug dock shows a child test frame and the editor highlights the verified breakpoint. |

### M5 bar sheet

| Surface | Visual check | Result |
|---|---|---|
| Breakpoint gutter | Check contrast on the editor and current line. The discs sit within the number column and leave the warning dot, change bar and fold strip visible. | pending-manager |
| Paused line | Check that the band is distinct from the current line and selection. Check that the arrow stays legible over a breakpoint disc. | pending-manager |
| Frames and variables | Check the boundary between panes, the selected rows and the indentation of the expanded object. | pending-manager |
| Test gutter | Check all five glyphs on the editor surface and current line. The line numbers, run icon, Git bar and fold strip occupy separate hit areas in test files. | pending-manager |

### M5 live input checklist

| Live input or observation | User result |
|---|---|
| Click a number, Option-click the disc, and press ⌘F8 at the primary caret. On a Git-changed row, check the left side toggles the breakpoint and the right side opens the hunk. | pending-user |
| Compose “tiếng” with Telex and click a gutter row. Check the mark commits once and the breakpoint lands on the row under the pointer. | pending-user |
| Press ⌘5 and check Debug dock focus. Try F7, F8, ⇧F8 and F9 while paused, with Terminal focused, and after Stop. | pending-user |
| Switch frames, expand an object and use the arrow keys in Variables. Step and check that surviving expansions reopen. | pending-user |
| Compose “tiếng” in Add watch. Check the candidate bounds, then press Enter to commit the mark and Enter again to save. Try Escape during composition, paste, edit and remove. | pending-user |
| Open Evaluate with ⌥F8. Compose “tiếng” and check the candidate position. Press Enter to commit, then Enter to evaluate. Try Escape during composition and click back into the source editor. | pending-user |
| While paused, select a single-line expression and press ⌥⌘F8. Expand an object. Hover a member, resume and check the card closes. Repeat with hover disabled. | pending-user |
| Open a test file with Git changes. Click the number, run icon, Git bar and chevron on the same line and check each control. Compose “tiếng” and check the candidate position before opening the Run menu. | pending-user |
| Compose “tiếng” in Tests search and check the candidate position and live matches. Press Enter to commit the mark and Escape on a new mark to restore the previous query. Test paste and return to the editor. | pending-user |

## M4 window chrome review

### Scene inventory

| Scene | Size in points | Dark original | Light original | Visual check |
|---|---|---|---|---|
| `npm-scripts-managers` | 1440×900 | pending-manager | pending-manager | The right dock shows pnpm, Yarn Berry and npm on separate package headers. |
| `run-config-manager` | 1440×900 | pending-manager | pending-manager | The configuration editor shows the selected package’s Yarn Berry label and its command preview. |
| `header-widgets` | 1440×900 | pending-manager | pending-manager | The project, branch and selected configuration are visible in one row. |
| `header-narrow` | 640×900 | pending-manager | pending-manager | Long labels truncate and the overflow chevron fits on the same row. |
| `header-overflow-menu` | 640×900 | pending-manager | pending-manager | The menu opens below the chevron and lists the collapsed widgets. |
| `header-project-menu` | 1440×900 | pending-manager | pending-manager | Ten inline recents include the marked current project above the Open Folder, Clone Repository and Close Project actions. |
| `header-running` | 1440×900 | pending-manager | pending-manager | The selected configuration shows Rerun and Stop with the Run dock hidden. |
| `welcome` | 1440×900 | pending-manager | pending-manager | The search field and the recent-project list sit above the four welcome actions. |
| `welcome-search` | 1440×900 | pending-manager | pending-manager | The active search shows the Telex mark “tiếng” and two matching projects. |
| `welcome-empty` | 1440×900 | pending-manager | pending-manager | The empty list says “No recent projects” and the project actions are available. |
| `docks-three-sides` | 1440×900 | pending-manager | pending-manager | Project, npm Scripts and Terminal are visible together on the left, right and bottom. |
| `stripe-move-menu` | 1440×900 | pending-manager | pending-manager | The menu beside the Project stripe icon shows Hide and Move to. |
| `dock-maximized` | 1440×900 | pending-manager | pending-manager | Terminal fills the workbench body and the restore control remains available. |

### Bar sheet

| Surface | Pass bar | State |
|---|---|---|
| Header | Project, branch, run configuration and controls stay in one row. At 640 points, long labels truncate without covering the traffic lights and the overflow chevron stays reachable. | pending-manager |
| Header menus and running controls | Overflow rows remain readable and anchored to the chevron. The highlighted current project and all three project actions are reachable. Rerun and Stop are distinct. | pending-manager |
| Stripes and docks | Both stripes extend through the workbench body. The left and right dock boundaries align with the editor, and the bottom dock tabs and controls remain readable. The stripe context menu is anchored to its icon. | pending-manager |
| Maximized bottom dock | Terminal occupies the body between the header and status bar. The restore control and stripes remain accessible. | pending-manager |
| Welcome | The list scrolls through all 14 seeded rows. Check the search mark, selected match, “No matching projects” when a live query misses, and “No recent projects” on an empty launch. The welcome actions stay visible. | pending-manager |
| Package managers | Manager labels remain legible beside the package names and paths. The picker labels agree with the Scripts dock, and the command preview reflects the selected manager. | pending-manager |

### Live input checklist

| Action or observation | User result |
|---|---|
| Compose “tiếng” in welcome search using Gõ Nhanh / Telex. Check the native candidate position and live filtering. During separate compositions, try Enter, Escape and Tab. Confirm Enter commits before opening a project, Escape cancels only the mark, and Tab commits before advancing focus. | pending-user |
| Drag a tool window icon between stripes and check placement, highlight and focus. | pending-user |
| Try ⌘⇧' and ⌃⌥+arrows with Terminal focused and with focus outside Terminal. Check maximize and resize behavior for each context. | pending-user |
| Start a dev server and choose Close Project. Check that the welcome screen appears in the same window and no child process survives. Relaunch the project and check the saved placements, sizes and selected windows. | pending-user |

### Existing scene baselines

Re-record these workbench scenes in both themes. The full-height stripes and always-visible right stripe shift the workbench by one 40-point stripe. The four scenes in the first row also show changed content.

| Existing captures | Scenes |
|---|---|
| Changed package headers and project menus | `npm-scripts`, `npm-scripts-untrusted`, `menu-project`, `menu-open-recent` |
| Editing and language | `hover-doc`, `signature`, `usages`, `file-structure`, `file-structure-query`, `workspace-symbols`, `targets`, `problems`, `deprecated`, `find-bar`, `replace`, `find-no-results`, `find-invalid-regex`, `find-in-selection`, `multi-caret`, `fold-collapsed`, `fold-closer-on-body-row`, `fold-chevrons-hover`, `fold-nested`, `fold-jsx-imports-comment`, `fold-diagnostic`, `fold-selection`, `fold-telex`, `fold-caret-placeholder`, `fold-zoom`, `occurrences` |
| Pickers and completion | `settings-error`, `palette`, `quick-open`, `recent-files`, `go-to-line`, `switcher`, `completion-member`, `completion-doc`, `completion-doc-narrow`, `completion-flip`, `completion-with-signature`, `completion-auto-import`, `completion-deprecated`, `completion-long`, `completion-telex`, `completion-multi-caret`, `snippet-session`, `completion-tsx`, `completion-empty` |
| Workbench, tree, menus and dialogs | `status-not-found`, `dialog-trust`, `syntax-tsx`, `large-file`, `tooltip-disabled`, `menu-context-tab`, `menu-context-editor`, `menu-context-tree`, `dialog-quit`, `dialog-conflict`, `dialog-dirty-close`, `project-hidden`, `shell`, `tooltip-live`, `main`, `tree-stress`, `tree-long-name`, `tree-new-file`, `tree-rename`, `tree-rename-telex`, `tree-rename-error`, `status-file`, `status-file-readonly`, `typescript-picker`, `typescript-picker-untrusted`, `dialog-trash`, `tree-reveal` |
| Docks, Terminal, Run and Scripts | `dock-empty`, `dock-terminal`, `dock-terminal-untrusted`, `dock-terminal-telex`, `dock-terminal-selection`, `run-running`, `run-failed`, `run-dialog-script`, `run-dialog-command-invalid`, `run-dialog-telex`, `run-selector-menu`, `run-dev-server`, `services` |
| Git | `git-worktree-trust`, `git-gutter-markers`, `git-hunk-popup`, `git-diff-side-by-side`, `git-diff-unified`, `git-merge-view`, `git-merge-resolved`, `git-branches-popup`, `git-branch-actions`, `git-branch-new`, `git-widget-off`, `git-sync-progress`, `git-sync-error`, `git-clone-dialog`, `git-clone-progress`, `git-clone-invalid`, `git-commit-window`, `git-commit-composing`, `git-commit-amend` |
| Search | `find-in-files-results`, `find-in-files-empty`, `find-in-files-searching`, `find-in-files-telex`, `find-window-pinned-tabs`, `find-window-preview`, `replace-in-files-preview`, `replace-in-files-outcome`, `find-usages-results`, `find-usages-empty`, `usages-popup`, `usages-popup-analysing`, `search-everywhere-all`, `search-everywhere-classes`, `search-everywhere-text`, `search-everywhere-telex` |
| Debug and Tests | `gutter-breakpoints`, `debug-window-paused`, `debug-console`, `debug-window-empty`, `debug-paused-line`, `debug-variables`, `debug-watches`, `debug-watch-telex`, `debug-evaluate`, `debug-evaluate-telex`, `debug-quick-evaluate`, `debug-hover-value`, `tests-gutter-icons`, `tests-gutter-menu`, `tests-window-results`, `tests-window-failed-output`, `tests-window-empty`, `tests-window-search-telex`, `tests-subject-chooser`, `tests-gutter-menu-debug`, `debug-test-paused` |
| M6 VCS UI | `git-log`, `git-revision-diff`, `git-log-filtered`, `git-log-filter-telex`, `git-log-empty`, `git-history-file`, `git-history-selection`, `git-editor-menu-git`, `git-tree-menu-git`, `git-stash-list`, `git-stash-dialog`, `git-stash-drop-confirm`, `git-annotate`, `git-annotate-hover`, `git-inline-author`, `settings-version-control`, `git-vcs-operations`, `git-vcs-operations-filtered` |

## M3 refactoring and intentions review

| Scene | Surface |
|---|---|
| `refactor-undo-conflict` | Workspace undo conflict with the affected path and Undo Others |
| `refactor-preview` | Three files with a collapsed group, an excluded edit and the selected file diff |
| `refactor-preview-conflicts` | Two conflicts before the edits, with Refactor Anyway disabled |
| `refactor-preview-stale` | Files changed bar with its Refresh button |

### Refactoring visual checks

| Surface | Check in Squall Dark and Squall Light | Result |
|---|---|---|
| Workspace undo conflict | The edited path and the Undo Others label are legible. The focus ring moves between the two choices. | pending-manager |
| Refactor Preview | Check file and edit checkboxes, collapse arrows, and the selected file's addition and removal rows. | pending-manager |
| Refactor Preview conflicts | Check the blocking and confirmation rows, conflict details, and disabled Refactor Anyway. | pending-manager |
| Stale Refactor Preview | Check that the Files changed bar, Refresh, and disabled Do Refactor are visible together. | pending-manager |

### Refactoring live input checklist

| Live input or observation | Result |
|---|---|
| Apply a language-server edit across an open file and unopened files. Press ⌘Z once and confirm every file is restored, then press ⇧⌘Z and confirm the changes return on disk. | pending-user |
| Toggle preview checkboxes with the mouse and Space, resize the dock, then switch themes while it is open. Check the selection, exclusions and diff. | pending-user |
| Open a workspace undo conflict. Press Escape to cancel. Reopen it and use Tab and Enter to choose Undo Others. | pending-user |

### Context actions

| Scene in Squall Dark and Squall Light | Check | Result |
|---|---|---|
| `intentions-popup` | Preferred quick fixes precede other quick fixes and intentions. The side pane shows the selected addition and removal. | pending-manager |
| `intentions-popup-filter-telex` | The active mark underlines tiếng in the filter and the matching action remains visible. | pending-manager |
| `intentions-popup-multi-file` | The side pane shows the affected file count and the Preview link. | pending-manager |
| `intentions-popup-no-preview` | The side pane explains that a preview is unavailable. | pending-manager |

With Gõ Nhanh enabled, type tiếng and check the candidate window against the filter caret. Enter commits the mark, Escape clears it and Tab keeps the field focused. Click a row, then check that the selected diff changes. With Find open, press ⌥Enter inside Find and again with the editor focused, then use ⌃⌘G from the editor to select all matches.

### Inline context actions

| Scene in Squall Dark and Squall Light | Check | Result |
|---|---|---|
| `intention-bulb` | An amber lightbulb follows the caret line's text. | pending-manager |
| `intention-bulb-error` | A red lightbulb follows the line with the diagnostic underline. | pending-manager |
| `intention-bulb-clamped` | The lightbulb stays on a raised pill just inside the editor's right edge. | pending-manager |

Hover over the lightbulb to see the Show Context Actions shortcut. Click it to open the popup at the lightbulb. Type steadily and confirm the bulb appears after a pause without flickering. With Gõ Nhanh active, keep tiếng marked and confirm the bulb stays hidden. Scroll the anchor out of view, then back into view.

Use `FOGBOW_LSP_LOG` with a disposable TypeScript file to count `textDocument/codeAction` requests with `triggerKind: 2` during one minute of steady typing. Compare completion latency with the existing performance rows. Investigate a rate above 60 per minute or a completion latency regression.

### Symbol rename

Review these scenes in Squall Dark and Squall Light.

| Scene | Check |
|---|---|
| `rename-in-place` | The original identifier is selected and its same-file occurrence has the active placeholder border. |
| `rename-in-place-telex` | The marked `tiếng` is underlined at the primary selection and the other occurrences keep their active border. |
| `rename-dialog` | The name field is prefilled and Rename, Preview and Cancel fit in the panel. |
| `rename-dialog-telex` | The composition underline and caret stay in the name field. |
| `rename-unavailable` | The explanation is legible and anchored beside the original caret. |

With Gõ Nhanh in Telex mode, start separate compositions for Enter, Escape and Tab in the editor and in the dialog. Enter commits the marked text and keeps rename active. Escape clears the mark and keeps rename active. Tab preserves the mark and focus.


### Refactor This

Capture these scenes in both Squall themes.

| Scene | Visual check |
| --- | --- |
| `refactor-this` | The caret anchors a titled list with numbered, grouped refactorings. |
| `refactor-this-filter-telex` | The filter shows marked “tiếng” with the input caret. |
| `refactor-scope-chooser` | The scope names are legible and the current scope is highlighted. |
| `refactor-unavailable` | The Inline notice explains that the current function cannot be inlined. |

Open the native Refactor menu between Navigate and Run. Check that the family
rows reflect availability at the current selection.

## Project Tree Move

Capture `tree-move-dialog`, `tree-move-dialog-telex`, `tree-move-error`, and
`menu-context-tree` in Squall Dark and Light. Verify the destination selection,
the Telex mark, and the inline name collision message. The tree context menu
shows Move… immediately after Rename.

Capture `tree-copy-dialog` in both themes. The Copy dialog shows the selected
name and destination fields together. Update the `menu-context-tree` baseline
to include Copy… immediately after Move….

### ESLint context actions

Capture these scenes in Squall Dark and Squall Light.

| Scene | Visual check |
| --- | --- |
| `intentions-popup-eslint` | The ESLint section follows the TypeScript rows and shows a fix, a suggestion and Fix all. The selected fix's diff appears beside the list. |
| `intentions-popup-eslint-loading` | The TypeScript action and its preview remain visible while the ESLint… row shows that linting is in progress. |

### Refactoring performance scene

| Scene in Squall Dark and Squall Light | Check | Result |
|---|---|---|
| `perf-refactor` | Check the populated action list and Refactor Preview with `FOGBOW_SCENE=perf-refactor`, `FOGBOW_MEASURE=1` and `FOGBOW_APPEARANCE` set to `dark` and `light` in turn. Use the [measurement guide](performance-measurement.md#refactoring-and-intentions) to record the five readings. | pending-manager |

## M3 code quality review — 2026-11-27

### Problems scene inventory

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `problems-window-file` | pending-manager | pending-manager | The selected diagnostic fills the row. Check severity icon, message, source and code, and line and column. |
| `problems-window-project` | pending-manager | pending-manager | The file groups show disclosure chevrons, relative paths and severity counts. |
| `problems-window-filtered` | pending-manager | pending-manager | Warnings is off. The warning row is hidden and the count stays visible. |
| `problems-window-empty` | pending-manager | pending-manager | The File tab shows “No problems in this file”. |

### Problems bar sheet

| Surface | Visual check | Result |
|---|---|---|
| Problems tree | Check selected and hovered rows across the full width, the indentation under file groups, and the contrast of each severity icon. | pending-manager |

### Problems live input checklist

| Input | Action | State |
|---|---|---|
| Problems and the editor | Open Problems with ⌘6, select a diagnostic, and jump with Enter, F4, and double-click. Compose tiếng in the editor with Problems visible. Check that Enter, Escape and Tab act only on the composition and that double-click commits it before jumping. | pending-user |

### Project Errors scene inventory

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `problems-window-project-errors` | pending-manager | pending-manager | Check the Project group, unopened-file paths and live diagnostics from the open file. |
| `problems-window-untrusted` | pending-manager | pending-manager | The Project Errors tab explains how to trust the folder. |

### ESLint scene inventory

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `eslint-diagnostic-hover` | pending-manager | pending-manager | The diagnostic card shows `eslint · no-unused-vars`. |
| `problems-window-eslint` | pending-manager | pending-manager | `src/cart.ts` groups TypeScript and ESLint messages with source and code. |
| `quality-notice` | pending-manager | pending-manager | The status bar explains why a fix was discarded. |

| Input | Action | State |
|---|---|---|
| Fix All ESLint Problems | Invoke Fix All with a Gõ Nhanh mark active and confirm the mark commits before the fix. Start a new mark while ESLint is running and confirm the fix leaves the mark and the file intact. | pending-user |

### Prettier scene inventory

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `quality-prettier-notice` | pending-manager | pending-manager | The status bar reports that project-local Prettier could not be found. |
### Debug workbench baseline after the chrome merge

Use a 1440×900 pt workbench for the Problems, ESLint, quality notice and
Prettier scenes in both Squall themes. With the right dock closed, the editor
ends at the inside edge of the 40 pt right stripe. The Project tree lives
in the left dock. The Problems button is the last button in the bottom
tool window group. Wait for the native scene-ready line before recording the
settled view.

### Actions on save scene inventory

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `save-actions-running` | pending-manager | pending-manager | The status bar shows “Running actions on save…” and a close icon. The scene reaches idle. |
| `save-actions-failed` | pending-manager | pending-manager | A warning appears in the status bar while the editor stays open. |
| `save-actions-stopped` | pending-manager | pending-manager | The warning explains that the file changed. |
| `save-actions-report` | pending-manager | pending-manager | The notice lists the steps in order with an outcome and a duration for each. |

### Actions on save bar sheet

| Surface | Visual check | Result |
|---|---|---|
| Actions on save segment | Check that the close icon remains legible beside the running label and that the warning text uses the warning color in both themes. | pending-manager |

### Actions on save live input

| Input | Action | State |
|---|---|---|
| Editor and status bar | During a slow save, cancel with × and repeat with the Command Palette. During another run, open completion and press Escape to close it. Compose tiếng with Gõ Nhanh and press Escape during a held step to check that the input method receives the key. Run a failing step and click its warning to see the report. | pending-user |

## M3 JSON Schema and breakpoints review

| Scene | Squall Dark | Squall Light | Check |
| --- | --- | --- | --- |
| `gutter-breakpoint-kinds` | pending-manager | pending-manager | Each of the three glyphs appears verified, unverified and disabled. Shape and fill distinguish the nine combinations within the original breakpoint bounds. |
| `breakpoint-popover` | pending-manager | pending-manager | A conditional breakpoint has its condition and hit count visible. |
| `breakpoint-popover-logpoint` | pending-manager | pending-manager | Suspend is off and Log message has the focus ring. |
| `breakpoint-popover-telex` | pending-manager | pending-manager | The Condition field shows the underlined Telex mark “tiếng”. |
| `breakpoint-popover-unsupported` | pending-manager | pending-manager | The adapter warning is readable under the fields. |

### Bar sheet

| Surface | Pass bar | State |
|---|---|---|
| Breakpoint popover | The popover has readable labels, fields and warning text in both themes, and a visible focus ring. It anchors below the disc and flips above near the editor's bottom edge. The original gutter widths and disc bounds stay fixed. | pending-manager |

### Live input checklist

| Action or observation | User result |
|---|---|
| Compose “tiếng” with Gõ Nhanh / Telex in Condition, Hit count and Log message. Check that the native candidate position follows the active field. Try Enter, Escape and Tab in separate compositions and check that the popover stays open and focus stays put. | pending-user |
| Right-click a disc while composing in the source editor and check that the mark commits once before Condition takes focus. | pending-user |
| Apply an edit by clicking another disc and check that the second breakpoint keeps its state. Apply another edit by clicking in the source and check that the caret moves and typing reaches the editor. | pending-user |

### JSON scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `json-diagnostics` | pending-manager | pending-manager | A package config shows two schema errors, the Problems count and the `package` segment. |
| `json-strict-comment` | pending-manager | pending-manager | Strict JSON marks the comment and trailing comma and shows **No schema**. |
| `jsonc-comments` | pending-manager | pending-manager | A VS Code settings file colours comments, accepts trailing commas and shows **No schema**. |
| `json5-highlight` | pending-manager | pending-manager | The file distinguishes unquoted keys, single-quoted strings, hex numbers, literals and comments. |
| `json-schema-offline` | pending-manager | pending-manager | The schema segment says `theme.schema (offline)` and the document has an informational mark on the URI. |
| `json-schema-mapped` | pending-manager | pending-manager | An application config shows one schema error and the `package` segment. Its tooltip identifies `json.schemas` as the source. |
| `json-settings-schema` | pending-manager | pending-manager | The editor flags a font size above the allowed range and shows the **Fogbow settings** segment. |
| `json-completion-keys` | pending-manager | pending-manager | The key list opens inside `compilerOptions` with schema documentation for `strict`. |
| `json-completion-values` | pending-manager | pending-manager | The list offers module enum values at the value after `"module": `. |
| `json-hover` | pending-manager | pending-manager | The hover card shows the bundled schema description for `name` in `package.json`. |

| Surface | Pass bar | State |
|---|---|---|
| Schema status | The segment sits after the other file metadata. The offline label uses the warning token, and the tooltip shows the URI. The bundled label's tooltip shows the URI and source. | pending-manager |
| JSON5 highlighting | Keys, strings, numbers, literals and comments remain legible in both themes. | pending-manager |
| JSON completion and hover | Compare with `completion-doc` and `hover-doc`. Check the selected row, documentation spacing, caret anchoring and readable Markdown in both themes. | pending-manager |

Re-record the `settings-error` baseline in both themes wherever its active
document shows the JSON schema segment.

### Breakpoints tab scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `debug-breakpoints-list` | pending-manager | pending-manager | Two project-relative file groups, an expanded and a collapsed chevron, condition and log summaries, a disabled checkbox and an unverified message. |
| `debug-breakpoints-empty` | pending-manager | pending-manager | With no session, both default exception filters are off and the centred message below them points to the gutter and ⌘F8. |
| `debug-breakpoints-exceptions` | pending-manager | pending-manager | The Exception Breakpoints group shows the adapter labels and descriptions. Uncaught Exceptions is on, Caught Exceptions is off, and one file group follows. |

| Surface | Pass bar | State |
|---|---|---|
| Breakpoints list | Compare with the Debug Variables tree. Selection and hover span the row, checkboxes align with each other, and long summaries truncate within the dock. | pending-manager |

Re-record these Debug dock baselines in both themes with the third tab visible.

- `debug-window-paused`, `debug-console`, `debug-window-empty`, `debug-paused-line`, `debug-variables`
- `debug-watches`, `debug-watch-telex`, `debug-evaluate`, `debug-evaluate-telex`, `debug-quick-evaluate`
- `debug-hover-value`, `debug-test-paused`

## M5 Debug console and attach review — 2026-11-28

### Scene inventory

| Scene | Dark | Light | Findings |
|---|---|---|---|
| `debug-console` | pending-manager | pending-manager | Re-record the existing stdout with the enabled input beneath it. |
| `debug-console-repl` | pending-manager | pending-manager | Check the echoed expressions, primitive result, expanded result and program-logged object, and evaluation error. |
| `debug-console-multiline` | pending-manager | pending-manager | The input shows three lines with the caret on the second. |
| `debug-console-telex` | pending-manager | pending-manager | The input shows the underlined mark “tiếng”. |
| `debug-console-completion` | pending-manager | pending-manager | The suggestions open above the input with the second row selected. |
| `debug-console-running` | pending-manager | pending-manager | The global-scope placeholder remains visible below an earlier global result. |
| `debug-attach-picker` | pending-manager | pending-manager | Check the typed target, terminal offer, and five process rows, including the disabled random-port row. |
| `debug-attach-picker-telex` | pending-manager | pending-manager | The picker query shows the underlined mark “tiếng”. |
| `debug-attach-picker-empty` | pending-manager | pending-manager | The default target stays visible above the empty scan message. |
| `debug-attached` | pending-manager | pending-manager | The paused stack is visible and Detach occupies the toolbar's final slot. |
| `terminal-debugger-offer` | pending-manager | pending-manager | The Project tree is visible and the Attach Debugger strip appears above the Node inspector transcript. |

### Bar sheet

| Surface | Pass bar | State |
|---|---|---|
| Console rows | Echoes, stdout, and evaluation errors are legible in both themes. The value rows use the Variables tree indent and chevrons. Capture once the scene reports ready. | pending-manager |
| REPL input | The focus ring, caret, and composition underline stay legible in both themes. The completion list sits above the active input and the selected row spans its width. | pending-manager |
| Attach picker | Compare with the test-subject chooser. Selection spans the row, and the PID and port align without crowding the command. The random-port and empty scan rows read as disabled. | pending-manager |
| Terminal debugger offer | Compare the endpoint text with the Run URL label. Attach Debugger and the dismiss control align above the transcript and remain distinguishable in both themes. | pending-manager |

### Live input checklist

| Action or observation | User result |
|---|---|
| Compose “tiếng” with Gõ Nhanh / Telex and check that the candidate position follows the Console input. Try Enter, Shift+Enter, Tab, Up, Down, and Escape in separate compositions. Check that each key acts on the composition only. | pending-user |
| Pause in a Node frame, submit a multiline expression, and expand an object result and a logged object. Use Up and Down to recall an expression and return to the draft. Resume, evaluate in the global scope, and try Tab after typing `process.`. | pending-user |
| Compose “tiếng” with Gõ Nhanh / Telex in the attach picker and check that the mark and candidate position follow the query. | pending-user |
| Try Enter, Tab, and Escape in separate attach picker compositions. Enter and Tab commit the mark. Escape clears the mark while the picker stays open. | pending-user |

### Structure scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `structure-window` | pending-manager | pending-manager | The left dock shows the TypeScript hierarchy with kind glyphs and Autoscroll on. The editor caret selects `currentBalance` in the tree. |
| `structure-empty` | pending-manager | pending-manager | With `README.md` active, Structure displays **No structure for this file**. |
| `structure-no-server` | pending-manager | pending-manager | With `outline.ts` active and Node.js absent from PATH, Structure displays **Language server is not running**. |

| Surface | Pass bar | State |
|---|---|---|
| Structure tree | Compare with the Project tree. Disclosure chevrons and indentation show the hierarchy, and selection and hover span the full row. Empty messages remain centred and legible in both themes. | pending-manager |

### Structure filter and sort scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `structure-filter` | pending-manager | pending-manager | The filter shows `ret`. Matching letters are highlighted and parent rows remain visible. |
| `structure-filter-telex` | pending-manager | pending-manager | The focused filter shows an underlined `tiế` composition. The tree reflects the provisional query. |
| `structure-sorted` | pending-manager | pending-manager | Sort A–Z is on, Fields is off, siblings are alphabetized and properties are hidden. |

### Breadcrumb scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `breadcrumbs-bottom` | pending-manager | pending-manager | The default strip sits below the editor and shows `NavigationLedger › currentBalance` with class and method glyphs. |
| `breadcrumbs-top` | pending-manager | pending-manager | The same path sits above the editor. The gutter and text keep their horizontal alignment. |
| `breadcrumbs-siblings` | pending-manager | pending-manager | The sibling picker opens below `currentBalance`. It shows the ledger members in source order and highlights the clicked method. |

### Call hierarchy scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `call-hierarchy-callers` | pending-manager | pending-manager | The first root is expanded. A caller is selected and the preview highlights the call in `src/navigation/callers.ts`. |
| `call-hierarchy-callees` | pending-manager | pending-manager | The Callees tab is selected. The highlighted call is in the caller file, `src/navigation/callers.ts`. |
| `call-hierarchy-recursive` | pending-manager | pending-manager | The recursive `ledgerTotal` call has a marker and a highlighted call site in `src/navigation/outline.ts`. |
| `call-hierarchy-empty` | pending-manager | pending-manager | The centred message says **Press ⌃⌥H on a symbol to see its callers**. |
| `call-hierarchy-error` | pending-manager | pending-manager | The centred message says **No symbol at the caret**. |

| Surface | Pass bar | State |
|---|---|---|
| Call hierarchy | Compare with Find Usages. Disclosure chevrons align and selection and hover span the full tree row. The preview shows the project-relative source path, line numbers and the same current and secondary highlight treatments. Check both themes. | pending-manager |

### Recent locations scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `recent-locations` | pending-manager | pending-manager | The newest place shows its project-relative path and cached breadcrumb. Each row shows four lines with the saved line marked. |
| `recent-locations-filtered` | pending-manager | pending-manager | `outline` matches the file name `outline.ts` and the import in `callers.ts`. |
| `recent-locations-telex` | pending-manager | pending-manager | The filter underlines the marked `xoá` text and keeps the matching line in `src/session/store.ts`. |
| `recent-locations-empty` | pending-manager | pending-manager | The focused filter sits above the static **No recent locations** message. |
| `recent-locations-changed` | pending-manager | pending-manager | The header reads **Recently Changed Locations** and **Show changed only** is checked. The edited `outline.ts` and `store.ts` snippets are visible. The visit to `callers.ts` is hidden. |

## M3 Inlay hints

| Scene | Appearance | Check | State |
|---|---|---|---|
| `inlay-hints` | Squall Dark | The editor shows parameter names, inferred variable and return types, and enum values. The selection spans the `timeoutMs:` hint at `500`, and the primary caret sits just after the hint at `250`. | pending-manager |
| `inlay-hints` | Squall Light | The editor shows parameter names, inferred variable and return types, and enum values. The selection spans the `timeoutMs:` hint at `500`, and the primary caret sits just after the hint at `250`. | pending-manager |
| `inlay-hints-defaults` | Squall Dark | Parameter names, return types, and enum values are visible. Variable names have no type pills. | pending-manager |
| `inlay-hints-defaults` | Squall Light | Parameter names, return types, and enum values are visible. Variable names have no type pills. | pending-manager |
| `inlay-hints-telex` | Squall Dark | The underlined `tiế` composition begins immediately after the `timeoutMs:` pill at `500`. Default hints remain visible. | pending-manager |
| `inlay-hints-telex` | Squall Light | The underlined `tiế` composition begins immediately after the `timeoutMs:` pill at `500`. Default hints remain visible. | pending-manager |

## Type Info

| Scene | Appearance | Check | State |
|---|---|---|---|
| `type-info` | Squall Dark | A syntax-coloured function type appears below the caret in `formatSize`. | pending-manager |
| `type-info` | Squall Light | A syntax-coloured function type appears below the caret in `formatSize`. | pending-manager |
| `type-info-selection` | Squall Dark | The card shows the property type and anchors at the start of the selected `parcel.size` expression. | pending-manager |
| `type-info-selection` | Squall Light | The card shows the property type and anchors at the start of the selected `parcel.size` expression. | pending-manager |
| `type-info-empty` | Squall Dark | The card at the `+` operator reads **No type information**. | pending-manager |
| `type-info-empty` | Squall Light | The card at the `+` operator reads **No type information**. | pending-manager |

## Quick Definition

| Scene | Appearance | Check | State |
|---|---|---|---|
| `quick-definition` | Squall Dark | The popup shows the project-relative path and line in `shapes.ts`, the function's JSDoc, the highlighted `formatSize` name, and **Open**. | pending-manager |
| `quick-definition` | Squall Light | The popup shows the project-relative path and line in `shapes.ts`, the function's JSDoc, the highlighted `formatSize` name, and **Open**. | pending-manager |
| `quick-definition-multi` | Squall Dark | The first declaration of `Manifest` appears with **1 of 2**, previous and next chevrons, and **Open**. | pending-manager |
| `quick-definition-multi` | Squall Light | The first declaration of `Manifest` appears with **1 of 2**, previous and next chevrons, and **Open**. | pending-manager |
| `quick-definition-empty` | Squall Dark | The popup at the number literal shows **No definition found**. | pending-manager |
| `quick-definition-empty` | Squall Light | The popup at the number literal shows **No definition found**. | pending-manager |

## M3 editor view review

### Region scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `regions-folded` | pending-manager | pending-manager | The outer region in `src/editor-view/regions.ts` shows its opening marker, name, right chevron and `⋯` pill. Both bodies and their closing markers are hidden. |
| `regions-unfolded` | pending-manager | pending-manager | Both regions and their end markers are visible. The caret is inside the outer region, and the hovered fold strip shows down chevrons. |

### Indent guide scene

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `indent-guides` | pending-manager | pending-manager | In `src/editor-view/sticky.ts`, thin guides follow the two-space indent. The stronger guide follows the caret's inner loop through its blank lines and stops at the closing level. |

### Split scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `split-right` | pending-manager | pending-manager | Both side-by-side panes show `sticky.ts`. The left pane shows a selection near the top. The focused right pane shows the caret farther down. The vertical splitter separates the tab strips and editors. |
| `split-down` | pending-manager | pending-manager | Both stacked panes show `sticky.ts`. The top pane shows a selection near the top of the file and the focused bottom pane shows the caret farther down. The horizontal splitter keeps both tab strips visible. |

### Column block scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `column-block` | pending-manager | pending-manager | The status bar shows **Column**. The rectangular selection crosses spaces, tabs, and CJK and Vietnamese text. The short row shows a caret past the line end. |
| `column-block-telex` | pending-manager | pending-manager | The status bar shows **Column** and every caret displays underlined `tiế`. The short row is padded through the block column. |

With a live macOS Vietnamese input source, compose on a rectangle that crosses a short line. Check that the candidate window follows the primary caret while all rows display the mark. Enter and Tab affect only the composition. Escape and Command+Z cancel it, preserve the block, and restore virtual space. After a commit, one Command+Z removes the text and its padding.

### Soft wrap scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `soft-wrap` | pending-manager | pending-manager | The TypeScript header wraps with one logical line number and one fold control. The fold pill follows the last display row of the header, and the following long lines wrap at the text width. |
| `soft-wrap-markdown` | pending-manager | pending-manager | The long paragraphs wrap at the text width, including the Vietnamese paragraph. Each paragraph displays one logical number. |

Resize the editor while scrolled through a long line and check that the text
at the top stays in view. Click a continuation and compose with Gõ Nhanh or
Telex. The mark and candidate window should follow that display row.

### Sticky lines scene

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `sticky-lines` | pending-manager | pending-manager | The class, method and conditional headers in `sticky.ts` are pinned below the editor padding. Each has its original line number and syntax colors. One separator sits under the last header. |

Scroll across the end of a nested scope and check that its header leaves the stack.
Hover and click a pinned header to jump to its first row, then scroll again.

### File History scenes

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `history-file` | pending-manager | pending-manager | The Project tree and History tab are visible. Three save rows have distinct times. The newest revision has full-width selection, and the diff shows the changed retry budget. |
| `history-empty` | pending-manager | pending-manager | The History tab shows **No history for this file yet** in the Revisions pane. The diff pane has no rows. |
| `history-folder` | pending-manager | pending-manager | The Project tree and folder History tab are visible. The Delete group is expanded. The deleted file has full-width selection, its stored text is compared with an empty pane, and **Restore** is visible. |
| `history-selection` | pending-manager | pending-manager | Local History shows only revisions that edited the selected retry line. The diff shows that line on both sides, with a revert chevron and **Revert Selection**. |
| `history-put-label` | pending-manager | pending-manager | The Put Label card is open over the editor with the Project tree visible. The single field shows the underlined Telex composition **tiếng**. |

### Recent Changes

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `recent-changes` | pending-manager | pending-manager | Recent Changes is open over the editor and Project tree. The newest label is selected. File paths, group file counts and relative times are legible. |
| `recent-changes-filtered` | pending-manager | pending-manager | The filter shows the underlined Telex composition **tiếng** and the list shows the matching project label. |

### History filter

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `history-filter` | pending-manager | pending-manager | The Revisions pane shows **tiếng** underlined in its filter field. One matching revision remains selected and its diff is visible. |

### Run TypeScript

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `run-ts-node` | pending-manager | pending-manager | The Project tree and `main.ts` are visible. The Run console starts with the Node.js type-stripping explanation and shows the sample output and exit status. |
| `run-ts-tsx` | pending-manager | pending-manager | The Run console explains that the project uses tsx because the detected Node.js version lacks type stripping. The sample output and exit status are visible. |

### Compile TypeScript

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `compile-ts-problems` | pending-manager | pending-manager | Project Errors shows the Compile source, a project-relative file group and two navigable compiler diagnostics. |
| `tsconfig-chooser` | pending-manager | pending-manager | The chooser shows three project-relative configs above the editor and Project tree. The first row has full-width selection. |
| `tsconfig-chooser-telex` | pending-manager | pending-manager | The filter shows the underlined composition **áp**. Only `packages/api/tsconfig.json` remains. |

### Install notice

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `install-notice` | pending-manager | pending-manager | The notice sits above the status bar and inside the right stripe, over an open editor with the bottom dock closed. The reason, **Run npm install**, **Dismiss**, and corner close control are visible. |
| `install-notice-right-dock` | pending-manager | pending-manager | The notice sits over NPM Scripts with a clear gap to the right stripe and status bar. The Project tree and editor are visible, and the bottom dock is closed. |

### Brand mark

| Scene | Squall Dark | Squall Light | What to check |
|---|---|---|---|
| `welcome` | pending-manager | pending-manager | The Fogbow mark sits left of the title, tinted with the accent colour. |
| `dialog-about` | pending-manager | pending-manager | The About dialog shows the Fogbow mark in the accent colour beside the title, with the version below and one OK button. |
| `welcome-search` | pending-manager | pending-manager | The accent-coloured Fogbow mark remains beside the title while the recent-project search is active. |
| `welcome-empty` | pending-manager | pending-manager | The accent-coloured Fogbow mark remains beside the title when there are no recent projects. |

## M3 edit assist review

### Cyclic word expansion

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `word-expansion-carets` | pending-manager | pending-manager | Three carets sit at the ends of `azimuthBearing`, `transectWidth` and `contourBand` in the last three comments of `words.ts`. The editor stays unobstructed. |

Press ⌥/ and ⌥⇧/ on a US keyboard with Gõ Nhanh off and again with it on.
Check that a live composition keeps ownership of both chords. After undo,
the next ⌥/ starts a new cycle using the restored word as the prefix.

### Paste from History

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `paste-history` | pending-manager | pending-manager | Seven entries appear newest first. The first row shows a line count and its selected state, and the preview shows the three lines of the TypeScript function. |
| `paste-history-multi` | pending-manager | pending-manager | Three rows show selection. The preview joins them in list order. |
| `paste-history-telex` | pending-manager | pending-manager | The filter shows underlined `tiế` after `area`. The two matching rows follow the committed query. |
| `paste-history-empty` | pending-manager | pending-manager | The focused filter sits above **Clipboard history is empty**. |
| `paste-history-no-match` | pending-manager | pending-manager | The filter retains `azimuth` above **No matching entries**. |

Compose Vietnamese in the filter with Gõ Nhanh and macOS Telex. Check the
underline and candidate position, then try Enter to commit the mark, Escape to
discard it and Tab to retain it. The editor and popup selection should stay put.
The `menu-context-editor` baseline now shows **Paste from History…** after **Paste**.

### Move Symbol

| Scene | Squall Dark | Squall Light | Check |
|---|---|---|---|
| `refactor-this-move` | pending-manager | pending-manager | **Move to File…** is selected in Refactor This. Its preview says **Choose a destination file**. |
| `move-symbol-chooser` | pending-manager | pending-manager | The filter shows `edit-assist`. TypeScript destinations use project-relative paths. |
| `move-symbol-chooser-telex` | pending-manager | pending-manager | The filter underlines marked `tiế` and retains the results for the committed query. |
| `move-symbol-conflict` | pending-manager | pending-manager | The chooser shows **area is already declared in src/edit-assist/geometry.ts** below the destination list. |
| `move-symbol-new-file` | pending-manager | pending-manager | The path field shows `src/edit-assist/geometry.ts` with an inline message that the path already exists. |
| `refactor-preview-move` | pending-manager | pending-manager | Refactor Preview lists the source `shapes.ts`, the importing file `usage.ts` and the created destination `area.ts`. |

Compose Vietnamese with Gõ Nhanh and macOS Telex in the destination filter and
the new-file path field. Check that Enter commits the mark and waits for a
second press to act, Escape first clears the mark and Tab retains it. Check that
the candidate window follows the active field.

## Highlighting level and Power Save Mode

| Scene | Appearance | Check | State |
|---|---|---|---|
| `highlight-level-menu` | Squall Dark | The status widget opens the level menu with a check beside **All problems** and a **Power Save Mode** row. | pending-manager |
| `highlight-level-menu` | Squall Light | The status widget opens the level menu with a check beside **All problems** and a **Power Save Mode** row. | pending-manager |
| `highlight-syntax-only` | Squall Dark | The editor shows one syntax squiggle with matching gutter and stripe marks. The status reads **Syntax only**. | pending-manager |
| `highlight-syntax-only` | Squall Light | The editor shows one syntax squiggle with matching gutter and stripe marks. The status reads **Syntax only**. | pending-manager |
| `highlight-none` | Squall Dark | The same edited buffer retains syntax colours. The gutter, stripe and editor show no error marks. The status reads **None**. | pending-manager |
| `highlight-none` | Squall Light | The same edited buffer retains syntax colours. The gutter, stripe and editor show no error marks. The status reads **None**. | pending-manager |
| `power-save-on` | Squall Dark | The editor has no inlay hints or error marks. **Power Save** is visible beside the dimmed highlighting icon. | pending-manager |
| `power-save-on` | Squall Light | The editor has no inlay hints or error marks. **Power Save** is visible beside the dimmed highlighting icon. | pending-manager |
| `project-errors-refresh` | Squall Dark | **Project Errors** shows its last report, the **Paused in Power Save Mode** note and the **Refresh** button. | pending-manager |
| `project-errors-refresh` | Squall Light | **Project Errors** shows its last report, the **Paused in Power Save Mode** note and the **Refresh** button. | pending-manager |

## TypeScript server memory

| Scene | Appearance | Check | State |
|---|---|---|---|
| `server-memory-status` | Squall Dark | The status bar shows **TypeScript 5.9.3 · 410 MB**, the highlighting icon, and **Power Save**. | pending-manager |
| `server-memory-status` | Squall Light | The status bar shows **TypeScript 5.9.3 · 410 MB**, the highlighting icon, and **Power Save**. | pending-manager |
| `server-memory-warning` | Squall Dark | **3.6 GB** uses the memory warning colour with the 4096 MB limit. | pending-manager |
| `server-memory-warning` | Squall Light | **3.6 GB** uses the memory warning colour with the 4096 MB limit. | pending-manager |
| `server-memory-menu` | Squall Dark | The TypeScript widget anchors a menu with **Restart Language Server**. | pending-manager |
| `server-memory-menu` | Squall Light | The TypeScript widget anchors a menu with **Restart Language Server**. | pending-manager |
| `server-out-of-memory` | Squall Dark | The error-tinted TypeScript notice shows the 4096 MB limit and **Restart with 6144 MB**. | pending-manager |
| `server-out-of-memory` | Squall Light | The error-tinted TypeScript notice shows the 4096 MB limit and **Restart with 6144 MB**. | pending-manager |
| `server-out-of-memory-menu` | Squall Dark | The notice label anchors a menu with **Restart with More Memory** and **Restart Language Server**. | pending-manager |
| `server-out-of-memory-menu` | Squall Light | The notice label anchors a menu with **Restart with More Memory** and **Restart Language Server**. | pending-manager |
| `server-out-of-memory-largest` | Squall Dark | The notice shows **Already at the largest limit for this Mac** beside the stopped label. | pending-manager |
| `server-out-of-memory-largest` | Squall Light | The notice shows **Already at the largest limit for this Mac** beside the stopped label. | pending-manager |
| `settings-typescript-server` | Squall Dark | The memory field shows **4096**, Automatic is unchecked, and the page shows **410 MB** in use, the running limit, **Apply**, and **Restart TypeScript Server**. | pending-manager |
| `settings-typescript-server` | Squall Light | The memory field shows **4096**, Automatic is unchecked, and the page shows **410 MB** in use, the running limit, **Apply**, and **Restart TypeScript Server**. | pending-manager |
| `settings-typescript-server-auto` | Squall Dark | **Automatic** is checked, the memory field is empty and disabled, and the page shows the automatic running limit and frozen memory readout. | pending-manager |
| `settings-typescript-server-auto` | Squall Light | **Automatic** is checked, the memory field is empty and disabled, and the page shows the automatic running limit and frozen memory readout. | pending-manager |
| `settings-memory-telex` | Squall Dark | The memory field shows underlined marked text **tiếng**. The frozen memory readout remains visible. | pending-manager |
| `settings-memory-telex` | Squall Light | The memory field shows underlined marked text **tiếng**. The frozen memory readout remains visible. | pending-manager |

## Code Style settings

| Scene | Appearance | Check | State |
|---|---|---|---|
| `settings-code-style` | Squall Dark | **Editor → Code Style** shows ten values for `src/analysis/quiet.ts`. Sources include `.editorconfig:3`, `.prettierrc`, `eslint.config.js`, Prettier defaults, and Fogbow settings. | pending-manager |
| `settings-code-style` | Squall Light | **Editor → Code Style** shows ten values for `src/analysis/quiet.ts`. Sources include `.editorconfig:3`, `.prettierrc`, `eslint.config.js`, Prettier defaults, and Fogbow settings. | pending-manager |
| `settings-code-style-unread` | Squall Dark | The trust note is visible above values from Fogbow settings and defaults. The trailing-comma row says **Not applied by the TypeScript formatter**. | pending-manager |
| `settings-code-style-unread` | Squall Light | The trust note is visible above values from Fogbow settings and defaults. The trailing-comma row says **Not applied by the TypeScript formatter**. | pending-manager |

## M6 VCS UI review

### Existing scene baselines

Re-capture the full non-perf scene set in both Squall themes with
`scripts/shots.sh <label>`.

| Existing captures | Change to check |
|---|---|
| All workbench scenes | The Git stripe button moves from the upper group to the end of the bottom group. |
| Dock, Run, Debug, Tests, Find, Problems, Services and Commit scenes with the bottom dock visible | Git appears at the end of the bottom dock tab strip. |

### Git Log and revision diff

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-log` | Squall Dark | The selected merge has a connected graph, HEAD and ref chips, author and date. The details pane shows its message and changed file. | pending-manager |
| `git-log` | Squall Light | The selected merge has a connected graph, HEAD and ref chips, author and date. The details pane shows its message and changed file. | pending-manager |
| `git-revision-diff` | Squall Dark | The side-by-side diff shows two short commit IDs and the cache change from the merge's first parent. | pending-manager |
| `git-revision-diff` | Squall Light | The side-by-side diff shows two short commit IDs and the cache change from the merge's first parent. | pending-manager |

### Git Log filters

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-log-filtered` | Squall Dark | Author and Text chips narrow the visible commits to An Nguyen's cache changes. The rows use the full width available for commit information. | pending-manager |
| `git-log-filtered` | Squall Light | Author and Text chips narrow the visible commits to An Nguyen's cache changes. The rows use the full width available for commit information. | pending-manager |
| `git-log-filter-telex` | Squall Dark | The Text filter popup shows underlined marked text **tiếng** above the original Log rows. | pending-manager |
| `git-log-filter-telex` | Squall Light | The Text filter popup shows underlined marked text **tiếng** above the original Log rows. | pending-manager |
| `git-log-empty` | Squall Dark | The Text chip remains visible above **No commits match the filters**. | pending-manager |
| `git-log-empty` | Squall Light | The Text chip remains visible above **No commits match the filters**. | pending-manager |

### Git History and context menus

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-history-file` | Squall Dark | History shows the project-relative title and the previous path for the rename. | pending-manager |
| `git-history-file` | Squall Light | History shows the project-relative title and the previous path for the rename. | pending-manager |
| `git-history-selection` | Squall Dark | The title names the line range and the uncommitted row appears above the commits that touched the range. | pending-manager |
| `git-history-selection` | Squall Light | The title names the line range and the uncommitted row appears above the commits that touched the range. | pending-manager |
| `git-editor-menu-git` | Squall Dark | The editor's Git submenu shows Show History and Show History for Selection. | pending-manager |
| `git-editor-menu-git` | Squall Light | The editor's Git submenu shows Show History and Show History for Selection. | pending-manager |
| `git-tree-menu-git` | Squall Dark | The Project tree's Git submenu shows Show History for the clicked file. | pending-manager |
| `git-tree-menu-git` | Squall Light | The Project tree's Git submenu shows Show History for the clicked file. | pending-manager |

### Stash

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-stash-list` | Squall Dark | The selected stash shows its tracked changes and the Untracked badge on the added note. | pending-manager |
| `git-stash-list` | Squall Light | The selected stash shows its tracked changes and the Untracked badge on the added note. | pending-manager |
| `git-stash-dialog` | Squall Dark | The message is visible above Keep index and Include untracked. The dialog states the worktree scope. | pending-manager |
| `git-stash-dialog` | Squall Light | The message is visible above Keep index and Include untracked. The dialog states the worktree scope. | pending-manager |
| `git-stash-drop-confirm` | Squall Dark | The confirmation identifies the stash and focuses Cancel. | pending-manager |
| `git-stash-drop-confirm` | Squall Light | The confirmation identifies the stash and focuses Cancel. | pending-manager |

### Annotate

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-annotate` | Squall Dark | Five age tints show dates and authors. The caret row shows **Not Committed Yet**. Gutter lanes align to the right of the strip. | pending-manager |
| `git-annotate` | Squall Light | Five age tints show dates and authors. The caret row shows **Not Committed Yet**. Gutter lanes align to the right of the strip. | pending-manager |
| `git-annotate-hover` | Squall Dark | The card shows the short commit ID, author, date, subject and full message. | pending-manager |
| `git-annotate-hover` | Squall Light | The card shows the short commit ID, author, date, subject and full message. | pending-manager |

The `git-editor-menu-git` scene now also shows **Annotate with Git Blame** as the last Git row.

### Inline author and Version Control settings

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-inline-author` | Squall Dark | The caret line in `src/cache.ts` ends with the author, date and subject in the inlay style. | pending-manager |
| `git-inline-author` | Squall Light | The caret line in `src/cache.ts` ends with the author, date and subject in the inlay style. | pending-manager |
| `settings-version-control` | Squall Dark | Version Control precedes Completion. Its page shows the inline author checkbox. | pending-manager |
| `settings-version-control` | Squall Light | Version Control precedes Completion. Its page shows the inline author checkbox. | pending-manager |

### VCS Operations

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-vcs-operations` | Squall Dark | The popup shows nine numbered actions and the Commit shortcut. Rollback Hunk is dimmed. | pending-manager |
| `git-vcs-operations` | Squall Light | The popup shows nine numbered actions and the Commit shortcut. Rollback Hunk is dimmed. | pending-manager |
| `git-vcs-operations-filtered` | Squall Dark | The `sta` query highlights and selects Stash Changes, which keeps its original number 6. | pending-manager |
| `git-vcs-operations-filtered` | Squall Light | The `sta` query highlights and selects Stash Changes, which keeps its original number 6. | pending-manager |

## Surround With

| Scene | Appearance | Check | State |
|---|---|---|---|
| `surround-popup-ts` | Squall Dark | The popup follows the caret beside the selected call. Fixed digits align in one column and the selected row fills the list width. | pending-manager |
| `surround-popup-ts` | Squall Light | The popup follows the caret beside the selected call. Fixed digits align in one column and the selected row fills the list width. | pending-manager |
| `surround-popup-tsx` | Squall Dark | The popup anchors beside the selected JSX child. **JSX element** shows digit 0 and the statement and expression wrappers appear disabled. | pending-manager |
| `surround-popup-tsx` | Squall Light | The popup anchors beside the selected JSX child. **JSX element** shows digit 0 and the statement and expression wrappers appear disabled. | pending-manager |
| `surround-jsx-linked` | Squall Dark | The nested JSX child is wrapped in `<div>…</div>`. Both tag names are selected. | pending-manager |
| `surround-jsx-linked` | Squall Light | The nested JSX child is wrapped in `<div>…</div>`. Both tag names are selected. | pending-manager |

## Postfix completion

| Scene | Appearance | Check | State |
|---|---|---|---|
| `postfix-popup` | Squall Dark | The completion popup shows `.for` selected and includes the server’s `forEach` suggestion beside the postfix templates. | pending-manager |
| `postfix-popup` | Squall Light | The completion popup shows `.for` selected and includes the server’s `forEach` suggestion beside the postfix templates. | pending-manager |
| `postfix-chooser` | Squall Dark | The caret-anchored list shows `forecast.today` above `base + forecast.today`. The selected expression is highlighted in the editor. | pending-manager |
| `postfix-chooser` | Squall Light | The caret-anchored list shows `forecast.today` above `base + forecast.today`. The selected expression is highlighted in the editor. | pending-manager |
| `settings-postfix` | Squall Dark | Completion follows Version Control and precedes TODO. The page shows the global checkbox and aligned template keys, descriptions, examples and checked states. | pending-manager |
| `settings-postfix` | Squall Light | Completion follows Version Control and precedes TODO. The page shows the global checkbox and aligned template keys, descriptions, examples and checked states. | pending-manager |

## Generate

| Scene | Appearance | Check | State |
|---|---|---|---|
| `generate-popup` | Squall Dark | The popup follows the class-body caret. Available commands stand out from the disabled rows and their reasons. | pending-manager |
| `generate-popup` | Squall Light | The popup follows the class-body caret. Available commands stand out from the disabled rows and their reasons. | pending-manager |
| `generate-checklist` | Squall Dark | The Constructor checklist shows both selected fields, a full-width highlight and Select all, Select none and OK. | pending-manager |
| `generate-checklist` | Squall Light | The Constructor checklist shows both selected fields, a full-width highlight and Select all, Select none and OK. | pending-manager |
| `generate-empty` | Squall Dark | The test file shows **Nothing to generate here** at the caret. | pending-manager |
| `generate-empty` | Squall Light | The test file shows **Nothing to generate here** at the caret. | pending-manager |

## Introduce Field

| Scene | Appearance | Check | State |
|---|---|---|---|
| `introduce-field-options` | Squall Dark | The caret-anchored list shows the option groups and a disabled Constructor row on the selected field initializer. | pending-manager |
| `introduce-field-options` | Squall Light | The caret-anchored list shows the option groups and a disabled Constructor row on the selected field initializer. | pending-manager |
| `introduce-field-rename` | Squall Dark | The declaration and both uses select the linked field name. | pending-manager |
| `introduce-field-rename` | Squall Light | The declaration and both uses select the linked field name. | pending-manager |

## Change Signature

| Scene | Appearance | Check | State |
|---|---|---|---|
| `change-signature-dialog` | Squall Dark | The centered form shows parameter columns, the required-parameter warning and the proposed signature. | pending-manager |
| `change-signature-dialog` | Squall Light | The centered form shows parameter columns, the required-parameter warning and the proposed signature. | pending-manager |
| `change-signature-telex` | Squall Dark | The focused parameter name cell paints the native marked text underline. | pending-manager |
| `change-signature-telex` | Squall Light | The focused parameter name cell paints the native marked text underline. | pending-manager |
| `change-signature-preview` | Squall Dark | Refactor Preview shows project-relative paths for both files and warning rows for the spread and `.call` sites. | pending-manager |
| `change-signature-preview` | Squall Light | Refactor Preview shows project-relative paths for both files and warning rows for the spread and `.call` sites. | pending-manager |

## Safe Delete

| Scene | Appearance | Check | State |
|---|---|---|---|
| `safe-delete-symbol-dialog` | Squall Dark | **Usages detected** shows two uses in one file, the comments and strings checkbox and the three decisions. Cancel has the focus ring. | pending-manager |
| `safe-delete-symbol-dialog` | Squall Light | **Usages detected** shows two uses in one file, the comments and strings checkbox and the three decisions. Cancel has the focus ring. | pending-manager |
| `safe-delete-file-dialog` | Squall Dark | The selected Project file and its importer use project-relative paths. The importer row shows the line and module specifier. | pending-manager |
| `safe-delete-file-dialog` | Squall Light | The selected Project file and its importer use project-relative paths. The importer row shows the line and module specifier. | pending-manager |

## React refactorings

| Scene | Appearance | Check | State |
|---|---|---|---|
| `extract-component-dialog` | Squall Dark | The centered form shows the selected JSX, a proposed name, the component kind and the project-relative destination. | pending-manager |
| `extract-component-dialog` | Squall Light | The centered form shows the selected JSX, a proposed name, the component kind and the project-relative destination. | pending-manager |
| `extract-component-telex` | Squall Dark | The name field shows the native Vietnamese mark and its underline. | pending-manager |
| `extract-component-telex` | Squall Light | The name field shows the native Vietnamese mark and its underline. | pending-manager |
| `react-convert-preview` | Squall Dark | Refactor Preview shows the relative counter path, the original class and the proposed function with its hook and handler. | pending-manager |
| `react-convert-preview` | Squall Light | Refactor Preview shows the relative counter path, the original class and the proposed function with its hook and handler. | pending-manager |
| `react-convert-refused` | Squall Dark | The notice names the unsupported componentDidUpdate lifecycle. The original timer class is still in the editor. | pending-manager |
| `react-convert-refused` | Squall Light | The notice names the unsupported componentDidUpdate lifecycle. The original timer class is still in the editor. | pending-manager |

## M6 web languages

| Scene | Appearance | Check | State |
|---|---|---|---|
| `web-css-highlight` | Squall Dark | `styles/app.css` shows selectors, declaration names and values, and a CSS custom property. | pending-manager |
| `web-css-highlight` | Squall Light | `styles/app.css` shows selectors, declaration names and values, and a CSS custom property. | pending-manager |
| `web-scss-highlight` | Squall Dark | `styles/theme.scss` shows `@use`, a line comment, and SCSS variables inside a nested rule. | pending-manager |
| `web-scss-highlight` | Squall Light | `styles/theme.scss` shows `@use`, a line comment, and SCSS variables inside a nested rule. | pending-manager |
| `web-less-highlight` | Squall Dark | `styles/legacy.less` shows the `@brand` declaration and reference, and the nested selector. | pending-manager |
| `web-less-highlight` | Squall Light | `styles/legacy.less` shows the `@brand` declaration and reference, and the nested selector. | pending-manager |
| `web-html-highlight` | Squall Dark | `index.html` distinguishes the doctype, tag names, attribute names and quoted values. | pending-manager |
| `web-html-highlight` | Squall Light | `index.html` distinguishes the doctype, tag names, attribute names and quoted values. | pending-manager |
| `web-css-diagnostics` | Squall Dark | The unknown CSS property is underlined in the editor and appears in Problems. | pending-manager |
| `web-css-diagnostics` | Squall Light | The unknown CSS property is underlined in the editor and appears in Problems. | pending-manager |
| `web-status-css-ready` | Squall Dark | The **CSS** segment opens a menu with **Running**, Restart and Web Languages Settings. | pending-manager |
| `web-status-css-ready` | Squall Light | The **CSS** segment opens a menu with **Running**, Restart and Web Languages Settings. | pending-manager |
| `web-status-not-installed` | Squall Dark | The **CSS · not installed** menu shows `npm i -g vscode-langservers-extracted`. | pending-manager |
| `web-status-not-installed` | Squall Light | The **CSS · not installed** menu shows `npm i -g vscode-langservers-extracted`. | pending-manager |
| `web-settings-languages` | Squall Dark | The sidebar has one **Languages** group, with Web Languages below TypeScript Server, Python below Web Languages, and Rust below Python. The bottom of **Web Languages** shows the checked Tailwind hints, Stylelint, and both Emmet options. | pending-manager |
| `web-settings-languages` | Squall Light | The sidebar has one **Languages** group, with Web Languages below TypeScript Server, Python below Web Languages, and Rust below Python. The bottom of **Web Languages** shows the checked Tailwind hints, Stylelint, and both Emmet options. | pending-manager |
| `web-css-structure` | Squall Dark | Structure shows the SCSS variable and nested rule with a disclosure chevron and full-width selection. | pending-manager |
| `web-css-structure` | Squall Light | Structure shows the SCSS variable and nested rule with a disclosure chevron and full-width selection. | pending-manager |
| `web-html-structure` | Squall Dark | Structure shows the nested HTML elements and the `main.card` label. | pending-manager |
| `web-html-structure` | Squall Light | Structure shows the nested HTML elements and the `main.card` label. | pending-manager |
| `web-css-definition-chooser` | Squall Dark | F12 on the CSS selector shows the SCSS and Less targets with project-relative paths. | pending-manager |
| `web-css-definition-chooser` | Squall Light | F12 on the CSS selector shows the SCSS and Less targets with project-relative paths. | pending-manager |
| `web-css-completion` | Squall Dark | The completion list shows `color` and CSS properties matching `col`. | pending-manager |
| `web-css-completion` | Squall Light | The completion list shows `color` and CSS properties matching `col`. | pending-manager |
| `web-html-completion` | Squall Dark | The completion list shows HTML attributes on the opening `main` tag. | pending-manager |
| `web-html-completion` | Squall Light | The completion list shows HTML attributes on the opening `main` tag. | pending-manager |
| `web-css-hover` | Squall Dark | The hover card shows the description of `color` and a CSS example. | pending-manager |
| `web-css-hover` | Squall Light | The hover card shows the description of `color` and a CSS example. | pending-manager |
| `web-css-completion-live` | Squall Dark | The pinned CSS server suggests `display` in `styles/app.css`. Run `fixtures/web-sample/prepare.sh` before capture. | pending-manager |
| `web-css-completion-live` | Squall Light | The pinned CSS server suggests `display` in `styles/app.css`. Run `fixtures/web-sample/prepare.sh` before capture. | pending-manager |
| `web-color-swatches-css` | Squall Dark | Inline squares precede all ten palette values. Translucent colours and `transparent` show the checkerboard. | pending-manager |
| `web-color-swatches-css` | Squall Light | Inline squares precede all ten palette values. Translucent colours and `transparent` show the checkerboard. | pending-manager |
| `web-color-swatches-ts` | Squall Dark | The hex, rgba and hsl strings have inline squares. The name and the string containing a phrase are plain text. | pending-manager |
| `web-color-swatches-ts` | Squall Light | The hex, rgba and hsl strings have inline squares. The name and the string containing a phrase are plain text. | pending-manager |
| `web-color-picker` | Squall Dark | The picker sits beside the hex swatch. The saturation and value square, hue strip, opacity strip and hex field are visible. | pending-manager |
| `web-color-picker` | Squall Light | The picker sits beside the hex swatch. The saturation and value square, hue strip, opacity strip and hex field are visible. | pending-manager |
| `web-color-picker-alpha` | Squall Dark | The picker sits beside the rgba swatch. The opacity track shows the checkerboard through its translucent end. | pending-manager |
| `web-color-picker-alpha` | Squall Light | The picker sits beside the rgba swatch. The opacity track shows the checkerboard through its translucent end. | pending-manager |
| `web-color-picker-telex` | Squall Dark | The picker field shows underlined marked text. The editor still shows its original hex literal. | pending-manager |
| `web-color-picker-telex` | Squall Light | The picker field shows underlined marked text. The editor still shows its original hex literal. | pending-manager |
| `web-tailwind-completion` | Squall Dark | Tailwind suggestions with colour squares precede the primary group in an HTML class value. | pending-manager |
| `web-tailwind-completion` | Squall Light | Tailwind suggestions with colour squares precede the primary group in an HTML class value. | pending-manager |
| `web-tailwind-hover` | Squall Dark | The hover card shows the generated CSS for `bg-red-500/50`. | pending-manager |
| `web-tailwind-hover` | Squall Light | The hover card shows the generated CSS for `bg-red-500/50`. | pending-manager |
| `web-tailwind-apply-diagnostic` | Squall Dark | Problems shows a Tailwind diagnostic for conflicting `@apply` utilities. | pending-manager |
| `web-tailwind-apply-diagnostic` | Squall Light | Problems shows a Tailwind diagnostic for conflicting `@apply` utilities. | pending-manager |
| `web-tailwind-unknown-class` | Squall Dark | A dotted Hint underlines `bg-gren-500` in TSX and the hover card names the unknown class. | pending-manager |
| `web-tailwind-unknown-class` | Squall Light | A dotted Hint underlines `bg-gren-500` in TSX and the hover card names the unknown class. | pending-manager |
| `web-stylelint-problems` | Squall Dark | Stylelint underlines the long hex color and lists the `color-hex-length` warning in Problems. | pending-manager |
| `web-stylelint-problems` | Squall Light | Stylelint underlines the long hex color and lists the `color-hex-length` warning in Problems. | pending-manager |
| `web-stylelint-actions` | Squall Dark | The caret popup has a Stylelint section with the rule fix and the current-file fix. | pending-manager |
| `web-stylelint-actions` | Squall Light | The caret popup has a Stylelint section with the rule fix and the current-file fix. | pending-manager |
| `web-stylelint-live` | Squall Dark | The project-local Stylelint worker underlines the long hex color and reports it in Problems. Run `fixtures/web-sample/prepare.sh` before capture. | pending-manager |
| `web-stylelint-live` | Squall Light | The project-local Stylelint worker underlines the long hex color and reports it in Problems. Run `fixtures/web-sample/prepare.sh` before capture. | pending-manager |
| `web-html-auto-close` | Squall Dark | Typing `>` inserted the closing `section` tag and left the caret between the tags. | pending-manager |
| `web-html-auto-close` | Squall Light | Typing `>` inserted the closing `section` tag and left the caret between the tags. | pending-manager |
| `web-html-tag-rename` | Squall Dark | Both `menu` tag names show the linked edit highlight and one real caret remains in the opening name. | pending-manager |
| `web-html-tag-rename` | Squall Light | Both `menu` tag names show the linked edit highlight and one real caret remains in the opening name. | pending-manager |
| `web-emmet-html-before` | Squall Dark | The caret follows `ul>li.item*3` in HTML text. | pending-manager |
| `web-emmet-html-before` | Squall Light | The caret follows `ul>li.item*3` in HTML text. | pending-manager |
| `web-emmet-html` | Squall Dark | Three list items have the `item` class. The caret is inside the first item. | pending-manager |
| `web-emmet-html` | Squall Light | Three list items have the `item` class. The caret is inside the first item. | pending-manager |
| `web-emmet-jsx-before` | Squall Dark | The caret follows `div.foo` in JSX children. | pending-manager |
| `web-emmet-jsx-before` | Squall Light | The caret follows `div.foo` in JSX children. | pending-manager |
| `web-emmet-jsx` | Squall Dark | The expanded `div` uses `className="foo"` and the caret is between its tags. | pending-manager |
| `web-emmet-jsx` | Squall Light | The expanded `div` uses `className="foo"` and the caret is between its tags. | pending-manager |
| `web-emmet-css` | Squall Dark | The `m10` abbreviation expanded to `margin: 10px;` inside the rule. | pending-manager |
| `web-emmet-css` | Squall Light | The `m10` abbreviation expanded to `margin: 10px;` inside the rule. | pending-manager |
| `web-emmet-error` | Squall Dark | The notice shows the parse error for `div>>`. | pending-manager |
| `web-emmet-error` | Squall Light | The notice shows the parse error for `div>>`. | pending-manager |

## M6 test and debug

| Scene | Theme | Visual check | Status |
|---|---|---|---|
| `debug-inline-values` | Squall Dark | Paused Node function with inline values and a highlighted change. | pending-manager |
| `debug-inline-values` | Squall Light | Paused Node function with inline values and a highlighted change. | pending-manager |
| `settings-debugger` | Squall Dark | Debugger settings with Inline values enabled. | pending-manager |
| `settings-debugger` | Squall Light | Debugger settings with Inline values enabled. | pending-manager |
| `settings-debugger-small` | Squall Dark | At 640×320 points, the sidebar scrolls so the selected Debugger row is fully visible. | pending-manager |
| `settings-debugger-small` | Squall Light | At 640×320 points, the sidebar scrolls so the selected Debugger row is fully visible. | pending-manager |
| `run-config-javascript-debug` | Squall Dark | JavaScript Debug configuration with Before launch set to dev. | pending-manager |
| `run-config-javascript-debug` | Squall Light | JavaScript Debug configuration with Before launch set to dev. | pending-manager |
| `debug-browser-paused` | Squall Dark | Chrome debugging paused in src/main.ts. | pending-manager |
| `debug-browser-paused` | Squall Light | Chrome debugging paused in src/main.ts. | pending-manager |
| `debug-browser-not-found` | Squall Dark | Chrome discovery error with the checked executable paths. | pending-manager |
| `debug-browser-not-found` | Squall Light | Chrome discovery error with the checked executable paths. | pending-manager |
| `tests-mocha-stack` | Squall Dark | Mocha failure with project-local stack links and Show N more. | pending-manager |
| `tests-mocha-stack` | Squall Light | Mocha failure with project-local stack links and Show N more. | pending-manager |
| `tests-playwright-projects` | Squall Dark | Playwright project rows, attachment links, project selector and Headed toggle. | pending-manager |
| `tests-playwright-projects` | Squall Light | Playwright project rows, attachment links, project selector and Headed toggle. | pending-manager |
| `editor-coverage-gutter` | Squall Dark | Covered, partial and uncovered bars with the hit-count popover. | pending-manager |
| `editor-coverage-gutter` | Squall Light | Covered, partial and uncovered bars with the hit-count popover. | pending-manager |
| `coverage-window` | Squall Dark | Coverage tree in the Right dock at its default 248-point width. | pending-manager |
| `coverage-window` | Squall Light | Coverage tree in the Right dock at its default 248-point width. | pending-manager |
| `coverage-window-empty` | Squall Dark | Coverage empty state. | pending-manager |
| `coverage-window-empty` | Squall Light | Coverage empty state. | pending-manager |
| `run-config-javascript-debug-telex` | Squall Dark | Marked Vietnamese text in the JavaScript Debug URL field. | pending-manager |
| `run-config-javascript-debug-telex` | Squall Light | Marked Vietnamese text in the JavaScript Debug URL field. | pending-manager |

## Navigation workbench

### Settings dialog size

| Scene | Appearance | Check | State |
|---|---|---|---|
| `settings-code-style` | Squall Dark | The Code Style table fits without scrolling at 1440×900. | pending-manager |
| `settings-code-style` | Squall Light | The Code Style table fits without scrolling at 1440×900. | pending-manager |
| `settings-code-style-unread` | Squall Dark | The trust note and all Code Style rows fit at 1440×900. | pending-manager |
| `settings-code-style-unread` | Squall Light | The trust note and all Code Style rows fit at 1440×900. | pending-manager |
| `settings-typescript-server` | Squall Dark | The expanded dialog shows the memory controls and footer. | pending-manager |
| `settings-typescript-server` | Squall Light | The expanded dialog shows the memory controls and footer. | pending-manager |
| `settings-typescript-server-auto` | Squall Dark | Automatic memory settings sit inside the expanded dialog. | pending-manager |
| `settings-typescript-server-auto` | Squall Light | Automatic memory settings sit inside the expanded dialog. | pending-manager |
| `settings-memory-telex` | Squall Dark | The marked memory input and server details sit inside the expanded dialog. | pending-manager |
| `settings-memory-telex` | Squall Light | The marked memory input and server details sit inside the expanded dialog. | pending-manager |
| `settings-version-control` | Squall Dark | The Version Control page and footer fit inside the expanded dialog. | pending-manager |
| `settings-version-control` | Squall Light | The Version Control page and footer fit inside the expanded dialog. | pending-manager |
| `settings-code-style-unread` | Squall Dark | The smaller, muted formatter note is indented beneath the Trailing commas row. | pending-manager |
| `settings-code-style-unread` | Squall Light | The smaller, muted formatter note is indented beneath the Trailing commas row. | pending-manager |

### Checked menu rows

| Scene | Appearance | Check | State |
|---|---|---|---|
| `highlight-level-menu` | Squall Dark | All problems uses normal text with a trailing accent check. | pending-manager |
| `highlight-level-menu` | Squall Light | All problems uses normal text with a trailing accent check. | pending-manager |

### Annotate tints

| Scene | Appearance | Check | State |
|---|---|---|---|
| `git-annotate` | Squall Dark | Commit age appears as a faint row tint with clear date and author text. | pending-manager |
| `git-annotate` | Squall Light | Commit age appears as a faint row tint with clear date and author text. | pending-manager |
| `git-annotate-hover` | Squall Dark | The commit card stays readable above the softened strip. | pending-manager |
| `git-annotate-hover` | Squall Light | The commit card stays readable above the softened strip. | pending-manager |
| `git-inline-author` | Squall Dark | The caret line still shows the inline author. | pending-manager |
| `git-inline-author` | Squall Light | The caret line still shows the inline author. | pending-manager |

### Bookmarks

| Scene | Appearance | Check | State |
|---|---|---|---|
| `bookmarks-gutter` | Squall Dark | Two bookmark marks sit to the right of the fold strip beside the folded function and the visible breakpoint. | pending-manager |
| `bookmarks-gutter` | Squall Light | Two bookmark marks sit to the right of the fold strip beside the folded function and the visible breakpoint. | pending-manager |

### Bookmark mnemonic picker and list

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `bookmarks-mnemonic-picker` | Squall Dark | The grid shows keys 0–9 and A–Z. Used cells show relative locations, and A is selected. | pending-manager |
| `bookmarks-mnemonic-picker` | Squall Light | The grid shows keys 0–9 and A–Z. Used cells show relative locations, and A is selected. | pending-manager |
| `bookmarks-popup` | Squall Dark | The list shows the 3 and A bookmarks with relative locations and descriptions. The current row has full-width selection. | pending-manager |
| `bookmarks-popup` | Squall Light | The list shows the 3 and A bookmarks with relative locations and descriptions. The current row has full-width selection. | pending-manager |

### Bookmarks tool window

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `bookmarks-window` | Squall Dark | The left dock shows file groups, line and file bookmarks, mnemonic badges and full-width selection. | pending-manager |
| `bookmarks-window` | Squall Light | The left dock shows file groups, line and file bookmarks, mnemonic badges and full-width selection. | pending-manager |
| `bookmarks-window-empty` | Squall Dark | The left dock shows Bookmarks and the empty message. | pending-manager |
| `bookmarks-window-empty` | Squall Light | The left dock shows Bookmarks and the empty message. | pending-manager |
| `bookmarks-description-telex` | Squall Dark | The description field shows the underlined Telex mark over the open Bookmarks panel. | pending-manager |
| `bookmarks-description-telex` | Squall Light | The description field shows the underlined Telex mark over the open Bookmarks panel. | pending-manager |

### TODO tool window

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `todo-window` | Squall Dark | The Project scope shows expanded file groups with counts and colored TODO and FIXME markers. | pending-manager |
| `todo-window` | Squall Light | The Project scope shows expanded file groups with counts and colored TODO and FIXME markers. | pending-manager |
| `todo-window-current-file` | Squall Dark | Current File shows just the rows from the open file. | pending-manager |
| `todo-window-current-file` | Squall Light | Current File shows just the rows from the open file. | pending-manager |
| `todo-window-empty` | Squall Dark | Current File shows “No TODO items in this file”. | pending-manager |
| `todo-window-empty` | Squall Light | Current File shows “No TODO items in this file”. | pending-manager |
| `todo-window-power-save` | Squall Dark | Existing rows remain visible with “Paused in Power Save Mode” in the header. | pending-manager |
| `todo-window-power-save` | Squall Light | Existing rows remain visible with “Paused in Power Save Mode” in the header. | pending-manager |

### TODO patterns in Settings

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `settings-todo` | Squall Dark | TODO appears at the end of the page list. Built-in markers appear above the custom regex and its controls. | pending-manager |
| `settings-todo` | Squall Light | TODO appears at the end of the page list. Built-in markers appear above the custom regex and its controls. | pending-manager |
| `settings-todo-telex` | Squall Dark | The Add Pattern field shows the underlined Telex composition. | pending-manager |
| `settings-todo-telex` | Squall Light | The Add Pattern field shows the underlined Telex composition. | pending-manager |
| `settings-todo-invalid` | Squall Dark | The invalid expression stays in the field above a readable validation error. | pending-manager |
| `settings-todo-invalid` | Squall Light | The invalid expression stays in the field above a readable validation error. | pending-manager |

### Navigation Bar

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `navigation-bar` | Squall Dark | The bar above the editor shows the project, folders, file and current symbol. | pending-manager |
| `navigation-bar` | Squall Light | The bar above the editor shows the project, folders, file and current symbol. | pending-manager |
| `navigation-bar-dropdown` | Squall Dark | The popup sits below the file crumb and highlights the active file across the full row. | pending-manager |
| `navigation-bar-dropdown` | Squall Light | The popup sits below the file crumb and highlights the active file across the full row. | pending-manager |
| `navigation-bar-filter-telex` | Squall Dark | The filter shows the underlined Telex mark and the list responds to the visible query. | pending-manager |
| `navigation-bar-filter-telex` | Squall Light | The filter shows the underlined Telex mark and the list responds to the visible query. | pending-manager |

### Navigation Bar keyboard focus

| Scene | Theme | Expected | Review |
| --- | --- | --- | --- |
| `navigation-bar-focused` | Squall Dark | The current file crumb has the focus highlight. The project, folder and symbol crumbs remain visible. | pending-manager |
| `navigation-bar-focused` | Squall Light | The current file crumb has the focus highlight. The project, folder and symbol crumbs remain visible. | pending-manager |

### Scratch files

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `scratch-language-picker` | Squall Dark | The language filter and supported file extensions are visible. The active row uses the selection fill. | pending-manager |
| `scratch-language-picker` | Squall Light | The language filter and supported file extensions are visible. The active row uses the selection fill. | pending-manager |
| `scratch-language-picker-telex` | Squall Dark | The underlined mark stays visible in the filter when there are no matching languages. | pending-manager |
| `scratch-language-picker-telex` | Squall Light | The underlined mark stays visible in the filter when there are no matching languages. | pending-manager |
| `scratch-editor` | Squall Dark | The TypeScript scratch has syntax highlighting, a diagnostic and a `map` completion. The Navigation Bar starts with Scratches. | pending-manager |
| `scratch-editor` | Squall Light | The TypeScript scratch has syntax highlighting, a diagnostic and a `map` completion. The Navigation Bar starts with Scratches. | pending-manager |

### Scratches in the Project tree

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `scratches-tree` | Squall Dark | The expanded Scratches branch follows the project rows, with an indented file row for each scratch. | pending-manager |
| `scratches-tree` | Squall Light | The expanded Scratches branch follows the project rows, with an indented file row for each scratch. | pending-manager |

### Code vision

| Scene | Theme | Review |
|---|---|---|
| `code-vision` | Squall Dark | pending-manager |
| `code-vision` | Squall Light | pending-manager |
| `code-vision-soft-wrap` | Squall Dark | pending-manager |
| `code-vision-soft-wrap` | Squall Light | pending-manager |

### Code Vision clicks and Settings

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `code-vision-usages` | Squall Dark | The Show Usages popup is anchored to the usage count for Greeter. | pending-manager |
| `code-vision-usages` | Squall Light | The Show Usages popup is anchored to the usage count for Greeter. | pending-manager |
| `code-vision-implementations` | Squall Dark | The picker lists Greeter implementations with project-relative paths. | pending-manager |
| `code-vision-implementations` | Squall Light | The picker lists Greeter implementations with project-relative paths. | pending-manager |
| `settings-code-vision` | Squall Dark | Code Vision appears after TODO and its checkbox is checked by default. | pending-manager |
| `settings-code-vision` | Squall Light | Code Vision appears after TODO and its checkbox is checked by default. | pending-manager |

### View modes

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `view-distraction-free` | Squall Dark | The editor is centered with its gutter. Workbench chrome is hidden. | pending-manager |
| `view-distraction-free` | Squall Light | The editor is centered with its gutter. Workbench chrome is hidden. | pending-manager |
| `view-presentation` | Squall Dark | The same centered editor uses a 24-point font. | pending-manager |
| `view-presentation` | Squall Light | The same centered editor uses a 24-point font. | pending-manager |

### Quick Switch

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `quick-switch` | Squall Dark | Four numbered categories have chevrons and the selected row spans the panel. | pending-manager |
| `quick-switch` | Squall Light | Four numbered categories have chevrons and the selected row spans the panel. | pending-manager |
| `quick-switch-theme` | Squall Dark | The title shows Theme and the system setting is checked. | pending-manager |
| `quick-switch-theme` | Squall Light | The title shows Theme and the system setting is checked. | pending-manager |
| `quick-switch-look` | Squall Dark | Enabled options have accent checkmarks. | pending-manager |
| `quick-switch-look` | Squall Light | Enabled options have accent checkmarks. | pending-manager |
| `quick-switch-filter-telex` | Squall Dark | The underlined Vietnamese mark stays visible above the empty result. | pending-manager |
| `quick-switch-filter-telex` | Squall Light | The underlined Vietnamese mark stays visible above the empty result. | pending-manager |

### Zen and Quick Switch levels

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `view-zen` | Squall Dark | Zen hides the workbench chrome and centers the editor at the normal font size. | pending-manager |
| `view-zen` | Squall Light | Zen hides the workbench chrome and centers the editor at the normal font size. | pending-manager |
| `quick-switch-view-mode` | Squall Dark | View Mode lists all four numbered modes. | pending-manager |
| `quick-switch-view-mode` | Squall Light | View Mode lists all four numbered modes. | pending-manager |
| `quick-switch-keymap` | Squall Dark | Keymap shows the checked macOS default and the edit action. | pending-manager |
| `quick-switch-keymap` | Squall Light | Keymap shows the checked macOS default and the edit action. | pending-manager |

### Dock tabs and Bookmarks placement

Use fresh layouts for these checks in both Squall themes. The Bookmarks window scenes now show
their content in the bottom dock. Bookmarks belongs to the lower group of the left stripe.

| Scenes | What to check |
|---|---|
| `main`, `code-vision`, `docks-three-sides` | Bookmarks is below Project and Structure in the lower stripe group. Each visible dock shows the active tab title in full. |
| `bookmarks-window`, `bookmarks-window-empty` | Bookmarks is active in the bottom dock with its full title. The populated scene shows file groups and mnemonic badges. The empty scene shows the empty message. |
| `bookmarks-description-telex` | The description overlay shows the underlined mark over the bottom dock. |

Narrow a dock until its tab titles no longer fit. The active tab keeps its full title. Hover over
an inactive icon to see its title.

### Settings sidebar leaf rows

In both Squall themes, `settings-version-control`, `settings-todo`, `settings-code-vision` and
`settings-debugger` show a single selectable row without a chevron for the corresponding page.
In `settings-code-style`, Languages still has a chevron and expands to TypeScript Server,
Web Languages, Python and Rust. Debugger, TODO and Code Vision keep that order, and Frameworks and then Tools with
File Watchers follow them as the last rows.

## M6 frameworks and packages

| Scene | Theme | Expected | State |
|---|---|---|---|
| `fw-vue-sfc-highlight` | Squall Dark | Vue template, TypeScript script setup and scoped SCSS | pending-manager |
| `fw-vue-sfc-highlight` | Squall Light | Vue template, TypeScript script setup and scoped SCSS | pending-manager |
| `fw-svelte-highlight` | Squall Dark | Svelte block keywords, TypeScript and CSS | pending-manager |
| `fw-svelte-highlight` | Squall Light | Svelte block keywords, TypeScript and CSS | pending-manager |
| `fw-vue-status-not-installed` | Squall Dark | The Vue status menu shows the install command. | pending-manager |
| `fw-vue-status-not-installed` | Squall Light | The Vue status menu shows the install command. | pending-manager |
| `fw-vue-status-untrusted` | Squall Dark | The Vue status menu explains the trust requirement. | pending-manager |
| `fw-vue-status-untrusted` | Squall Light | The Vue status menu explains the trust requirement. | pending-manager |
| `fw-settings-frameworks` | Squall Dark | The Frameworks settings show the three install hints and Auto controls. | pending-manager |
| `fw-settings-frameworks` | Squall Light | The Frameworks settings show the three install hints and Auto controls. | pending-manager |
| `fw-vue-completion` | Squall Dark | A completion list offers the HelloCard component and template props. | pending-manager |
| `fw-vue-completion` | Squall Light | A completion list offers the HelloCard component and template props. | pending-manager |
| `fw-vue-diagnostics` | Squall Dark | The template has a squiggle and the matching diagnostic appears in Problems. | pending-manager |
| `fw-vue-diagnostics` | Squall Light | The template has a squiggle and the matching diagnostic appears in Problems. | pending-manager |
| `fw-vue-hover` | Squall Dark | The hover card on HelloCard shows the component and its name prop. | pending-manager |
| `fw-vue-hover` | Squall Light | The hover card on HelloCard shows the component and its name prop. | pending-manager |
| `fw-angular-template-completion` | Squall Dark | Angular completions lead the HTML rows in the external template. | pending-manager |
| `fw-angular-template-completion` | Squall Light | Angular completions lead the HTML rows in the external template. | pending-manager |
| `fw-angular-inline-template-diagnostics` | Squall Dark | The inline template squiggle matches the Angular diagnostic in Problems. | pending-manager |
| `fw-angular-inline-template-diagnostics` | Squall Light | The inline template squiggle matches the Angular diagnostic in Problems. | pending-manager |
| `fw-svelte-completion` | Squall Dark | The component shows a Svelte completion list. | pending-manager |
| `fw-svelte-completion` | Squall Light | The component shows a Svelte completion list. | pending-manager |
| `fw-svelte-diagnostics` | Squall Dark | The underline and Problems row identify the same Svelte diagnostic. | pending-manager |
| `fw-svelte-diagnostics` | Squall Light | The underline and Problems row identify the same Svelte diagnostic. | pending-manager |
| `fw-sveltekit-route-markers` | Squall Dark | Routes in the Project tree show muted project route labels, including /about and /blog/[slug]. | pending-manager |
| `fw-sveltekit-route-markers` | Squall Light | Routes in the Project tree show muted project route labels, including /about and /blog/[slug]. | pending-manager |
| `fw-vue-structure` | Squall Dark | Structure shows the template, script setup and scoped SCSS roots with their children. | pending-manager |
| `fw-vue-structure` | Squall Light | Structure shows the template, script setup and scoped SCSS roots with their children. | pending-manager |
| `fw-watchers-run-console` | Squall Dark | Compile SCSS shows a relative input path, tool output and the exit line. | pending-manager |
| `fw-watchers-run-console` | Squall Light | Compile SCSS shows a relative input path, tool output and the exit line. | pending-manager |
| `fw-angular-run-configs` | Squall Dark | The Run selector lists build, serve and test for app and build for ui-lib. | pending-manager |
| `fw-angular-run-configs` | Squall Light | The Run selector lists build, serve and test for app and build for ui-lib. | pending-manager |
| `fw-watchers-settings-list` | Squall Dark | Two rules appear, with Lint disabled. | pending-manager |
| `fw-watchers-settings-list` | Squall Light | Two rules appear, with Lint disabled. | pending-manager |
| `fw-watchers-settings-editor` | Squall Dark | Compile SCSS is selected and its form shows the saved rule. | pending-manager |
| `fw-watchers-settings-editor` | Squall Light | Compile SCSS is selected and its form shows the saved rule. | pending-manager |
| `fw-watchers-settings-telex` | Squall Dark | The Name field shows underlined Vietnamese marked text. | pending-manager |
| `fw-watchers-settings-telex` | Squall Light | The Name field shows underlined Vietnamese marked text. | pending-manager |
| `fw-watchers-settings-validation` | Squall Dark | An empty Program field shows its error and Apply is disabled. | pending-manager |
| `fw-watchers-settings-validation` | Squall Light | An empty Program field shows its error and Apply is disabled. | pending-manager |
| `fw-watchers-error-status` | Squall Dark | The status popover shows a failed and a disabled rule with their actions. | pending-manager |
| `fw-watchers-error-status` | Squall Light | The status popover shows a failed and a disabled rule with their actions. | pending-manager |
| `fw-watchers-paused` | Squall Dark | The status bar reads File Watchers · paused in Power Save Mode. | pending-manager |
| `fw-watchers-paused` | Squall Light | The status bar reads File Watchers · paused in Power Save Mode. | pending-manager |
| `fw-alias-import-completion` | Squall Dark | Import completion shows `@/components/` for `@/comp`. | pending-manager |
| `fw-alias-import-completion` | Squall Light | Import completion shows `@/components/` for `@/comp`. | pending-manager |
| `fw-settings-frameworks-manual-alias` | Squall Dark | The Manual path field shows marked text. | pending-manager |
| `fw-settings-frameworks-manual-alias` | Squall Light | The Manual path field shows marked text. | pending-manager |
| `fw-alias-find-usages` | Squall Dark | Find Usages shows the Button import reached through `@/components/Button`. | pending-manager |
| `fw-alias-find-usages` | Squall Light | Find Usages shows the Button import reached through `@/components/Button`. | pending-manager |
| `fw-alias-project-errors-unsupported` | Squall Dark | Project Errors names the unsupported regex alias in one header line. | pending-manager |
| `fw-alias-project-errors-unsupported` | Squall Light | Project Errors names the unsupported regex alias in one header line. | pending-manager |
| `fw-npm-hints-inlay` | Squall Dark | Outdated declarations show version pills. Up-to-date dependencies have no pill. | pending-manager |
| `fw-npm-hints-inlay` | Squall Light | Outdated declarations show version pills. Up-to-date dependencies have no pill. | pending-manager |
| `fw-npm-hints-hover` | Squall Dark | The hover shows the declared, installed, latest and compatible versions, plus the cache source and age. | pending-manager |
| `fw-npm-hints-hover` | Squall Light | The hover shows the declared, installed, latest and compatible versions, plus the cache source and age. | pending-manager |
| `fw-npm-upgrade-intention` | Squall Dark | The caret popup offers Update to 19.1.0 (latest). | pending-manager |
| `fw-npm-upgrade-intention` | Squall Light | The caret popup offers Update to 19.1.0 (latest). | pending-manager |
| `fw-npm-safe-candidate-hover` | Squall Dark | The hover shows candidate 18.3.1 with “no advisories in the last check” and the check date. | pending-manager |
| `fw-npm-safe-candidate-hover` | Squall Light | The hover shows candidate 18.3.1 with “no advisories in the last check” and the check date. | pending-manager |
| `fw-npm-safe-candidate-fix` | Squall Dark | The caret popup offers latest 19.1.0 and candidate 18.3.1 with the check date. | pending-manager |
| `fw-npm-safe-candidate-fix` | Squall Light | The caret popup offers latest 19.1.0 and candidate 18.3.1 with the check date. | pending-manager |

## Folder trust

| Scene | Dark original | Light original | Expected in both themes |
| --- | --- | --- | --- |
| `dialog-trust` | [PNG](../target/shots/lnss-trust/dialog-trust-dark.png) · pending-manager | [PNG](../target/shots/lnss-trust/dialog-trust-light.png) · pending-manager | The first paragraph of the language-neutral body explains what project tools and Git can run. The second advises when to trust a folder and explains what can still run without trust. The text fits without scrolling (DLG.6). |

Author self-check of the 2026-12-09 captures from source `c2a2e662`. One unchanged
`target/release/fogbow` produced every capture in this section, in the status-bar items section and
in the `rust-highlight` rows below. Its SHA-256 is
`4cef52b1bff6c5bb230f056faef3a027e73497a3fec8ff006a506200e7cc01da`, and every capture sidecar
records that hash. The display was GIGABYTE G24F main, 1920×1080 at 60 Hz, scale 1×, so the PNGs
are 1×. In both themes the body has exactly the two paragraphs with no clipped text and no
scrolling. The panel is 440 px wide, with its top at y=198. The body has no code-font run; only the
path line uses the code face. Don't Trust precedes Trust and carries the initial focus ring
(DLG.7).

## Status-bar items

Run the ten scenes together with the release binary. The capture script renders each scene in Squall Dark and Squall Light.

```sh
scripts/shots.sh status-bar-items status-items status-items-idle status-items-narrow status-items-keep-awake-menu status-items-terminals-menu status-items-ports-popover status-items-ports-empty status-items-tasks-popover status-items-context-menu status-items-overflow-menu
```

Author self-check of the 2026-12-09 captures from source `c2a2e662` and the release recorded under
[Folder trust](#folder-trust). The set ran under the label `lnss-status-bar-items` and exited 0.
Each original is `target/shots/lnss-status-bar-items/<scene>-<dark|light>.png`. Both narrow scenes
are 472×900 and the others 1440×900, all at 1×. In all 20 captures the left of the status bar
holds no language-server item. At 472 points the right group fills the strip, so the validation
notice begins at its left edge. Every other row's checks are visible in both themes.
`status-items-context-menu` differs from its row text. Both captures show five visibility choices,
with Agent Chat fifth and checked. The pre-existing row text says four. This row-text mismatch
predates this change. The scene's readiness check expects the five rows, and the row text is left
unchanged.

| Scene | Theme | Expected | State |
| --- | --- | --- | --- |
| `status-items` | Squall Dark | Keep Awake is lit. Terminals shows 2, Ports shows 1, and Background Tasks shows 1. The Project tree and Sass editor are visible. The left of the status bar is empty. | pending-manager |
| `status-items` | Squall Light | Keep Awake is lit. Terminals shows 2, Ports shows 1, and Background Tasks shows 1. The Project tree and Sass editor are visible. The left of the status bar is empty. | pending-manager |
| `status-items-idle` | Squall Dark | All four status items are muted and display no numerals. The left of the status bar is empty. | pending-manager |
| `status-items-idle` | Squall Light | All four status items are muted and display no numerals. The left of the status bar is empty. | pending-manager |
| `status-items-narrow` | Squall Dark | At 472×900 points, the ellipsis chip shows the hidden item count beside the fixture's validation notice. The caret position and file status remain visible. The left of the status bar is empty. | pending-manager |
| `status-items-narrow` | Squall Light | At 472×900 points, the ellipsis chip shows the hidden item count beside the fixture's validation notice. The caret position and file status remain visible. The left of the status bar is empty. | pending-manager |
| `status-items-keep-awake-menu` | Squall Dark | The Keep Awake menu shows Off checked, While Running, and On. The left of the status bar is empty. | pending-manager |
| `status-items-keep-awake-menu` | Squall Light | The Keep Awake menu shows Off checked, While Running, and On. The left of the status bar is empty. | pending-manager |
| `status-items-terminals-menu` | Squall Dark | The menu shows “Terminal — 1 live” and “Run — 1 running” for the live shell and Run. The left of the status bar is empty. | pending-manager |
| `status-items-terminals-menu` | Squall Light | The menu shows “Terminal — 1 live” and “Run — 1 running” for the live shell and Run. The left of the status bar is empty. | pending-manager |
| `status-items-ports-popover` | Squall Dark | The single Run row shows port 47831, nc, its PID and source, with Open in Browser, Copy URL, and Stop. The left of the status bar is empty. | pending-manager |
| `status-items-ports-popover` | Squall Light | The single Run row shows port 47831, nc, its PID and source, with Open in Browser, Copy URL, and Stop. The left of the status bar is empty. | pending-manager |
| `status-items-ports-empty` | Squall Dark | Power Save is on, the Ports icon is muted, and the open panel says “No listening ports from processes Fogbow started”. The left of the status bar is empty. | pending-manager |
| `status-items-ports-empty` | Squall Light | Power Save is on, the Ports icon is muted, and the open panel says “No listening ports from processes Fogbow started”. The left of the status bar is empty. | pending-manager |
| `status-items-tasks-popover` | Squall Dark | The panel shows the Compile SCSS watcher with the project-relative styles/app.scss path. The left of the status bar is empty. | pending-manager |
| `status-items-tasks-popover` | Squall Light | The panel shows the Compile SCSS watcher with the project-relative styles/app.scss path. The left of the status bar is empty. | pending-manager |
| `status-items-context-menu` | Squall Dark | The four visibility choices show Ports unchecked and the other three checked. The left of the status bar is empty. | pending-manager |
| `status-items-context-menu` | Squall Light | The four visibility choices show Ports unchecked and the other three checked. The left of the status bar is empty. | pending-manager |
| `status-items-overflow-menu` | Squall Dark | At 472×900 points, the ellipsis menu lists the collapsed items with the current counts. The validation notice and file status remain visible. The left of the status bar is empty. | pending-manager |
| `status-items-overflow-menu` | Squall Light | At 472×900 points, the ellipsis menu lists the collapsed items with the current counts. The validation notice and file status remain visible. The left of the status bar is empty. | pending-manager |

## Python and data formats

The `py-editor` breadcrumb strip shows `Model › baseline` in both themes.

| Scene | Appearance | Check | Result |
| --- | --- | --- | --- |
| `py-editor` | Squall Dark | Keywords, strings, decorators and functions are highlighted in `models.py` and the `baseline` method is folded. | pending-manager |
| `py-editor` | Squall Light | Keywords, strings, decorators and functions are highlighted in `models.py` and the `baseline` method is folded. | pending-manager |
| `py-interpreter-picker` | Squall Dark | The interpreter menu lists .venv, venv, Poetry, conda and System. | pending-manager |
| `py-interpreter-picker` | Squall Light | The interpreter menu lists .venv, venv, Poetry, conda and System. | pending-manager |
| `py-uv-not-synced` | Squall Dark | The interpreter menu includes the uv environment repair command and Copy. | pending-manager |
| `py-uv-not-synced` | Squall Light | The interpreter menu includes the uv environment repair command and Copy. | pending-manager |
| `py-server-missing` | Squall Dark | The interpreter status and menu show the basedpyright install command and Copy. | pending-manager |
| `py-server-missing` | Squall Light | The interpreter status and menu show the basedpyright install command and Copy. | pending-manager |
| `py-ruff-diagnostics` | Squall Dark | The editor underlines the unused import and the context actions popup offers Remove unused import. | pending-manager |
| `py-ruff-diagnostics` | Squall Light | The editor underlines the unused import and the context actions popup offers Remove unused import. | pending-manager |
| `py-tests` | Squall Dark | The Tests window shows the three `test_scale` cases under the function, with `[3-7]` failed. | pending-manager |
| `py-tests` | Squall Light | The Tests window shows the three `test_scale` cases under the function, with `[3-7]` failed. | pending-manager |
| `py-structure` | Squall Dark | Structure lists module constants, classes and their methods in `models.py`. | pending-manager |
| `py-structure` | Squall Light | Structure lists module constants, classes and their methods in `models.py`. | pending-manager |
| `py-debug-hint` | Squall Dark | Debug is disabled for the selected Python configuration and the interpreter menu shows the debugpy reason, command and Copy. | pending-manager |
| `py-debug-hint` | Squall Light | Debug is disabled for the selected Python configuration and the interpreter menu shows the debugpy reason, command and Copy. | pending-manager |
| `py-run-dialog` | Squall Dark | Run Configurations shows a Python module named app, with arguments, working directory and launcher. | pending-manager |
| `py-run-dialog` | Squall Light | Run Configurations shows a Python module named app, with arguments, working directory and launcher. | pending-manager |
| `py-settings` | Squall Dark | The Python page shows the selected environment, conda path, tool status and Copy, and the Ruff settings. | pending-manager |
| `py-settings` | Squall Light | The Python page shows the selected environment, conda path, tool status and Copy, and the Ruff settings. | pending-manager |
| `toml-structure` | Squall Dark | The highlighted `pyproject.toml` shows table roots and their keys in Structure. | pending-manager |
| `toml-structure` | Squall Light | The highlighted `pyproject.toml` shows table roots and their keys in Structure. | pending-manager |
| `yaml-structure` | Squall Dark | The highlighted `config/train.yaml` shows document roots, nested keys and named sequence items. | pending-manager |
| `yaml-structure` | Squall Light | The highlighted `config/train.yaml` shows document roots, nested keys and named sequence items. | pending-manager |
| `md-structure` | Squall Dark | The highlighted `README.md` shows nested headings in Structure and breadcrumbs. | pending-manager |
| `md-structure` | Squall Light | The highlighted `README.md` shows nested headings in Structure and breadcrumbs. | pending-manager |

## Rust

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `rust-highlight` | Squall Dark | `src/lib.rs` is selected in Project. Rust keywords, doc comments, attributes, lifetimes, strings and the `format!` macro are highlighted. The left of the status bar is empty. | pending-manager |
| `rust-highlight` | Squall Light | `src/lib.rs` is selected in Project. Rust keywords, doc comments, attributes, lifetimes, strings and the `format!` macro are highlighted. The left of the status bar is empty. | pending-manager |
| `rust-status-not-installed` | Squall Dark | The Rust status menu shows the missing server reason, `rustup component add rust-analyzer`, and an enabled Copy row. | pending-manager |
| `rust-status-not-installed` | Squall Light | The Rust status menu shows the missing server reason, `rustup component add rust-analyzer`, and an enabled Copy row. | pending-manager |
| `rust-completion` | Squall Dark | Member completion at `self.re` shows `render` and `repeat`, with Project and the ready Rust status visible. | pending-manager |
| `rust-completion` | Squall Light | Member completion at `self.re` shows `render` and `repeat`, with Project and the ready Rust status visible. | pending-manager |
| `rust-diagnostics` | Squall Dark | Error and warning squiggles are visible in `src/lib.rs`. Problems counts one error and one warning. | pending-manager |
| `rust-diagnostics` | Squall Light | Error and warning squiggles are visible in `src/lib.rs`. Problems counts one error and one warning. | pending-manager |
| `rust-settings` | Squall Dark | Rust is last under Languages. The page shows the server install command and Copy, a configured path and arguments, clippy selected, and Cargo features. | pending-manager |
| `rust-settings` | Squall Light | Rust is last under Languages. The page shows the server install command and Copy, a configured path and arguments, clippy selected, and Cargo features. | pending-manager |
| `rust-run-gutter` | Squall Dark | `src/main.rs` is selected in Project and the gutter shows an idle play icon beside `fn main`. | pending-manager |
| `rust-run-gutter` | Squall Light | `src/main.rs` is selected in Project and the gutter shows an idle play icon beside `fn main`. | pending-manager |
| `rust-tests-window` | Squall Dark | The Tests window groups passed, failed and ignored tests and a doctest under their Cargo targets. The failed test is selected and its panic output is visible. | pending-manager |
| `rust-tests-window` | Squall Light | The Tests window groups passed, failed and ignored tests and a doctest under their Cargo targets. The failed test is selected and its panic output is visible. | pending-manager |

The `rust-highlight` [dark](../target/shots/lnss-rust/rust-highlight-dark.png) and
[light](../target/shots/lnss-rust/rust-highlight-light.png) originals were captured on 2026-12-09 at 1×, using the
release recorded under [Folder trust](#folder-trust). Author self-check: the left of the status bar
is empty in both themes, and the other checks in the row are visible.

In both `rust-run-gutter` captures, check the failed icon on the `tests` module,
the passed icon on `greets_the_given_name`, and the failed icon on
`greets_rust_by_default`.

## Agent Chat

| Scene | Theme | What to check | Result |
|---|---|---|---|
| `agent-chat-empty` | Squall Dark | The trusted, empty chat shows Claude Code and the focused composer. | pending-manager |
| `agent-chat-empty` | Squall Light | The trusted, empty chat shows Claude Code and the focused composer. | pending-manager |
| `agent-chat-not-installed` | Squall Dark | The install hint shows the Claude Code command and Copy. | pending-manager |
| `agent-chat-not-installed` | Squall Light | The install hint shows the Claude Code command and Copy. | pending-manager |
| `agent-chat-untrusted` | Squall Dark | The disabled chat explains that the project is untrusted. | pending-manager |
| `agent-chat-untrusted` | Squall Light | The disabled chat explains that the project is untrusted. | pending-manager |
| `agent-chat-conversation` | Squall Dark | A saved conversation shows context chips, formatted Markdown, colored Rust and TypeScript fences, and completed read, run and edit cards. | pending-manager |
| `agent-chat-conversation` | Squall Light | A saved conversation shows context chips, formatted Markdown, colored Rust and TypeScript fences, and completed read, run and edit cards. | pending-manager |
| `agent-chat-busy` | Squall Dark | Partial text, the static Working row, Stop and the busy status-bar tint are visible. | pending-manager |
| `agent-chat-busy` | Squall Light | Partial text, the static Working row, Stop and the busy status-bar tint are visible. | pending-manager |
| `agent-chat-sessions` | Squall Dark | The list shows a running session alongside saved sessions, with the read-only conversation selected. | pending-manager |
| `agent-chat-sessions` | Squall Light | The list shows a running session alongside saved sessions, with the read-only conversation selected. | pending-manager |
| `agent-chat-permission-edit` | Squall Dark | The held edit shows its inline diff and Accept, Reject and Open Diff. | pending-manager |
| `agent-chat-permission-edit` | Squall Light | The held edit shows its inline diff and Accept, Reject and Open Diff. | pending-manager |
| `agent-chat-permission-command` | Squall Dark | The command card shows the proposed command and Allow and Reject. | pending-manager |
| `agent-chat-permission-command` | Squall Light | The command card shows the proposed command and Allow and Reject. | pending-manager |
| `agent-chat-diff-tab` | Squall Dark | The editor shows the proposed edit in a diff tab with Accept and Reject. | pending-manager |
| `agent-chat-diff-tab` | Squall Light | The editor shows the proposed edit in a diff tab with Accept and Reject. | pending-manager |
| `agent-chat-mention` | Squall Dark | The file picker opens above the composer after typing @. | pending-manager |
| `agent-chat-mention` | Squall Light | The file picker opens above the composer after typing @. | pending-manager |
| `agent-settings` | Squall Dark | Tools → Agents shows all presets, staged executable paths, a missing-agent hint, the default agent and permission modes. | pending-manager |
| `agent-settings` | Squall Light | Tools → Agents shows all presets, staged executable paths, a missing-agent hint, the default agent and permission modes. | pending-manager |
