# Final visual review record

Captured 2026-11-19 on DELL P2425H main 100 Hz, scale 1×, 1440×900.
Release SHA-256: `8b7b165a96bbfe4a5548f367eb21da8a6e392c2ef7eec8ce1779a897b949c255`.
The same binary produced `target/perf/final-{a,b,c}.txt`.
Performance acceptance remains open; see [the measurement record](performance-measurement.md).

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
| NM.4 | Accepted ruling: native disabled rows have no tooltip; Tempest-drawn controls retain milestone hints | Owned-process AX inventory; user check pending |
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
