use gpui::{Context, Pixels, Window};
use tempest_scopes::{BuiltIn, ScopeRef};

use crate::{
    foundation::Foundation,
    scope_picker::Site,
    state::{
        find_results::{Source, Status, TextQuery},
        git::Repo,
        lsp::Mark,
        scenes::ScopesScene,
        scopes::Field,
        settings_dialog::Page,
    },
};

const SOURCE: &str = "src không test";
const BROKEN: &str = "Broken";
const QUERY: &str = "export";

impl Foundation {
    pub fn prepare_scopes_scene_driver(&mut self) {
        // The fixture has no Git repository and needs no language server.
        self.lsp_environment.path.clear();
    }

    pub fn arrange_scopes_scene(
        &mut self,
        kind: ScopesScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scope_host.file.is_none()
            || self.server_trust() != Some(false)
            || self.dialog.is_some()
        {
            return;
        }
        match kind {
            ScopesScene::Settings | ScopesScene::SettingsInvalid => {
                if self.settings_dialog.is_none() {
                    self.open_settings_dialog(Page::Scopes, window, cx);
                }
                let name = if kind == ScopesScene::Settings {
                    SOURCE
                } else {
                    BROKEN
                };
                if let Some(settings) = self.scope_settings()
                    && let Some(index) = settings
                        .drafts
                        .iter()
                        .position(|draft| draft.name() == name)
                {
                    let row = BuiltIn::ALL.len() + index;
                    if settings.selected != Some(row) {
                        self.select_scope_settings_row(row, window, cx);
                    }
                }
            }
            ScopesScene::FindPicker => {
                let scope = ScopeRef::User(SOURCE.into());
                if self.find_window.window.active().is_none() {
                    self.begin_text_find(
                        TextQuery {
                            pattern: QUERY.into(),
                            scope: Some(scope),
                            ..TextQuery::default()
                        },
                        window,
                        cx,
                    );
                    self.start_text_find(cx);
                } else if self.scopes_scene_find_done() && self.scope_picker().is_none() {
                    let anchor = self.find_window.scope_button_bounds.get();
                    if anchor.size.width > Pixels::ZERO {
                        self.open_scope_picker(Site::Find, anchor, scope, window, cx);
                    }
                }
            }
        }
        self.hold_scene_caret(cx);
    }

    pub fn scopes_scene_ready(&self, kind: ScopesScene) -> bool {
        if self.scope_host.file.is_none()
            || self.dialog.is_some()
            || self.server_trust() != Some(false)
            || self.lsp_status.presentation(self.server_trust()).0 == Mark::Busy
            || matches!(self.git.state.repo, Repo::Opening)
            || !self.scene_caret_held()
            || self.scope_host.preview.task_pending()
            || self.scope_host.preview.state.is_counting()
        {
            return false;
        }
        match kind {
            ScopesScene::Settings => {
                self.scope_settings()
                    .and_then(|settings| settings.selected_user())
                    .is_some_and(|draft| draft.name() == SOURCE)
                    && self.scope_host.preview.state.message().is_some()
            }
            ScopesScene::SettingsInvalid => self.scope_settings().is_some_and(|settings| {
                let error = self
                    .scopes
                    .users
                    .iter()
                    .find(|scope| scope.scope.name == BROKEN)
                    .and_then(|scope| scope.matcher.as_ref().err());
                settings
                    .selected_user()
                    .is_some_and(|draft| draft.name() == BROKEN && draft.matcher().is_err())
                    && error.is_some_and(|error| {
                        settings.selected_error(Field::Pattern) == Some(error.to_string())
                    })
            }),
            ScopesScene::FindPicker => {
                self.scopes_scene_find_done()
                    && self.scope_picker().is_some_and(|picker| {
                        picker.site == Site::Find
                            && [
                                (SOURCE, true, true),
                                (BuiltIn::ChangedFiles.label(), false, false),
                                (BROKEN, false, false),
                            ]
                            .into_iter()
                            .all(|(label, enabled, checked)| {
                                picker.rows.iter().any(|row| {
                                    row.label == label
                                        && row.enabled == enabled
                                        && row.checked == checked
                                })
                            })
                    })
            }
        }
    }

    fn scopes_scene_find_done(&self) -> bool {
        self.find_window.window.active().is_some_and(|session| {
            matches!(&session.source, Source::Text(query) if query.pattern == QUERY
                && matches!(&query.scope, Some(ScopeRef::User(name)) if name == SOURCE))
                && matches!(&session.run.status, Status::Done(summary) if summary.matches > 0)
        })
    }
}
