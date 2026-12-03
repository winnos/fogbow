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
    skip: bool,
    menu_dirty: bool,
}

impl Default for NativeFullscreen {
    fn default() -> Self {
        Self {
            target: None,
            pending: None,
            skip: false,
            menu_dirty: true,
        }
    }
}

impl Foundation {
    pub(crate) fn restore_view_mode(&mut self, mode: ViewMode) {
        self.view_mode.set(mode);
        self.native_fullscreen.target = mode.needs_full_screen().then_some(true);
        self.native_fullscreen.menu_dirty = true;
        if mode.hides_chrome() {
            self.focus.set(FocusRegion::Editor);
        }
    }

    pub(crate) fn transfer_view_mode_window(
        &mut self,
        native_fullscreen: NativeFullscreen,
        outgoing_mode: ViewMode,
    ) {
        self.native_fullscreen = native_fullscreen;
        self.native_fullscreen.menu_dirty = true;
        let incoming_fullscreen = self.view_mode.mode().needs_full_screen();
        if incoming_fullscreen || outgoing_mode.needs_full_screen() {
            self.native_fullscreen.target = Some(incoming_fullscreen);
        }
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
        if self.native_fullscreen.skip
            || (self.native_fullscreen.pending.is_none()
                && self.native_fullscreen.target.is_none()
                && !self.view_mode.mode().needs_full_screen())
        {
            return;
        }
        let actual = window.is_fullscreen();
        // AppKit reports the change asynchronously. Keep a later request until
        // the first one has been observed, including across a project switch.
        if let Some(pending) = self.native_fullscreen.pending {
            if pending != actual {
                return;
            }
            self.native_fullscreen.pending = None;
        }
        if let Some(target) = self.native_fullscreen.target.take() {
            if target != actual {
                self.native_fullscreen.pending = Some(target);
                window.toggle_fullscreen();
            }
        } else if !actual && self.view_mode.full_screen_lost() {
            self.mark_dock_layout_dirty(cx);
            self.sync_view_mode_menu(window, cx);
            cx.notify();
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
