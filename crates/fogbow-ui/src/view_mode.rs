use gpui::{App, Context, Div, InteractiveElement, Stateful, Window};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        focus::FocusRegion,
        view_mode::ViewMode,
    },
    theme_adapter::ThemeAdapter,
};

const MODES: [(ViewMode, ActionId); 3] = [
    (ViewMode::DistractionFree, ActionId::ToggleDistractionFree),
    (ViewMode::Zen, ActionId::ToggleZen),
    (ViewMode::Presentation, ActionId::TogglePresentation),
];

pub(crate) struct NativeFullscreen {
    target: Option<bool>,
    pending: Option<bool>,
    actual: bool,
    skip: bool,
    menu_dirty: bool,
}

impl Default for NativeFullscreen {
    fn default() -> Self {
        Self {
            target: None,
            pending: None,
            actual: false,
            skip: false,
            menu_dirty: true,
        }
    }
}

impl NativeFullscreen {
    pub(crate) fn requested(&self) -> bool {
        self.target.or(self.pending).unwrap_or(self.actual)
    }
}

impl Foundation {
    pub(crate) fn restore_view_mode(&mut self, mode: ViewMode, full_screen: bool) {
        self.view_mode.set(mode);
        let full_screen = full_screen || mode.needs_full_screen();
        self.native_fullscreen.target =
            (full_screen || self.native_fullscreen.requested()).then_some(full_screen);
        self.native_fullscreen.menu_dirty = true;
        if mode.hides_chrome() {
            self.focus.set(FocusRegion::Editor);
        }
    }

    pub(crate) fn transfer_view_mode_window(&mut self, mut native_fullscreen: NativeFullscreen) {
        if self.has_saved_dock_layout() {
            native_fullscreen.target = Some(self.native_fullscreen.requested());
        }
        native_fullscreen.menu_dirty = true;
        self.native_fullscreen = native_fullscreen;
    }

    pub(crate) fn set_view_mode(
        &mut self,
        mode: ViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.view_mode.mode();
        if old == mode {
            return;
        }
        self.view_mode.set(mode);
        self.native_fullscreen.menu_dirty = true;
        if mode.hides_chrome()
            && matches!(
                self.focus.owner(),
                FocusRegion::Tree | FocusRegion::Dock | FocusRegion::NavigationBar
            )
        {
            if matches!(
                self.owned_popup(),
                Some(crate::owned_popup::Owned::NavigationBar)
            ) {
                self.close_popup(window, cx);
            }
            self.cancel_tree_edit(cx);
            self.focus_region(FocusRegion::Editor, window, cx);
            self.reset_caret(cx);
        }
        if mode.needs_full_screen() || old.needs_full_screen() {
            self.native_fullscreen.target = Some(mode.needs_full_screen());
        }
        self.sync_view_mode(window, cx);
        self.mark_dock_layout_dirty(cx);
        cx.notify();
    }

    pub(crate) fn sync_view_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.native_fullscreen.menu_dirty) {
            self.sync_view_mode_menu(window, cx);
        }
        if self.native_fullscreen.skip {
            return;
        }
        let actual = window.is_fullscreen();
        let requested =
            self.native_fullscreen.pending.is_some() || self.native_fullscreen.target.is_some();
        // AppKit reports the change asynchronously. Keep a later request until
        // the first one has been observed, including across a project switch.
        if let Some(pending) = self.native_fullscreen.pending {
            if pending != actual {
                return;
            }
            self.native_fullscreen.pending = None;
        }
        let full_screen_changed =
            std::mem::replace(&mut self.native_fullscreen.actual, actual) != actual;
        let old = self.view_mode.mode();
        if let Some(target) = self.native_fullscreen.target.take() {
            if target != actual {
                self.native_fullscreen.pending = Some(target);
                window.toggle_fullscreen();
            }
        } else if !actual && self.view_mode.full_screen_lost() {
            self.sync_view_mode_menu(window, cx);
            cx.notify();
        }
        if full_screen_changed && !requested || old != self.view_mode.mode() {
            self.mark_dock_layout_dirty(cx);
        }
    }

    pub(crate) fn sync_view_mode_menu(&self, window: &Window, cx: &mut App) {
        if window.is_window_active() {
            for (mode, action) in MODES {
                crate::analysis::set_menu_check(action, self.view_mode.mode() == mode, cx);
            }
        }
    }

    fn toggle_full_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode.mode().needs_full_screen() {
            self.set_view_mode(ViewMode::Normal, window, cx);
        } else {
            let target = self
                .native_fullscreen
                .target
                .or(self.native_fullscreen.pending)
                .unwrap_or_else(|| window.is_fullscreen());
            self.native_fullscreen.target = Some(!target);
            self.sync_view_mode(window, cx);
            self.mark_dock_layout_dirty(cx);
        }
    }

    fn toggle_view_mode(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_view_mode(self.view_mode.toggle_target(mode), window, cx);
    }

    pub(crate) fn skip_native_view_mode(&mut self) {
        self.native_fullscreen = NativeFullscreen {
            skip: true,
            ..Default::default()
        };
    }

    pub(crate) fn editor_theme<'a>(&self, cx: &'a App) -> &'a ThemeAdapter {
        cx.global::<ThemeAdapter>()
            .for_view_mode(self.view_mode.mode())
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let element = if ActionId::ToggleFullScreen.spec().enabled(context, true) {
        element.on_action(
            cx.listener(|this, _: &actions::ToggleFullScreen, window, cx| {
                this.toggle_full_screen(window, cx)
            }),
        )
    } else {
        element
    };
    if !ActionId::ToggleZen.spec().enabled(context, true) {
        return element;
    }
    element
        .on_action(
            cx.listener(|this, _: &actions::ToggleDistractionFree, window, cx| {
                this.toggle_view_mode(ViewMode::DistractionFree, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &actions::ToggleZen, window, cx| {
            this.toggle_view_mode(ViewMode::Zen, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &actions::TogglePresentation, window, cx| {
                this.toggle_view_mode(ViewMode::Presentation, window, cx)
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks_tests::Workbench;
    use gpui::TestAppContext;

    #[gpui::test]
    fn project_switch_finishes_a_queued_full_screen_exit(cx: &mut TestAppContext) {
        let mut work = Workbench::new(cx);
        work.update(|view, window, cx| {
            view.mark_dock_layout_dirty(cx);
            view.flush_dock_layout();
            view.load_dock_layout(cx);
            assert!(view.has_saved_dock_layout());
            assert!(!window.is_fullscreen());

            // Entry was sent to AppKit, then an exit was queued before its acknowledgement.
            let outgoing = NativeFullscreen {
                pending: Some(true),
                target: Some(false),
                ..NativeFullscreen::default()
            };
            view.transfer_view_mode_window(outgoing);
            view.sync_view_mode(window, cx);
            assert!(!window.is_fullscreen());
            window.toggle_fullscreen();
            view.sync_view_mode(window, cx);
            assert!(!window.is_fullscreen(), "queued exit was lost after entry");
        });
    }
}
