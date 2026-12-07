# Native menu tooltip probe

Fogbow was formerly named Tempest.

Checked on 2026-11-18 against gpui-pre and gpui-pre-macos 0.3.12 from the
unmodified Apache-2.0 crates.io sources. This is a STOP-15(c) finding for SP1,
not a completed window spike. No editor, text or LSP code from Zed was used.

## Observed API

In `gpui-pre-0.3.12/src/platform/app_menu.rs`, `MenuItem::Action` has only
`name`, `action`, `os_action`, `checked` and `disabled`. The `OwnedMenuItem`
representation has the same fields. Neither representation nor its builders
has a tooltip field or method.

`MenuItem::disabled(bool)` exists. `App::set_menus` hands the model to the
platform; `App::get_menus` returns owned models, not native `NSMenuItem`
handles. In `gpui-pre-macos-0.3.12/src/platform.rs`, `create_menu_item` creates
key equivalents independently of the disabled flag, then calls `setEnabled`.
`validate_menu_item` asks the registered action-validation callback whether
an action is available when macOS validates the menu. This supports an API
path for disabled state and shortcuts, but those behaviours were not visually
verified in this dispatch.

The complete menu model and macOS platform source have no occurrence of
`tooltip`, `tool_tip`, `toolTip` or `setToolTip`. The macOS constructor never
sets `NSMenuItem.toolTip`. General element tooltips are a different API and
do not supply a tooltip to a macOS menu-bar item.

## Compile probe

A temporary Rust source was compiled against the built pinned GPUI rlib and
its dependency search paths, then removed:

```rust
pub fn probe() {
    let _ = gpui::MenuItem::action("Run", gpui::NoAction)
        .disabled(true)
        .tooltip("Coming in milestone 3");
}
```

```text
error[E0599]: no method named `tooltip` found for enum `gpui::MenuItem` in the current scope
error: aborting due to 1 previous error
[exit 1]
```

This expected failure is diagnostic evidence, not a product build failure.
The final workspace build, tests and licence gate pass. No negative probe was
left in the source tree. The first attempt to locate the built rlib assumed
`target/debug/deps`; that tooling assumption failed before invoking rustc.
The successful probe used Cargo 1.100's actual `target/debug/build/*/*/out`
paths.

## STOPPED at STOP-15

The plan requires a milestone tooltip on every future native menu item and
explicitly forbids silently omitting it. Its native menu model cannot express
that property. This was discovered before implementing or launching the spike
window; consequently there is no closest-result screenshot or native-menu
screen photo. No visual pass is claimed.

The user must choose a path before resuming:

1. Authorise Tempest-owned macOS integration to find the app's `NSMenuItem`s
   and set `toolTip` after menu construction. Estimated 1–2 working days,
   including rebuilding-menu and disabled-item checks; unimplemented and
   unverified, and any new dependency still goes through the licence gate.
2. Explicitly waive tooltips only on disabled native menu-bar items, keeping
   all in-window milestone tooltips. Estimated less than half a day to revise
   the plan/checklists; this weakens bar NM clause 4 and needs user approval.
3. Authorise milestone hints in native item titles. Estimated half a day,
   but this changes the approved menu wording and also needs user approval.

These are estimates for a decision, not verified solutions. The git fallback
for STOP-1 was not attempted: the selected dependency graph builds and the
observed blocker is the separate STOP-15 contract.
