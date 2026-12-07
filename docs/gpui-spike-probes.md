# Pinned native toolkit probe

Fogbow was formerly named Tempest.

Checked 2026-11-18 on Apple M1 Max, macOS 26.6.2, rustc 1.100.0.
The window opened by launching `target/debug/tempest` after a workspace build.
The last-window exit callback is installed; closing behavior remains a user check.
The disposable primitive/performance probe source, logs and captures are in
`target/foundation-evidence/`. It used original Tempest code against public toolkit
APIs, without copying widget implementations. The committed application retains
only the three-row foundation spike; the performance probe is not a benchmark gate.

| Probe | API and observed result |
|---|---|
| (a) pins | gpui-pre =0.3.12, gpui-component =0.10.0, gpui-pre-platform =0.3.12 with font-kit; profiler enabled to expose submission timestamps |
| (b) parser coexistence | `cargo tree -i tree-sitter`: one 0.27.2; component optional parser disabled; grammar test passes |
| (c) IME | `InputHandler::{selected_text_range,marked_text_range,text_for_range,replace_text_in_range,replace_and_mark_text_in_range,unmark_text,bounds_for_range}`: document-global UTF-16 offsets, selection within marked text uses UTF-16 too; live IME belongs to the later input item |
| (d) asynchronous work | `App::background_executor().spawn` awaited from `App::spawn`: printed `async-bridge value=42`; equivalent to a bridge for background work, not a tokio runtime |
| (e) frames | `profiler::set_trace_enabled`, `FrameTimingCollector::collect_unseen`, `FrameEvent::Present(PresentTiming { present_end,.. })`: after `Window::present` returns from platform `draw`; macOS Metal renderer commits command buffer before return (metal_renderer.rs:640,645). `on_next_frame` runs BEFORE the next draw (window.rs:2008–2043), so it is not the endpoint. Successful draw only: renderer error/no-drawable early returns also return through this profiler point, so later measurement must account for skipped submissions. GPU scan-out/presented callback: no public callback found, record n/a. macOS uses CAMetalDisplayLink on this OS, with wake/high-rate-input paths; it is not justified to equate every input with immediate GPU submission |
| (f) test context | feature `test-support`: `TestAppContext`, `VisualTestContext::{simulate_keystrokes,simulate_input,simulate_mouse_move,simulate_mouse_down,simulate_mouse_up,simulate_event}` exist. No manual-verifier conversion needed; these APIs were inspected, not yet an editor integration test |
| (g) shaders | build succeeds using Metal compiler 32023.922; gpui-pre-apple build script compiles shaders at build time; runtime_shaders disabled |
| (h) widgets | `tree`, `TreeState::items`, `TreeState::scroll_to_item`, underlying `uniform_list`; 3 and 100,000 rows rendered. `WindowExt::open_dialog`, `Dialog::width`; `Tooltip::new/build`; modal and tooltip APIs inspected; live interaction review pending |
| (i) system font | `.SystemUIFont` resolved to `.SystemUIFont`; shaped Vietnamese sample has 1 font run, no fallback in that sample; visible in capture |
| (j) fonts | `TextSystem::add_fonts(Vec<Cow<[u8]>>)` with embedded upstream complete TTFs; `font("IBM Plex Mono")`, `.italic()`, `FontWeight::SEMIBOLD` (600). Each 400 normal / 400 italic / 600 normal Vietnamese sample resolves to 1 matching Plex run; visible in capture |
| (k) SVG | `Application::with_assets`, `AssetSource::load`, `svg().path().size().text_color()`; embedded Lucide play at 14/16 px, yellow/blue, visible in capture |
| (l) underlines | `Window::paint_underline` + `UnderlineStyle { thickness:1px,wavy:false/true }`; straight and wavy visible. No dotted TextRun primitive; `canvas` + `paint_quad` draws 2px dots at 4px pitch, visible. This needs the editor's own paint path, no substituted straight underline |
| (m) title bar | `WindowOptions::titlebar`, `TitlebarOptions::appears_transparent=true`; traffic lights and custom content visible; fixed viewport 1440×900 |
| (n) appearance | `Window::appearance`, `observe_window_appearance`; Dark read and one Dark notification observed. OS switching remains pending user check; no OS preference changed |
| (o) decoration | `BoxShadow` + `Styled::shadow`, blur16/offset(0,6); rounded6/1px border; nested 2px ring with 2px offset visible. Own composition supports the required focus offset |
| (p) motion | `AnimationExt::with_animation`, `Animation::new(Duration).repeat`, `.opacity`; 1000ms opacity loop drawn. SVG `Transformation::rotate` exists for spinner. Exact transition curves/timing and rotation remain pending live look review |
| (q) component theme | 140 `ThemeColor` Hsla fields recorded in gpui-component-color-fields.json. `Theme::global_mut`, `Theme::change`; tree renderer returns restylable `ListItem` (22px test height), modal width/overlay builders, `Tooltip` implements Styled. Popup rows contain baked rem values and tooltip has baked padding/shadow: exact Tempest menu/tooltip shells can use the approved own in-window element path; full field mapping belongs to theme adapter |
| (r) window/capture | `AnyWindowHandle::window_id` is toolkit id, not CGWindowID; `HasWindowHandle` gives NSView pointer, no safe public CG number. Swift `CGWindowListCopyWindowInfo` by owned pid found CGWindowID 39499 / 39554. `screencapture -x -o -l` succeeded, `sips`:1440×900 at scale1, correct title/content visually inspected |
| (s) native menus | `Menu`, `MenuItem::{action,disabled,Submenu}`, `App::{set_menus,is_action_available}`, `KeyBinding::new`; native constructor sets key equivalent before disabled state; AX observed Run disabled and Quit enabled, registered cmd-r/cmd-q. Shortcut visual review pending user. No item tooltip: accepted by 2026-11-18 ruling; no objc shim. SystemMenuType only Services; hide/hide others/show all via App methods, minimize/zoom/fullscreen via Window; Cut/Copy/Paste/SelectAll/Undo/Redo via OsAction. No public automatic window-list, Bring All to Front, Help-search or standard-about-panel API found: user options required |
| (t) context menus | `MouseDownEvent::{button,position,modifiers.control}`; `ContextMenuExt::context_menu` handles Right, own handler can handle control+Left (not automatically normalized in inspected events path). Context menu uses `deferred(anchored().position(...))`, priority overlay inside SAME window; focus and `on_mouse_down_out`, Esc action in PopupMenu. min/max widths customizable; built-in 1.625rem row height, radius capped8 and padding aren't the 24px/inset4 spec. Own in-window menu is pre-approved; exact interactions pending user check |
| (u) inert tooltip/integration | Handler-free div accepts `.tooltip` returning `Tooltip::new("Run\\nComing in milestone 3").build`; drawing a two-line styled tooltip is possible; component `TooltipRequestOptions.show_delay` and `Tooltip::element` permit custom content. Full hover delay/placement not live-verified. `App::reveal_path`, `App::write_to_clipboard(ClipboardItem::new_string)` exist; no Finder window or user's clipboard changed by probe |
| (v) long line | `WindowTextSystem::shape_line`: 1,000,000 ASCII bytes 16.732ms, width7,800,000px; independent 10,000-byte slice .407ms; 1,000 bytes .053ms. Subrange can be shaped as its own string/run. Cross-segment ligatures/context must be handled in the later long-line item; this ASCII floor is not proof for all text |
| (w) virtual tree | 100,000 root rows; 600 frames, scripted scroll 3 rows/frame. Draw work p50 .781/p95 4.100/max17.818ms. 597 submitted intervals p50 15.063/p95 41.580/max66.190ms. RSS125,024KiB at 1.5s during the driven probe. This exceeds later scrolling targets: SOFT finding, no limit changed |
| (x) empty-window floor | release process-spawn→first committed frame: first launch1487.748ms, repeat359.484ms. RSS at1.5s 101,168/101,760KiB (98.797/99.375MiB) while animation frames were still driven; this is NOT idle RSS. True idle RSS remains unmeasured. Includes real process launch offset passed by harness, component init and empty fixed-size window, no font loading or rendered tree (three unused TreeState rows still allocated). Repeat is warm, first launch is not a controlled cold-cache trial. Startup first run exceeds400ms: SOFT finding |

Current displays (re-read, not inherited): DELL P2425H main 1920×1080 @100Hz;
DELL P2319H 1920×1080 @60Hz. The user still chooses the measurement display.
An external 100Hz period alone is 10ms, above 8.3ms; reported submitted intervals
include cadence and load, while draw work excludes waiting. Neither is an input-latency
measurement. The floors were captured while the development desktop was active,
not in a controlled final performance run.

Soft findings/options: retain an own dotted paint path as specified; use approved own
in-window menu/tooltip shells for exact geometry; choose omissions or app-owned platform
work for the four unsupported system facilities; isolate/profile first-launch and tree
frame outliers before the user reconsiders targets/display. Native menu tooltip omission
is already decided, not a new request. Live tooltip/popup interaction, appearance switching,
IME and final look verification remain pending user check.
