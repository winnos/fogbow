//! Workbench queries that use the shared popup session and native text input.
use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    popup::{QueryPaint, Session, paint_query_with_ellipsis},
    state::{
        documents::DocumentId,
        measurement::Target,
        popup::{Mode, Popup},
    },
    theme_adapter::ThemeAdapter,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owned {
    PutLabel,
    RecentChanges(crate::recent_changes::Load),
    HistoryFilter(DocumentId),
    Tsconfig(Vec<std::path::PathBuf>),
    LogFilter(crate::state::git_log::Field),
    VcsOperations {
        tree_focused: bool,
        items: Vec<crate::state::vcs_operations::Item>,
    },
    SurroundWith,
    PostfixExpression,
    Generate,
    GenerateMembers,
    IntroduceField,
    ChangeSignature,
    ExtractComponent,
    BookmarkMnemonic {
        target: BookmarkMnemonicTarget,
        grid: Box<crate::state::bookmark_picker::Grid>,
    },
    ShowBookmarks(Vec<tempest_bookmarks::Bookmark>),
    BookmarkDescription(tempest_bookmarks::BookmarkId),
    NavigationBar,
    ScopePicker(Box<crate::scope_picker::Picker>),
    ScratchLanguage,
    QuickSwitch(crate::state::quick_switch::Level),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BookmarkMnemonicTarget {
    File(std::path::PathBuf),
    Line {
        document: DocumentId,
        version: u64,
        row: usize,
    },
}

impl Foundation {
    pub(crate) fn open_owned_popup(
        &mut self,
        kind: Owned,
        state: Popup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.close_signature();
        self.close_completion();
        // The editor's Escape handler runs before the popup's key handler.
        self.end_snippet(cx);
        self.begin_popup(state.mode != Mode::ListOnly, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(Session {
            state,
            ..Session::empty(max)
        });
        self.diff.owned_popup = Some((self.popup_generation, kind));
        cx.notify();
    }

    pub(crate) fn owned_popup(&self) -> Option<&Owned> {
        let (generation, kind) = self.diff.owned_popup.as_ref()?;
        (self.popup.is_some() && *generation == self.popup_generation).then_some(kind)
    }

    pub(crate) fn owned_popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if matches!(key, "enter" | "escape" | "tab") && self.input_composition().is_some() {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                _ => return true,
            }
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
            if let Some(Owned::HistoryFilter(id)) = self.owned_popup() {
                self.sync_history_filter_input(*id, cx);
            }
            if let Some(Owned::LogFilter(_)) = self.owned_popup() {
                self.sync_log_filter(cx);
            }
            if let Some(Owned::VcsOperations { .. }) = self.owned_popup() {
                self.sync_vcs_operations();
            }
            if self.owned_popup() == Some(&Owned::ChangeSignature) {
                self.sync_change_signature();
            }
            if self.owned_popup() == Some(&Owned::ExtractComponent) {
                self.sync_extract_component();
            }
            if matches!(self.owned_popup(), Some(Owned::NavigationBar)) {
                self.sync_navigation_filter();
            }
            if matches!(self.owned_popup(), Some(Owned::ScopePicker(_))) {
                self.sync_scope_picker_filter();
            }
            if matches!(self.owned_popup(), Some(Owned::ScratchLanguage)) {
                self.sync_owned_popup(cx);
            }
            if self.quick_switch_level().is_some() {
                self.sync_quick_switch();
            }
            return true;
        }
        match self.owned_popup() {
            Some(Owned::PutLabel) => self.put_label_key(key, window, cx),
            Some(Owned::RecentChanges(_)) => self.recent_changes_key(event, window, cx),
            Some(Owned::HistoryFilter(id)) => self.history_filter_key(*id, key, window, cx),
            Some(Owned::Tsconfig(_)) => self.tsconfig_chooser_key(key, window, cx),
            Some(Owned::LogFilter(field)) => self.log_filter_key(*field, key, window, cx),
            Some(Owned::VcsOperations { .. }) => {
                self.vcs_operations_key(&event.keystroke, window, cx)
            }
            Some(Owned::SurroundWith) => self.surround_with_key(event, window, cx),
            Some(Owned::PostfixExpression) => self.postfix_expression_key(event, window, cx),
            Some(Owned::Generate) => self.generate_key(key, window, cx),
            Some(Owned::GenerateMembers) => self.generate_members_key(event, window, cx),
            Some(Owned::IntroduceField) => self.introduce_field_key(event, window, cx),
            Some(Owned::ChangeSignature) => self.change_signature_key(event, window, cx),
            Some(Owned::ExtractComponent) => self.extract_component_key(event, window, cx),
            Some(Owned::BookmarkMnemonic { .. }) => {
                self.bookmark_mnemonic_key(&event.keystroke, window, cx)
            }
            Some(Owned::ShowBookmarks(_)) => self.show_bookmarks_key(&event.keystroke, window, cx),
            Some(Owned::BookmarkDescription(id)) => {
                self.bookmark_description_key(*id, key, window, cx)
            }
            Some(Owned::NavigationBar) => self.navigation_bar_key(&event.keystroke, window, cx),
            Some(Owned::ScopePicker(_)) => self.scope_picker_key(key, window, cx),
            Some(Owned::ScratchLanguage) => self.picker_key(key, window, cx),
            Some(Owned::QuickSwitch(level)) => {
                self.quick_switch_key(*level, &event.keystroke, window, cx)
            }
            None => false,
        }
    }

    pub(crate) fn sync_owned_popup(&mut self, cx: &mut Context<Self>) {
        match self.owned_popup() {
            Some(Owned::RecentChanges(_)) => self.sync_recent_changes(cx),
            Some(Owned::HistoryFilter(id)) => self.sync_history_filter_input(*id, cx),
            Some(Owned::Tsconfig(_)) => self.sync_tsconfig_chooser(),
            Some(Owned::LogFilter(_)) => self.sync_log_filter(cx),
            Some(Owned::VcsOperations { .. }) => self.sync_vcs_operations(),
            Some(Owned::SurroundWith) => self.sync_surround_with(),
            Some(Owned::PostfixExpression) => {}
            Some(Owned::GenerateMembers) => {}
            Some(Owned::IntroduceField) => {}
            Some(Owned::ChangeSignature) => self.sync_change_signature(),
            Some(Owned::ExtractComponent) => self.sync_extract_component(),
            Some(Owned::BookmarkMnemonic { .. } | Owned::ShowBookmarks(_)) => {}
            Some(Owned::NavigationBar) => self.sync_navigation_filter(),
            Some(Owned::ScopePicker(_)) => self.sync_scope_picker_filter(),
            Some(Owned::QuickSwitch(_)) => self.sync_quick_switch(),
            _ => {
                if let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) {
                    popup.state.filter(&input.text());
                }
            }
        }
    }

    pub(crate) fn render_owned_popup(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        match self.owned_popup()? {
            Owned::PutLabel => Some(self.render_put_label(a, window, cx)),
            Owned::RecentChanges(load) => Some(self.render_recent_changes(load, a, window, cx)),
            Owned::HistoryFilter(_) => None,
            Owned::Tsconfig(_) => Some(self.render_tsconfig_chooser(a, window, cx)),
            Owned::LogFilter(field) => Some(self.render_log_filter(*field, a, window, cx)),
            Owned::VcsOperations { .. } => Some(self.render_vcs_operations(a, window, cx)),
            Owned::SurroundWith => self.render_surround_with(a, window, cx),
            Owned::PostfixExpression => self.render_postfix_expression(a, window, cx),
            Owned::Generate => self.render_generate(a, window, cx),
            Owned::GenerateMembers => self.render_generate_members(a, window, cx),
            Owned::IntroduceField => self.render_introduce_field(a, window, cx),
            Owned::ChangeSignature => self.render_change_signature(a, window, cx),
            Owned::ExtractComponent => self.render_extract_component(a, window, cx),
            Owned::BookmarkMnemonic { grid, .. } => {
                Some(self.render_bookmark_mnemonic(grid, a, window, cx))
            }
            Owned::ShowBookmarks(_) => Some(self.render_show_bookmarks(a, window, cx)),
            Owned::BookmarkDescription(_) => Some(self.render_line_popup(
                "bookmark-description",
                "Edit Bookmark Description",
                "Description",
                a,
                window,
                cx,
            )),
            Owned::NavigationBar => Some(self.render_navigation_dropdown(a, window, cx)),
            Owned::ScopePicker(picker) => Some(self.render_scope_picker(picker, a, window, cx)),
            Owned::ScratchLanguage => self.render_picker_popup(a, window, cx),
            Owned::QuickSwitch(level) => Some(self.render_quick_switch(*level, a, window, cx)),
        }
    }

    pub(crate) fn owned_popup_query(
        &self,
        placeholder: &'static str,
        ellipsis: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let owner = cx.entity();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let bounds = owner.update(cx, |view, cx| {
                    view.owned_popup()?;
                    let (Some(popup), Some(input)) = (&view.popup, &view.line_input) else {
                        return None;
                    };
                    let bounds = paint_query_with_ellipsis(
                        view,
                        QueryPaint {
                            input,
                            placeholder,
                            scroll: &popup.query_scroll,
                            target: Target::LineInput {
                                session: view.popup_generation,
                                revision: input.revision,
                                generation: view.input.composition_generation,
                            },
                        },
                        bounds,
                        window,
                        cx,
                        ellipsis,
                    );
                    view.input.line_bounds = Some(bounds);
                    Some(bounds)
                });
                if let Some(bounds) = bounds {
                    let focus = owner.read(cx).focus_handle.clone();
                    window.handle_input(&focus, ElementInputHandler::new(bounds, owner), cx);
                }
            },
        )
        .absolute()
        .size_full()
    }
    pub(crate) fn load_owned_form_line(
        &mut self,
        text: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::line_input::LineInput;
        use tempest_text::{Buffer, SelectionSet};

        self.line_input = text.map(|text| LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..LineInput::default()
        });
        self.popup.as_ref().unwrap().query_scroll.set(0.);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }
}
