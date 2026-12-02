use std::path::Path;

use gpui::{Context, EntityInputHandler, Window};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        actions::ActionId,
        diagnostics::{Diagnostic, Severity},
        dialog::Dialog,
        dock::ToolWindowId,
        git::{Off, Repo},
        git_history::Scope,
        git_log::{Field, Filters},
        git_view::{DiffBase, DiffMode},
        git_window::Tab,
        merge::{Choice, PaneSide},
        scenes::GitScene,
        vcs::{Page, Row, SyncOperation, Target},
    },
};

const EMPTY_LOG_TEXT: &str = "no commit has this message";

impl Foundation {
    pub fn arrange_git_scene(
        &mut self,
        kind: GitScene,
        fixture: &Path,
        trust_directory: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            GitScene::WorktreeTrust
            | GitScene::GutterMarkers
            | GitScene::HunkPopup
            | GitScene::DiffSideBySide
            | GitScene::DiffUnified
            | GitScene::MergeView
            | GitScene::MergeResolved
            | GitScene::BranchesPopup
            | GitScene::BranchActions
            | GitScene::BranchNew
            | GitScene::WidgetOff
            | GitScene::SyncProgress
            | GitScene::SyncError => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::CloneDialog | GitScene::CloneProgress | GitScene::CloneInvalid => {
                self.arrange_clone_scene(fixture, kind, window, cx);
            }
            GitScene::CommitWindow | GitScene::CommitComposing | GitScene::CommitAmend => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::Log | GitScene::RevisionDiff => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::LogFiltered | GitScene::LogFilterTelex | GitScene::LogEmpty => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::HistoryFile
            | GitScene::HistorySelection
            | GitScene::EditorMenuGit
            | GitScene::TreeMenuGit => {
                self.clear_menu(cx);
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
                if kind == GitScene::TreeMenuGit {
                    self.show_tool_window(ToolWindowId::Project, window, cx);
                    self.arrange_tree(crate::tree::TreeScene::Main, cx);
                }
            }
            GitScene::StashList | GitScene::StashDialog | GitScene::StashDropConfirm => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::Annotate | GitScene::AnnotateHover => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::InlineAuthor => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
            GitScene::VersionControlSettings => {}
            GitScene::VcsOperations | GitScene::VcsOperationsFiltered => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
        }
    }

    pub fn advance_git_scene(
        &mut self,
        kind: GitScene,
        fixture: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == GitScene::VersionControlSettings {
            if self.settings_dialog.is_none() {
                self.open_settings_dialog(
                    crate::state::settings_dialog::Page::VersionControl,
                    window,
                    cx,
                );
            }
            return;
        }
        if matches!(
            kind,
            GitScene::CloneDialog | GitScene::CloneProgress | GitScene::CloneInvalid
        ) {
            return;
        }
        if kind == GitScene::WidgetOff {
            self.answer_repository_trust(false, cx);
            return;
        }
        if kind == GitScene::WorktreeTrust || !matches!(self.git.state.repo, Repo::Ready(_)) {
            return;
        }
        if matches!(kind, GitScene::Log | GitScene::RevisionDiff) {
            self.advance_git_log_scene(kind, window, cx);
            return;
        }
        if matches!(
            kind,
            GitScene::LogFiltered | GitScene::LogFilterTelex | GitScene::LogEmpty
        ) {
            self.advance_log_filter_scene(kind, window, cx);
            return;
        }
        if matches!(
            kind,
            GitScene::HistoryFile
                | GitScene::HistorySelection
                | GitScene::EditorMenuGit
                | GitScene::TreeMenuGit
        ) {
            self.advance_git_history_scene(kind, fixture, window, cx);
            return;
        }
        if matches!(
            kind,
            GitScene::CommitWindow | GitScene::CommitComposing | GitScene::CommitAmend
        ) {
            self.advance_commit_scene(kind, window, cx);
            return;
        }
        if matches!(
            kind,
            GitScene::StashList | GitScene::StashDialog | GitScene::StashDropConfirm
        ) {
            self.advance_stash_scene(kind, window, cx);
            return;
        }
        if matches!(kind, GitScene::Annotate | GitScene::AnnotateHover) {
            self.advance_annotate_scene(kind, fixture, cx);
            return;
        }
        if kind == GitScene::InlineAuthor {
            if !self.settings.git_annotate_inline_author {
                self.settings.git_annotate_inline_author = true;
                cx.notify();
            }
            let path = fixture.join("src/cache.ts");
            if self.documents.active().is_none_or(|doc| doc.path != path) {
                self.open_document(path, cx);
            }
            return;
        }
        if matches!(
            kind,
            GitScene::VcsOperations | GitScene::VcsOperationsFiltered
        ) {
            let path = fixture.join("README.md");
            if self.documents.active().is_none_or(|doc| doc.path != path) {
                self.open_document(path, cx);
            } else if !matches!(self.owned_popup(), Some(Owned::VcsOperations { .. })) {
                self.focus_editor(window, cx);
                self.open_vcs_operations(window, cx);
                if kind == GitScene::VcsOperationsFiltered {
                    self.replace_text_in_range(None, "sta", window, cx);
                }
            }
            return;
        }
        if kind == GitScene::SyncProgress {
            if self.vcs_sync_operation().is_none()
                && let Some(session) = &self.git.session
            {
                self.vcs.sync = Some(crate::vcs_sync::Pending::new(
                    &session.repo,
                    SyncOperation::Fetch,
                ));
                self.git.state.start_write("Fetch".into(), true);
                self.git.state.progress(tempest_git::Progress::Phase {
                    remote: "origin".into(),
                    phase: "Receiving objects".into(),
                    current: 42,
                    total: Some(100),
                    done: false,
                });
                cx.notify();
            }
            return;
        }
        if kind == GitScene::SyncError {
            self.start_vcs_sync(SyncOperation::Push, cx);
            return;
        }
        if matches!(
            kind,
            GitScene::BranchesPopup | GitScene::BranchActions | GitScene::BranchNew
        ) {
            if self.popup.is_none() {
                self.open_branches_popup(window, cx);
            }
            if kind == GitScene::BranchActions
                && let Some(branches) = self
                    .popup
                    .as_ref()
                    .and_then(|popup| popup.branches.as_ref())
                && matches!(branches.page, Page::Branches)
                && let Some(row) = branches.rows.iter().position(
                    |row| matches!(row, Row::Branch(Target::Local(branch)) if !branch.current),
                )
            {
                self.accept_branch_row(row, window, cx);
            }
            if kind == GitScene::BranchNew {
                if self
                    .popup
                    .as_ref()
                    .and_then(|popup| popup.branches.as_ref())
                    .is_some_and(|branches| matches!(branches.page, Page::Branches))
                {
                    self.accept_branch_row(0, window, cx);
                }
                if self
                    .line_input
                    .as_ref()
                    .is_some_and(|input| input.text().is_empty())
                {
                    self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                }
            }
            return;
        }
        let path = fixture.join("cache.ts");
        if matches!(kind, GitScene::MergeView | GitScene::MergeResolved) {
            let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
                self.open_document(path, cx);
                return;
            };
            if let Some(merge) = doc.merge()
                && kind == GitScene::MergeResolved
            {
                let pending: Vec<_> = merge
                    .chunks
                    .iter()
                    .enumerate()
                    .filter_map(|(index, chunk)| chunk.unresolved().then_some(index))
                    .collect();
                for index in pending {
                    self.choose_merge_chunk(index, Choice::Accept(PaneSide::Left), cx);
                }
            }
            return;
        }
        if matches!(kind, GitScene::DiffSideBySide | GitScene::DiffUnified) {
            let active = self.documents.active().and_then(|doc| doc.diff());
            match active {
                None => {
                    self.focus_editor(window, cx);
                    self.open_git_diff(path, DiffBase::HeadVsWorktree, cx);
                }
                Some(tab) if kind == GitScene::DiffUnified && tab.mode == DiffMode::SideBySide => {
                    self.toggle_diff_layout(cx);
                }
                Some(_) => {}
            }
            return;
        }
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if kind == GitScene::HunkPopup {
            if self.hunk_popup.is_none() && doc.changes.at_row(1).is_some() {
                self.focus_editor(window, cx);
                self.show_change_at_row(1, None, window, cx);
            }
            return;
        }
        if doc.changes.rows().len() < 5 || !self.active_syntax_ready() || self.git_scene_ready(kind)
        {
            return;
        }
        let id = doc.id;
        let Some(buffer) = &doc.buffer else { return };
        let text = buffer.to_string();
        let Some(error) = text.find("MissingFlag") else {
            return;
        };
        let headers = ["function flush", "function refresh"];
        self.focus_editor(window, cx);
        for header in headers {
            let Some(offset) = text.find(header) else {
                return;
            };
            self.select_at(offset, false, false, cx);
            self.editor_command(ActionId::Fold, window, cx);
        }
        let doc = self
            .documents
            .get_mut(id)
            .expect("Git gutter scene document");
        doc.diagnostics.entries = std::sync::Arc::new(vec![Diagnostic {
            server: tempest_lsp::lifecycle::ServerId(0),
            range: error..error + "MissingFlag".len(),
            severity: Severity::Error,
            unnecessary: false,
            deprecated: false,
            source: Some("ts".into()),
            code: Some("2304".into()),
            message: "Cannot find name 'MissingFlag'".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    }

    pub fn git_scene_ready(&self, kind: GitScene) -> bool {
        match kind {
            GitScene::WorktreeTrust => {
                matches!(self.git.state.repo, Repo::Off(Off::UntrustedWorktree(_)))
                    && self
                        .dialog
                        .as_ref()
                        .is_some_and(Dialog::is_repository_trust)
            }
            GitScene::GutterMarkers => self.documents.active().is_some_and(|doc| {
                doc.changes.rows().len() >= 5
                    && doc.folds.iter().count() >= 2
                    && !doc.diagnostics.entries.is_empty()
            }),
            GitScene::DiffSideBySide | GitScene::DiffUnified => {
                let mode = if kind == GitScene::DiffUnified {
                    DiffMode::Unified
                } else {
                    DiffMode::SideBySide
                };
                self.documents
                    .active()
                    .and_then(|doc| doc.diff())
                    .is_some_and(|tab| {
                        tab.mode == mode
                            && tab.content.as_ref().is_some_and(|data| {
                                data.as_ref()
                                    .is_ok_and(|data| !data.layout(mode).changes.is_empty())
                            })
                    })
            }
            GitScene::HunkPopup => self.hunk_popup.as_ref().is_some_and(|popup| {
                popup
                    .previews
                    .first()
                    .is_some_and(|preview| preview.stage && preview.rollback)
                    && popup.bounds.get().width > 0.
            }),
            GitScene::MergeView | GitScene::MergeResolved => self
                .documents
                .active()
                .and_then(|doc| doc.merge())
                .is_some_and(|merge| {
                    merge.chunks.len() == 2
                        && merge.unresolved()
                            == if kind == GitScene::MergeResolved {
                                0
                            } else {
                                2
                            }
                }),
            GitScene::BranchesPopup => self
                .popup
                .as_ref()
                .and_then(|popup| popup.branches.as_ref())
                .is_some_and(|branches| {
                    matches!(branches.page, Page::Branches)
                        && branches
                            .catalog
                            .as_ref()
                            .is_some_and(|catalog| !catalog.remote.is_empty())
                        && self.vcs.bounds.get().width > 0.
                }),
            GitScene::BranchActions => self
                .popup
                .as_ref()
                .and_then(|popup| popup.branches.as_ref())
                .is_some_and(|branches| matches!(branches.page, Page::Actions(_))),
            GitScene::BranchNew => {
                self.popup
                    .as_ref()
                    .and_then(|popup| popup.branches.as_ref())
                    .is_some_and(|branches| matches!(branches.page, Page::Name(_)))
                    && self
                        .line_input
                        .as_ref()
                        .is_some_and(|input| input.composition().is_some())
            }
            GitScene::WidgetOff => {
                matches!(self.git.state.repo, Repo::Off(Off::UntrustedWorktree(_)))
                    && self.dialog.is_none()
                    && self.vcs.bounds.get().width > 0.
            }
            GitScene::SyncProgress => {
                self.git
                    .state
                    .activity
                    .as_ref()
                    .is_some_and(|activity| activity.percent == Some(42))
                    && self.vcs.bounds.get().width > 0.
            }
            GitScene::SyncError => self.dialog.as_ref().is_some_and(|dialog| {
                dialog
                    .buttons
                    .iter()
                    .any(|button| button.choice == crate::state::dialog::Choice::UpdateProject)
            }),
            GitScene::CloneDialog => self.clone_dialog.as_ref().is_some_and(|form| {
                form.model.request().is_ok() && self.input.line_bounds.is_some()
            }),
            GitScene::CloneProgress => self.clone_dialog.as_ref().is_some_and(|form| {
                matches!(&form.model.phase,
                    crate::state::clone_dialog::Phase::Cloning(activity) if activity.phase.is_some())
            }),
            GitScene::CloneInvalid => self.clone_dialog.as_ref().is_some_and(|form| {
                matches!(form.model.request(), Err(crate::state::clone_dialog::Invalid::MissingParent))
                    && self.input.line_bounds.is_some()
            }),
            GitScene::CommitWindow | GitScene::CommitComposing | GitScene::CommitAmend => {
                self.commit_scene_ready(kind)
            }
            GitScene::Log => self.git_tab_showing(Tab::Log)
                && self.git.log.idle()
                && matches!(&self.git.log.details.content, Some(Ok(details)) if details.summary.parents.len() > 1 && !details.files.is_empty()),
            GitScene::RevisionDiff => self.documents.active().and_then(|doc| doc.diff()).is_some_and(|tab| {
                matches!(tab.base, DiffBase::Revisions(_))
                    && matches!(&tab.content, Some(Ok(rows)) if rows.hunks > 0)
            }) && self.git.log.idle(),
            GitScene::LogFiltered | GitScene::LogFilterTelex | GitScene::LogEmpty => {
                let log = &self.git.log;
                self.git_tab_showing(Tab::Log) && log.idle() && log.model.error.is_none() && match kind {
                    GitScene::LogFiltered => {
                        log.filters.author.as_deref() == Some("An Nguyen")
                            && log.filters.text.as_deref() == Some("cache")
                            && !log.model.graph && !log.model.rows.is_empty()
                    }
                    GitScene::LogFilterTelex => {
                        matches!(self.owned_popup(), Some(Owned::LogFilter(Field::Text)))
                            && self.input_composition().is_some_and(|mark| mark.text == "tiếng")
                    }
                    GitScene::LogEmpty => {
                        log.filters.text.as_deref() == Some(EMPTY_LOG_TEXT) && log.model.rows.is_empty()
                    }
                    _ => unreachable!(),
                }
            }
            GitScene::HistoryFile | GitScene::HistorySelection => {
                self.git_tab_showing(Tab::History)
                    && self.git.history.tab.as_ref().is_some_and(|tab| {
                        !tab.model.loading
                            && if kind == GitScene::HistoryFile {
                                tab.model.rows.iter().any(|row| row.previous_path.is_some())
                            } else {
                                tab.model.uncommitted && !tab.model.rows.is_empty()
                            }
                    })
            }
            GitScene::EditorMenuGit => self.editor_menu_visible() && self.git_submenu_painted(),
            GitScene::TreeMenuGit => self.menu_target.is_some() && self.git_submenu_painted(),
            GitScene::StashList => self.stash_list_scene_ready(),
            GitScene::StashDialog => self.git.stash.form.is_some() && self.input.line_bounds.is_some(),
            GitScene::StashDropConfirm => self.stash_list_scene_ready()
                && self.dialog.as_ref().is_some_and(Dialog::is_stash_drop),
            GitScene::Annotate | GitScene::AnnotateHover => self.annotations_scene_ready(kind),
            GitScene::InlineAuthor => self.documents.active().is_some_and(|doc| {
                doc.annotate.read.is_none()
                    && doc.buffer.as_ref().is_some_and(|buffer| {
                        self.inline_author_hint(doc.id, buffer, doc.version, &doc.selections).is_some()
                    })
            }),
            GitScene::VersionControlSettings => self.settings_dialog.as_ref().is_some_and(|dialog| {
                dialog.page == crate::state::settings_dialog::Page::VersionControl
            }),
            GitScene::VcsOperations | GitScene::VcsOperationsFiltered => {
                matches!(self.owned_popup(), Some(Owned::VcsOperations { .. }))
                    && self.input.line_bounds.is_some()
                    && self.popup.as_ref().is_some_and(|popup| {
                        if kind == GitScene::VcsOperationsFiltered {
                            popup.state.query() == "sta" && popup.state.filtered.len() == 1
                        } else {
                            popup.state.filtered.len() == crate::state::vcs_operations::ROWS.len()
                        }
                    })
            }
        }
    }

    fn stash_list_scene_ready(&self) -> bool {
        let stash = &self.git.stash;
        self.git_tab_showing(Tab::Stash)
            && stash.list_read.is_none()
            && stash.file_read.is_none()
            && stash.list.selected().is_some()
            && matches!(&stash.list.changes, Some((_, Ok(files))) if files.iter().any(|file| file.left.is_none()))
    }

    fn advance_stash_scene(&mut self, kind: GitScene, window: &mut Window, cx: &mut Context<Self>) {
        if kind == GitScene::StashDialog {
            if self.git.stash.form.is_none() {
                self.open_stash_dialog(window, cx);
                if self.git.stash.form.is_some() {
                    self.replace_text_in_range(None, "Cache work in progress", window, cx);
                }
            }
        } else if !self.git_tab_showing(Tab::Stash) {
            self.show_git_tab(Tab::Stash, window, cx);
        } else if kind == GitScene::StashDropConfirm
            && self.stash_list_scene_ready()
            && self.dialog.is_none()
        {
            self.request_drop_stash(cx);
        }
    }

    fn advance_git_history_scene(
        &mut self,
        kind: GitScene,
        fixture: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == GitScene::HistoryFile {
            if self.git.history.tab.is_none() {
                self.show_git_history(
                    Scope::File(fixture.join("src/session/lookup.ts")),
                    None,
                    window,
                    cx,
                );
            }
            return;
        }
        if kind == GitScene::TreeMenuGit {
            if self.menu_target.is_some() {
                self.arrange_git_submenu(cx);
            } else if self.tree_scene_ready(cx)
                && let Some(tree) = &self.project
            {
                tree.update(cx, |tree, cx| {
                    tree.request_context_path(&fixture.join("src/session/store.ts"), cx);
                });
            }
            return;
        }
        if self.git.history.tab.is_some() || self.editor_menu_visible() {
            self.arrange_git_submenu(cx);
            return;
        }
        let path = fixture.join("src/cache.ts");
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .filter(|doc| doc.path == path)
        else {
            self.open_document(path, cx);
            return;
        };
        let Some(buffer) = &doc.buffer else {
            return;
        };
        let start = if kind == GitScene::HistorySelection {
            buffer.line_to_byte(4)
        } else {
            0
        };
        let end = if kind == GitScene::HistorySelection {
            buffer.len_bytes()
        } else {
            buffer.line_to_byte(1)
        };
        doc.selections = tempest_text::SelectionSet {
            selections: vec![tempest_text::Selection {
                anchor: start,
                head: end,
            }],
        };
        if kind == GitScene::HistorySelection {
            self.run_git_history_action(true, window, cx);
        } else {
            self.arrange_editor_menu(window, cx);
            self.arrange_git_submenu(cx);
        }
    }

    fn advance_git_log_scene(
        &mut self,
        kind: GitScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == GitScene::RevisionDiff
            && self
                .documents
                .active()
                .and_then(|doc| doc.diff())
                .is_some_and(|tab| matches!(tab.base, DiffBase::Revisions(_)))
        {
            return;
        }
        if !self.git_tab_showing(Tab::Log) {
            self.show_git_tab(Tab::Log, window, cx);
        }
        if self.git.log.model.selected.is_none()
            && let Some(row) = self
                .git
                .log
                .model
                .rows
                .iter()
                .find(|row| row.commit.parents.len() > 1)
        {
            self.select_git_log_commit(row.commit.oid.clone(), cx);
        }
        if kind == GitScene::RevisionDiff
            && self.git_scene_ready(GitScene::Log)
            && let Some(Ok(details)) = &self.git.log.details.content
            && let Some(file) = details.files.first().cloned()
            && self.open_revision_diff(&file, cx).is_some()
        {
            self.hide_dock_side(self.dock.side_of(ToolWindowId::Git), window, cx);
            self.focus_editor(window, cx);
        }
    }

    fn advance_log_filter_scene(
        &mut self,
        kind: GitScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.git_tab_showing(Tab::Log) {
            self.show_git_tab(Tab::Log, window, cx);
        }
        match kind {
            GitScene::LogFiltered => self.apply_log_filters(
                Filters {
                    author: Some("An Nguyen".into()),
                    text: Some("cache".into()),
                    ..Filters::default()
                },
                cx,
            ),
            GitScene::LogFilterTelex => {
                if !matches!(self.owned_popup(), Some(Owned::LogFilter(Field::Text))) {
                    self.open_log_filter(Field::Text, window, cx);
                    self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                }
            }
            GitScene::LogEmpty => self.apply_log_filters(
                Filters {
                    text: Some(EMPTY_LOG_TEXT.into()),
                    ..Filters::default()
                },
                cx,
            ),
            _ => unreachable!(),
        }
    }
}

pub fn prepare_git_annotate_fixture(directory: &Path) -> std::io::Result<std::path::PathBuf> {
    use std::fs;
    use tempest_git::fixture::git;

    let root = directory.join("annotate-repository");
    fs::create_dir_all(root.join("src"))?;
    git(&root, &["init", "-b", "main"])?;
    let file = root.join("src/cache.ts");
    let mut source = String::new();
    for (index, (setting, value, author)) in [
        ("capacity", 64, "An Nguyen"),
        ("timeout", 100, "Sam Rivera"),
        ("retries", 3, "Jo Park"),
        ("warmup", 12, "Priya Shah"),
        ("buckets", 8, "An Nguyen"),
    ]
    .into_iter()
    .enumerate()
    {
        source.push_str(&format!("export const {setting} = {value};\n"));
        fs::write(&file, &source)?;
        git(&root, &["add", "--", "src/cache.ts"])?;
        git(
            &root,
            &[
                "commit",
                "--author",
                &format!("{author} <tempest@example.invalid>"),
                "--date",
                &format!("2024-0{}-15T12:00:00+07:00", index + 1),
                "-m",
                &format!("Configure cache {setting}"),
                "-m",
                "Keep cache defaults predictable during the rollout.",
            ],
        )?;
    }
    source.push_str("// Tune this profile before rollout.\n");
    fs::write(&file, source)?;
    root.canonicalize()
}

impl Foundation {
    fn advance_annotate_scene(&mut self, kind: GitScene, fixture: &Path, cx: &mut Context<Self>) {
        let path = fixture.join("src/cache.ts");
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        let Some(buffer) = &doc.buffer else {
            return;
        };
        if !doc.annotate.on {
            let id = doc.id;
            let line = buffer.line_count().saturating_sub(2);
            let byte = buffer.line_to_byte(line);
            self.documents.get_mut(id).unwrap().selections =
                tempest_text::SelectionSet::caret(byte);
            self.toggle_annotate(cx);
        } else if kind == GitScene::AnnotateHover
            && doc.annotate.ready().is_some()
            && doc.annotate.hover.is_none()
            && let Some((id, bounds)) = self.input.bounds.filter(|(id, _)| *id == doc.id)
        {
            let scales = &cx.global::<crate::theme_adapter::ThemeAdapter>().scales;
            let anchor = crate::state::tooltip::Rect {
                x: bounds.origin.x.into(),
                y: f32::from(bounds.origin.y) + scales.space.step_1,
                width: 0.,
                height: scales.typography.code_md.line,
            };
            self.hover_annotation(id, Some((0, anchor)), cx);
        }
    }

    fn annotations_scene_ready(&self, kind: GitScene) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.annotate.read.is_none()
                && doc
                    .annotate
                    .ready()
                    .is_some_and(|rows| rows.version == doc.version)
                && (kind == GitScene::Annotate
                    || (doc.annotate.detail_read.is_none()
                        && doc.annotate.hover.is_some_and(|(line, _)| {
                            doc.annotate
                                .ready()
                                .and_then(|rows| rows.commit(line))
                                .is_some_and(|(commit, _)| {
                                    doc.annotate.details.contains_key(&commit.oid)
                                })
                        })))
        })
    }
}
