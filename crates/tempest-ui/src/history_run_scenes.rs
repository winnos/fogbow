//! Screenshot fixtures and readiness for the History and Run scenes.
use std::{
    cell::Cell,
    fs, io,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

use gpui::{App, Context, EntityInputHandler, Window};
use tempest_history::{Capture, EventKind, HistoryError, ProjectHistory, Retention};
use tempest_process::ExitStatus;
use tempest_run::{
    Target,
    typescript::{NodeVersion, Probe, choose},
};

use crate::{
    foundation::Foundation,
    install_notice::Armed,
    owned_popup::Owned,
    run::Console,
    run_hooks::Note,
    state::{
        dock::{Side, ToolWindowId},
        history_run_scenes::HistoryRunScene,
        install_notice::Shown,
        local_history::{HistoryTab, Scope, Status},
        problems_window::Tab,
        project_problems::{Source, Status as ProjectStatus},
        runs::{Identity, State},
        scenes::Step,
        terminal::{Emulator, Stream},
    },
};

const FILE: &str = "src/session/store.ts";
const RETRY_LINE: &str = "const DEFAULT_RETRIES = 3;";
const FOLDER: &str = "src/session";
const DELETED: &str = "src/session/legacy-store.ts";
const RETRY_ROW: u32 = 5;
const LABEL_MARK: &str = "tiếng";
const RUN_FILE: &str = "src/main.ts";
const CHOOSER_CONFIGS: [&str; 3] = [
    "tsconfig.build.json",
    "tsconfig.json",
    "packages/api/tsconfig.json",
];
const CHOOSER_MARK: &str = "áp";

thread_local! {
    static SEED_TIME: Cell<SystemTime> = const { Cell::new(SystemTime::UNIX_EPOCH) };
}

fn step_seed_time() -> SystemTime {
    let time = SEED_TIME.get();
    SEED_TIME.set(time + Duration::from_secs(120));
    time
}

/// Seed the file scene in the same app-support directory used by the running scene.
pub fn prepare_history_run_scene(
    kind: HistoryRunScene,
    root: &Path,
    support: &Path,
) -> Result<(), HistoryError> {
    let file = match kind {
        HistoryRunScene::File | HistoryRunScene::Selection | HistoryRunScene::Filter => {
            Path::new(FILE)
        }
        HistoryRunScene::Empty | HistoryRunScene::PutLabel => return Ok(()),
        HistoryRunScene::Folder => return seed_deleted_file(root, support),
        HistoryRunScene::RecentChanges | HistoryRunScene::RecentChangesFiltered => {
            return seed_recent_changes(root, support);
        }
        // These scenes add files, so they use a copy the driver owns.
        HistoryRunScene::RunTsNode
        | HistoryRunScene::RunTsTsx
        | HistoryRunScene::TsconfigChooser
        | HistoryRunScene::TsconfigChooserTelex => return Ok(()),
        HistoryRunScene::CompileTsProblems => return Ok(()),
        // These scenes rewrite package metadata, so they use a copy the driver owns.
        HistoryRunScene::InstallNotice | HistoryRunScene::InstallNoticeRightDock => return Ok(()),
    };
    let current = fs::read_to_string(root.join(file))?;
    let (prefix, suffix) = current.split_once(RETRY_LINE).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "History scene retry line is missing",
        )
    })?;

    SEED_TIME.set(SystemTime::now() - Duration::from_secs(10 * 60));
    let history =
        ProjectHistory::open_with_clock(support, root, Retention::default(), step_seed_time)?;
    for retries in 0..3 {
        let note = if kind == HistoryRunScene::Filter && retries == 1 {
            "\n// Kiểm tra tiếng Việt"
        } else {
            ""
        };
        let revision = format!("{prefix}const DEFAULT_RETRIES = {retries};{note}{suffix}");
        history.record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: file,
                bytes: revision.as_bytes(),
            }],
        )?;
    }
    Ok(())
}

fn seed_deleted_file(root: &Path, support: &Path) -> Result<(), HistoryError> {
    SEED_TIME.set(SystemTime::now() - Duration::from_secs(10 * 60));
    let history =
        ProjectHistory::open_with_clock(support, root, Retention::default(), step_seed_time)?;
    let path = Path::new(DELETED);
    history.record(
        EventKind::Save,
        None,
        &[Capture::Content {
            path,
            bytes: b"export interface LegacySession {\n  id: string;\n  retryCount: number;\n}\n",
        }],
    )?;
    history.record(EventKind::Delete, None, &[Capture::Deleted { path }])?;
    Ok(())
}

impl Foundation {
    pub fn arrange_history_run_scene(
        &mut self,
        kind: HistoryRunScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.canonical_file_operation_root.as_deref() != Some(root) {
            return;
        }
        if self.history_scene_tab(kind).is_none() {
            let scope = match kind {
                HistoryRunScene::File | HistoryRunScene::Empty | HistoryRunScene::Filter => {
                    Scope::File(FILE.into())
                }
                HistoryRunScene::Folder => Scope::Folder(FOLDER.into()),
                HistoryRunScene::Selection => Scope::Selection {
                    path: FILE.into(),
                    lines: RETRY_ROW..RETRY_ROW + 1,
                },
                HistoryRunScene::PutLabel => return self.arrange_put_label_scene(root, window, cx),
                HistoryRunScene::RecentChanges | HistoryRunScene::RecentChangesFiltered => {
                    return self.arrange_recent_changes_scene(kind, root, window, cx);
                }
                HistoryRunScene::RunTsNode | HistoryRunScene::RunTsTsx => {
                    return self.arrange_typescript_run_scene(kind, root, window, cx);
                }
                HistoryRunScene::CompileTsProblems => {
                    return self.arrange_compile_typescript_scene(root, window, cx);
                }
                HistoryRunScene::TsconfigChooser | HistoryRunScene::TsconfigChooserTelex => {
                    return self.arrange_tsconfig_chooser_scene(kind, root, window, cx);
                }
                HistoryRunScene::InstallNotice | HistoryRunScene::InstallNoticeRightDock => {
                    return self.arrange_install_notice_scene(kind, root, window, cx);
                }
            };
            if self.open_local_history_tab(scope, None, cx).is_some() {
                self.focus_editor(window, cx);
                self.hold_scene_caret(cx);
            }
        } else if kind == HistoryRunScene::Folder {
            self.select_history_scene_file(Path::new(DELETED), cx);
        } else if kind == HistoryRunScene::Filter
            && let Some(id) = self.documents.active
            && self.owned_popup() != Some(&Owned::HistoryFilter(id))
            && self
                .history_scene_tab(kind)
                .is_some_and(|tab| tab.status == Status::Ready)
        {
            self.open_history_filter(id, window, cx);
            self.replace_and_mark_text_in_range(None, LABEL_MARK, None, window, cx);
            self.hold_scene_caret(cx);
        }
    }

    /// What the scene driver waits for before it captures a History or Run scene.
    pub fn history_run_scene_settled(&self, kind: HistoryRunScene, cx: &App) -> bool {
        // A History tab shows revisions, not an editor buffer, so it never parses a syntax tree.
        let history_tab = self
            .documents
            .active()
            .is_some_and(|doc| doc.local_history().is_some());
        self.history_run_scene_ready(kind)
            && self.tree_scene_ready(cx)
            && (history_tab || self.active_syntax_ready())
    }

    pub fn history_run_scene_ready(&self, kind: HistoryRunScene) -> bool {
        let tab = self.history_scene_tab(kind);
        match kind {
            HistoryRunScene::File | HistoryRunScene::Selection => tab.is_some_and(|tab| {
                tab.status == Status::Ready
                    && tab.selected.is_some()
                    && tab.diff.content.as_ref().is_some_and(Result::is_ok)
            }),
            HistoryRunScene::Empty => tab.is_some_and(|tab| tab.status == Status::Empty),
            HistoryRunScene::Folder => tab.is_some_and(|tab| {
                self.documents
                    .active
                    .is_some_and(|id| self.can_restore_history(id))
                    && tab.diff.path.ends_with(DELETED)
                    && tab.diff.content.as_ref().is_some_and(Result::is_ok)
            }),
            HistoryRunScene::PutLabel => {
                self.owned_popup() == Some(&Owned::PutLabel)
                    && self
                        .input_composition()
                        .is_some_and(|mark| mark.text == LABEL_MARK)
            }
            HistoryRunScene::RecentChanges | HistoryRunScene::RecentChangesFiltered => {
                let Some(rows) = self.recent_changes_rows() else {
                    return false;
                };
                rows.len() == 5
                    && self.popup.as_ref().is_some_and(|popup| {
                        if kind == HistoryRunScene::RecentChangesFiltered {
                            self.input_composition()
                                .is_some_and(|mark| mark.text == LABEL_MARK)
                                && popup.state.filtered.len() == 1
                        } else {
                            popup.state.filtered.len() == rows.len()
                        }
                    })
            }
            HistoryRunScene::Filter => tab.is_some_and(|tab| {
                self.documents
                    .active
                    .is_some_and(|id| self.owned_popup() == Some(&Owned::HistoryFilter(id)))
                    && self
                        .input_composition()
                        .is_some_and(|mark| mark.text == LABEL_MARK)
                    && tab.rows.len() == 1
                    && tab.selected.is_some()
                    && tab.diff.content.as_ref().is_some_and(Result::is_ok)
            }),
            HistoryRunScene::RunTsNode | HistoryRunScene::RunTsTsx => {
                self.runs
                    .scene
                    .is_some_and(|(step, _)| step == Step::HistoryRun(kind))
                    && self.dock.showing(ToolWindowId::Run)
                    && self.runs.model.current().is_some_and(|run| {
                        run.state == State::Exited(ExitStatus::Code(0))
                            && self.runs.consoles.contains_key(&run.id)
                    })
                    && self.runs.header_timer.is_none()
            }
            HistoryRunScene::CompileTsProblems => {
                self.problems_window_showing()
                    && self.problems_window.model.tab == Tab::Project
                    && self.code_quality.project.problems.status == ProjectStatus::Done
                    && matches!(&self.code_quality.project.problems.source, Source::Compile(config) if config == Path::new("tsconfig.json"))
                    && !self.code_quality.project.problems.rows.is_empty()
            }
            HistoryRunScene::TsconfigChooser | HistoryRunScene::TsconfigChooserTelex => {
                let Some(Owned::Tsconfig(configs)) = self.owned_popup() else {
                    return false;
                };
                let state = &self.popup.as_ref().unwrap().state;
                if kind == HistoryRunScene::TsconfigChooserTelex {
                    self.input_composition()
                        .is_some_and(|mark| mark.text == CHOOSER_MARK)
                        && matches!(&*state.filtered, [row] if configs[row.index].ends_with("packages/api/tsconfig.json"))
                } else {
                    state.filtered.len() == CHOOSER_CONFIGS.len()
                }
            }
            HistoryRunScene::InstallNotice | HistoryRunScene::InstallNoticeRightDock => {
                self.install_notice_scene_ready(kind)
            }
        }
    }

    fn history_scene_tab(&self, kind: HistoryRunScene) -> Option<&HistoryTab> {
        let tab = self.documents.active()?.local_history()?;
        let expected = match (&tab.scope, kind) {
            (
                Scope::File(path),
                HistoryRunScene::File | HistoryRunScene::Empty | HistoryRunScene::Filter,
            ) => path == Path::new(FILE),
            (Scope::Folder(path), HistoryRunScene::Folder) => path == Path::new(FOLDER),
            (Scope::Selection { path, lines }, HistoryRunScene::Selection) => {
                path == Path::new(FILE) && *lines == (RETRY_ROW..RETRY_ROW + 1)
            }
            _ => false,
        };
        expected.then_some(tab)
    }

    fn arrange_put_label_scene(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if !self.documents_ready()
            || !self.active_syntax_ready()
            || self.history_recorder().is_none()
            || self.history_run_scene_ready(HistoryRunScene::PutLabel)
        {
            return;
        }
        self.open_put_label(window, cx);
        self.replace_and_mark_text_in_range(None, LABEL_MARK, None, window, cx);
        self.hold_scene_caret(cx);
    }
}

/// Copy `source` to the new directory `destination`, keeping symlinks, and
/// make the copy stale. `source` itself is only read.
pub fn prepare_install_notice_fixture(source: &Path, destination: &Path) -> io::Result<()> {
    copy_tree(source, destination)?;
    prepare_install_notice_scene(destination)
}

/// Whether `kind` adds files to its project, so the driver prepares it in a copy.
pub fn run_scene_adds_files(kind: HistoryRunScene) -> bool {
    matches!(
        kind,
        HistoryRunScene::RunTsNode
            | HistoryRunScene::RunTsTsx
            | HistoryRunScene::TsconfigChooser
            | HistoryRunScene::TsconfigChooserTelex
    )
}

/// Copy `source` to the new directory `destination`, keeping symlinks, and add
/// the files `kind` shows. `source` itself is only read.
pub fn prepare_run_scene_fixture(
    kind: HistoryRunScene,
    source: &Path,
    destination: &Path,
) -> io::Result<()> {
    copy_tree(source, destination)?;
    let root = destination;
    match kind {
        HistoryRunScene::RunTsNode | HistoryRunScene::RunTsTsx => {
            fs::create_dir_all(root.join("src"))?;
            let path = root.join(RUN_FILE);
            if !path.is_file() {
                fs::write(
                    path,
                    "const message: string = 'TypeScript sample ran';\nconsole.log(message);\n",
                )?;
            }
        }
        HistoryRunScene::TsconfigChooser | HistoryRunScene::TsconfigChooserTelex => {
            for config in CHOOSER_CONFIGS {
                let path = root.join(config);
                if !path.is_file() {
                    fs::create_dir_all(path.parent().unwrap())?;
                    fs::write(path, "{}\n")?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let (from, to) = (entry.path(), destination.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from)?, &to)?;
        } else if kind.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn prepare_install_notice_scene(root: &Path) -> io::Result<()> {
    let manifest = root.join("package.json");
    let mut package: serde_json::Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    package["scripts"]["check"] = "tsc --noEmit".into();
    fs::write(&manifest, serde_json::to_vec_pretty(&package)?)?;

    let marker = root.join("node_modules/.package-lock.json");
    fs::create_dir_all(marker.parent().unwrap())?;
    let marker = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(marker)?;
    marker.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1))?;

    // The copied lockfile can have the same timestamp as the rewritten manifest.
    let detected = tempest_run::detect(root, root);
    let newest_input = tempest_run::install::inputs(root, detected)
        .into_iter()
        .filter_map(|path| path.metadata().ok()?.modified().ok())
        .max()
        .unwrap_or_else(SystemTime::now);
    fs::File::options()
        .write(true)
        .open(manifest)?
        .set_modified(newest_input + tempest_run::install::SLACK)
}

impl Foundation {
    /// Open the driver's install fixture with trust pending. Returns whether it
    /// was already the project.
    pub fn open_install_notice_scene_root(
        &mut self,
        root: &Path,
        trust_directory: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.project_root.as_deref() == Some(root) {
            return true;
        }
        self.open_project(root.to_owned(), cx);
        window.set_window_title(&crate::project_switch::window_title(root));
        self.begin_folder_trust(trust_directory.to_owned(), cx);
        false
    }

    fn arrange_install_notice_scene(
        &mut self,
        kind: HistoryRunScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.project_errors = false;
        let file = root.join(FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&file))
        {
            self.open_document(file, cx);
            self.focus_editor(window, cx);
        }
        if self.dock.visible_on(Side::Bottom) {
            self.hide_dock_side(Side::Bottom, window, cx);
        }
        if kind == HistoryRunScene::InstallNoticeRightDock
            && !self.dock.showing(ToolWindowId::NpmScripts)
        {
            self.show_tool_window(ToolWindowId::NpmScripts, window, cx);
            self.focus_editor(window, cx);
        }
        self.hold_scene_caret(cx);
        if !cx.has_global::<Armed>() {
            cx.set_global(Armed);
        }
        self.sync_project_errors(cx);
    }

    fn install_notice_scene_ready(&self, kind: HistoryRunScene) -> bool {
        self.install_card_can_render()
            && matches!(
                self.install_notice(),
                Shown::Card {
                    line: "npm install",
                    ..
                }
            )
            && self.documents.active().is_some_and(|doc| {
                self.canonical_file_operation_root
                    .as_ref()
                    .is_some_and(|root| doc.matches_file_path(&root.join(FILE)))
            })
            && self.documents_ready()
            && self.active_syntax_ready()
            && !self.dock.visible_on(Side::Bottom)
            && match kind {
                HistoryRunScene::InstallNoticeRightDock => {
                    self.dock.showing(ToolWindowId::NpmScripts)
                        && !self.npm_scripts.model.rows.is_empty()
                }
                _ => !self.dock.visible_on(Side::Right),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        refactor_test_support::Workbench,
        state::{local_history::Row, scenes},
        tree::TreeScene,
    };
    use gpui::TestAppContext;

    fn fixture(kind: HistoryRunScene, cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let support = temp.path().join("support");
        fs::create_dir_all(root.join("src/session")).unwrap();
        fs::write(
            root.join(FILE),
            include_str!("../../../fixtures/ts-sample/src/session/store.ts"),
        )
        .unwrap();
        let requires_trust = matches!(
            kind,
            HistoryRunScene::InstallNotice | HistoryRunScene::InstallNoticeRightDock
        );
        if requires_trust {
            fs::write(
                root.join("package.json"),
                include_str!("../../../fixtures/ts-sample/package.json"),
            )
            .unwrap();
        }
        prepare_history_run_scene(kind, &root, &support).unwrap();
        let root = if requires_trust {
            let copy = temp.path().join("scene");
            prepare_install_notice_fixture(&root, &copy).unwrap();
            copy
        } else if run_scene_adds_files(kind) {
            let copy = temp.path().join("scene");
            prepare_run_scene_fixture(kind, &root, &copy).unwrap();
            copy
        } else {
            root
        };

        let mut work = Workbench::new(&root, cx);
        work.update(|view, _, cx| {
            view.begin_folder_trust(support, cx);
            view.arrange_tree(TreeScene::Main, cx);
        });
        work.settle();
        work.update(|view, _, cx| view.answer_folder_trust(requires_trust, cx));
        work.settle();
        work.read(|view, cx| {
            assert!(view.history_recorder().is_some());
            assert!(view.tree_scene_ready(cx));
            assert!(!view.history_run_scene_ready(kind));
        });
        let root = work.root.clone();
        work.update(|view, window, cx| {
            view.arrange_history_run_scene(kind, &root, window, cx);
            view.arrange_history_run_scene(kind, &root, window, cx);
            assert!(!view.history_run_scene_ready(kind));
        });
        work.settle();
        work.update(|view, window, cx| view.arrange_history_run_scene(kind, &root, window, cx));
        work.settle();
        (temp, work)
    }

    #[gpui::test]
    fn file_history_reaches_ready_with_a_selected_revision_and_diff(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::File;
        let (_temp, work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            let tab = view.documents.active().unwrap().local_history().unwrap();
            assert_eq!(tab.selected, Some(0));
            let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(diff.left.line(5), "const DEFAULT_RETRIES = 2;");
            assert_eq!(diff.right.line(5), "const DEFAULT_RETRIES = 3;");
        });
    }

    #[gpui::test]
    fn empty_file_history_reaches_ready_without_a_diff(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::Empty;
        let (_temp, mut work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            assert!(!view.documents_ready());
            let tab = view.documents.active().unwrap().local_history().unwrap();
            assert!(tab.rows.is_empty());
            assert!(tab.selected.is_none());
            assert!(tab.diff.content.is_none());
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("No history for this file yet").is_some());
    }

    #[test]
    fn both_file_history_scenes_arrange_the_shell_and_project_tree() {
        use scenes::Step;
        for (name, kind) in [
            ("history-file", HistoryRunScene::File),
            ("history-empty", HistoryRunScene::Empty),
            ("history-folder", HistoryRunScene::Folder),
            ("history-selection", HistoryRunScene::Selection),
            ("history-put-label", HistoryRunScene::PutLabel),
            ("recent-changes", HistoryRunScene::RecentChanges),
            (
                "recent-changes-filtered",
                HistoryRunScene::RecentChangesFiltered,
            ),
            ("history-filter", HistoryRunScene::Filter),
            ("run-ts-node", HistoryRunScene::RunTsNode),
            ("run-ts-tsx", HistoryRunScene::RunTsTsx),
            ("compile-ts-problems", HistoryRunScene::CompileTsProblems),
        ] {
            let scene = scenes::find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::HistoryRun(kind)]
            );
        }
    }

    #[gpui::test]
    fn stepped_saves_stay_distinct_after_the_app_opens_the_store(cx: &mut TestAppContext) {
        let (_temp, work) = fixture(HistoryRunScene::File, cx);
        work.read(|view, _| {
            let tab = view.documents.active().unwrap().local_history().unwrap();
            assert_eq!(tab.rows.len(), 3);
            let minutes: Vec<_> = tab
                .rows
                .iter()
                .map(|row| match row {
                    Row::Revision { revision } => revision.revision.saved_at_ms / 60_000,
                    other => panic!("expected a single revision, got {other:?}"),
                })
                .collect();
            assert!(minutes.windows(2).all(|pair| pair[0] > pair[1]));
        });
    }

    #[gpui::test]
    fn folder_history_reaches_ready_with_the_deleted_file_selected_and_restore_visible(
        cx: &mut TestAppContext,
    ) {
        let kind = HistoryRunScene::Folder;
        let (_temp, mut work) = fixture(kind, cx);
        assert!(work.read(|view, _| view.history_run_scene_ready(kind)));
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("history-disclosure-0").is_some());
        assert!(work.bounds("history-row-1").is_some());
        assert!(work.bounds("history-restore-file").is_some());
    }

    #[gpui::test]
    fn selection_history_reaches_ready_with_a_scoped_diff(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::Selection;
        let (_temp, work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            let tab = view.documents.active().unwrap().local_history().unwrap();
            assert_eq!(tab.rows.len(), 2);
            let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(diff.line_count(), 1);
            assert_eq!(diff.left.line(0), "const DEFAULT_RETRIES = 2;");
            assert_eq!(diff.right.line(0), "const DEFAULT_RETRIES = 3;");
        });
    }

    #[gpui::test]
    fn put_label_reaches_ready_with_marked_vietnamese_text(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::PutLabel;
        let (_temp, mut work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            assert!(view.active_syntax_ready());
            assert_eq!(view.input_composition().unwrap().text, "tiếng");
            assert!(
                view.line_input
                    .as_ref()
                    .unwrap()
                    .buffer
                    .serialize()
                    .is_empty()
            );
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("put-label-card").is_some());
        assert!(work.bounds("put-label-input").is_some());
        assert_eq!(
            crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
            ("tiếng".into(), false, false)
        );

        work.keys("escape");
        assert!(!work.read(|view, _| view.history_run_scene_ready(kind)));
    }

    #[gpui::test]
    fn recent_changes_reaches_ready_with_project_events(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::RecentChanges;
        let (_temp, mut work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            let rows = view.recent_changes_rows().unwrap();
            assert_eq!(rows.len(), 5);
            assert!(rows.windows(2).all(|pair| pair[0].at_ms > pair[1].at_ms));
        });
        assert!(work.bounds("recent-changes-panel").is_some());
        assert!(work.bounds("Before Checkout").is_some());
    }

    #[gpui::test]
    fn recent_changes_filtered_reaches_ready_with_marked_text(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::RecentChangesFiltered;
        let (_temp, mut work) = fixture(kind, cx);
        assert!(work.read(|view, _| view.history_run_scene_ready(kind)));
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("recent-changes-row-0").is_some());
        assert!(work.bounds("recent-changes-row-1").is_none());
        assert_eq!(
            crate::popup::QUERY_PAINT.with(|paint| paint.borrow().0.clone()),
            LABEL_MARK
        );
    }

    #[gpui::test]
    fn history_tab_scenes_settle_without_an_editor_syntax_tree(cx: &mut TestAppContext) {
        for kind in [
            HistoryRunScene::File,
            HistoryRunScene::Empty,
            HistoryRunScene::Selection,
            HistoryRunScene::Filter,
            HistoryRunScene::Folder,
        ] {
            let (_temp, work) = fixture(kind, cx);
            work.read(|view, cx| {
                let doc = view.documents.active().unwrap();
                assert!(doc.local_history().is_some(), "{kind:?}");
                assert!(doc.buffer.is_none(), "{kind:?}");
                assert!(view.history_run_scene_ready(kind), "{kind:?}");
                assert!(view.history_run_scene_settled(kind, cx), "{kind:?}");
            });
        }
    }

    #[gpui::test]
    fn history_filter_reaches_ready_with_marked_text_and_a_narrowed_list(cx: &mut TestAppContext) {
        let kind = HistoryRunScene::Filter;
        let (_temp, mut work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            let tab = view.documents.active().unwrap().local_history().unwrap();
            assert_eq!(tab.rows.len(), 1);
            assert_eq!(tab.selected, Some(0));
            assert!(tab.filter.is_empty());
            assert_eq!(view.input_composition().unwrap().text, LABEL_MARK);
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("history-row-0").is_some());
        assert!(work.bounds("history-row-1").is_none());
        assert_eq!(
            crate::popup::QUERY_PAINT.with(|paint| paint.borrow().0.clone()),
            LABEL_MARK
        );
    }

    #[gpui::test]
    fn typescript_run_scenes_show_the_explanation_without_starting_a_process(
        cx: &mut TestAppContext,
    ) {
        for (kind, runner) in [
            (HistoryRunScene::RunTsNode, "Node.js v24.1.0 runs this file"),
            (HistoryRunScene::RunTsTsx, "Using the project's tsx."),
        ] {
            let (temp, work) = fixture(kind, cx);
            assert!(temp.path().join("scene/src/main.ts").is_file());
            assert!(!temp.path().join("project/src/main.ts").exists());
            work.read(|view, _| {
                assert!(view.history_run_scene_ready(kind));
                let run = view.runs.model.current().unwrap();
                assert_eq!(run.label, "main.ts");
                let console = crate::run_tests::text(&view.runs.consoles[&run.id].grid);
                assert!(console.starts_with(runner), "{console}");
                assert!(console.contains("TypeScript sample ran"));
                assert!(view.runs.hooks.finished.is_empty());
                assert!(view.runs.path_probe.is_none());
                assert!(view.runs.header_timer.is_none());
            });
        }
    }

    #[gpui::test]
    fn compile_scene_reaches_ready_with_injected_rows_and_the_compile_header(
        cx: &mut gpui::TestAppContext,
    ) {
        let kind = HistoryRunScene::CompileTsProblems;
        let (_temp, mut work) = fixture(kind, cx);
        work.read(|view, _| {
            assert!(view.history_run_scene_ready(kind));
            assert_eq!(
                view.project_problems_header().as_deref(),
                Some("Compile: tsconfig.json")
            );
            assert_eq!(
                view.code_quality
                    .project
                    .problems
                    .rows
                    .values()
                    .flatten()
                    .count(),
                2
            );
            assert!(view.runs.model.entries().is_empty());
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(work.bounds("problems-project-source").is_some());
    }

    #[gpui::test]
    fn compile_scene_rows_point_at_the_code_the_editor_shows(cx: &mut gpui::TestAppContext) {
        let kind = HistoryRunScene::CompileTsProblems;
        let (_temp, mut work) = fixture(kind, cx);
        let mut rows: Vec<_> = work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(
                doc.buffer.as_ref().unwrap().serialize(),
                include_str!("../../../fixtures/ts-sample/src/session/store.ts")
            );
            view.code_quality
                .project
                .problems
                .rows
                .values()
                .flatten()
                .map(|row| (row.code.clone(), row.location.clone().unwrap()))
                .collect()
        });
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        let mut landed = Vec::new();
        for (code, location) in rows {
            work.update(|view, window, cx| view.activate_project_problem(location, window, cx));
            work.settle();
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                let text = doc.buffer.as_ref().unwrap().serialize();
                let head = doc.selections.selections[0].head;
                let line = text[head..].lines().next().unwrap().to_owned();
                landed.push((code, line));
            });
        }
        assert_eq!(
            landed,
            [
                (
                    "TS2322".to_owned(),
                    "retries: number = this.options.retries ?? \"3\";".to_owned()
                ),
                ("TS6133".to_owned(), "DEFAULT_RETRIES = 3;".to_owned()),
            ]
        );
    }

    #[gpui::test]
    fn tsconfig_chooser_scenes_reach_ready_with_three_configs_and_marked_text(
        cx: &mut TestAppContext,
    ) {
        for (name, kind, count) in [
            ("tsconfig-chooser", HistoryRunScene::TsconfigChooser, 3),
            (
                "tsconfig-chooser-telex",
                HistoryRunScene::TsconfigChooserTelex,
                1,
            ),
        ] {
            let scene = scenes::find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::HistoryRun(kind)]
            );
            let (_temp, mut work) = fixture(kind, cx);
            for file in CHOOSER_CONFIGS {
                assert!(work.root.join(file).is_file());
            }
            work.read(|view, cx| {
                assert!(view.history_run_scene_ready(kind));
                assert!(view.tree_scene_ready(cx));
                assert!(view.active_syntax_ready());
                assert_eq!(view.popup.as_ref().unwrap().state.filtered.len(), count);
                assert!(view.runs.model.entries().is_empty());
            });
            work.visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            assert!(work.bounds("tsconfig-row-0").is_some());
            if kind == HistoryRunScene::TsconfigChooserTelex {
                assert_eq!(
                    crate::popup::QUERY_PAINT.with(|paint| paint.borrow().0.clone()),
                    CHOOSER_MARK
                );
                assert!(work.bounds("tsconfig-row-1").is_none());
            } else {
                assert!(work.bounds("tsconfig-row-2").is_some());
            }
        }
    }

    #[gpui::test]
    fn install_notice_scenes_reach_ready_with_the_editor_and_the_expected_dock(
        cx: &mut TestAppContext,
    ) {
        use crate::{
            state::{dock::Side, theme::Appearance},
            theme_adapter::ThemeAdapter,
        };

        for (name, kind, right_dock) in [
            ("install-notice", HistoryRunScene::InstallNotice, false),
            (
                "install-notice-right-dock",
                HistoryRunScene::InstallNoticeRightDock,
                true,
            ),
        ] {
            let scene = scenes::find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::HistoryRun(kind)]
            );
            let (_temp, mut work) = fixture(kind, cx);
            let root = work.root.clone();
            assert_eq!(
                tempest_run::install::freshness(&root, tempest_run::detect(&root, &root)),
                tempest_run::install::Freshness::Stale(
                    tempest_run::install::Reason::ManifestChanged
                ),
            );
            work.read(|view, cx| {
                assert!(view.history_run_scene_ready(kind));
                assert!(view.tree_scene_ready(cx));
                assert!(view.active_syntax_ready());
                assert!(
                    view.documents
                        .active()
                        .unwrap()
                        .matches_file_path(&root.join(FILE))
                );
                assert!(!view.dock.visible_on(Side::Bottom));
                assert_eq!(
                    view.dock.active_on(Side::Right) == Some(ToolWindowId::NpmScripts),
                    right_dock
                );
                assert!(view.runs.model.entries().is_empty());
                assert!(view.runs.header_timer.is_none());
            });
            for appearance in [Appearance::Dark, Appearance::Light] {
                work.visual.update(|window, cx| {
                    cx.set_global(ThemeAdapter::new(appearance));
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                assert!(work.bounds("install-notice").is_some());
                assert!(work.bounds("install-notice-run").is_some());
                assert!(work.bounds("install-notice-dismiss").is_some());
                assert_eq!(work.bounds("npm-scripts-list").is_some(), right_dock);
            }
        }
    }
}

fn seed_recent_changes(root: &Path, support: &Path) -> Result<(), HistoryError> {
    SEED_TIME.set(SystemTime::now() - Duration::from_secs(12 * 60));
    let history =
        ProjectHistory::open_with_clock(support, root, Retention::default(), step_seed_time)?;
    let file = fs::read(root.join(FILE))?;
    let store = Capture::Content {
        path: Path::new(FILE),
        bytes: &file,
    };
    let path = Path::new("src/session/types.ts");
    history.record(EventKind::Revert, None, &[store])?;
    history.record(EventKind::External, None, &[Capture::ExternalPath { path }])?;
    history.record(EventKind::Vcs, Some("Before Checkout"), &[store])?;
    history.record(
        EventKind::Refactor,
        Some("Rename session options"),
        &[
            store,
            Capture::Content {
                path,
                bytes: b"export interface SessionOptions {}\n",
            },
        ],
    )?;
    history.record(EventKind::Label, Some("Kiểm tra tiếng Việt"), &[])?;
    Ok(())
}

impl Foundation {
    fn arrange_recent_changes_scene(
        &mut self,
        kind: HistoryRunScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.owned_popup(), Some(Owned::RecentChanges(_))) {
            return;
        }
        let path = root.join(FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }
        self.open_recent_changes(window, cx);
        if matches!(self.owned_popup(), Some(Owned::RecentChanges(_))) {
            if kind == HistoryRunScene::RecentChangesFiltered {
                self.replace_and_mark_text_in_range(None, LABEL_MARK, None, window, cx);
            }
            self.hold_scene_caret(cx);
        }
    }

    fn arrange_typescript_run_scene(
        &mut self,
        kind: HistoryRunScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.history_run_scene_ready(kind) {
            return;
        }
        let path = root.join(RUN_FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }
        let fallback = kind == HistoryRunScene::RunTsTsx;
        let choice = choose(&Probe {
            file: Path::new(RUN_FILE),
            node: NodeVersion::parse(if fallback { "v20.5.0" } else { "v24.1.0" }),
            tsx: fallback.then_some(Path::new("node_modules/.bin/tsx")),
            ts_node: None,
            esm_package: false,
        })
        .unwrap();
        let target = Target::Command {
            line: choice.line.clone(),
            cwd: root.into(),
        };
        let now = Instant::now();
        let id = self
            .runs
            .model
            .start(Identity::from(&target), "main.ts", target.clone(), now)
            .unwrap();
        self.runs.hooks.notes.insert(
            id,
            Note {
                line: choice.line,
                text: choice.note,
            },
        );
        let mut emulator = Emulator::new(24, 100, true);
        emulator.advance(Stream::Stdout, b"\x1b[?25l");
        self.runs.hooks.write_note(id, &target, &mut emulator);
        emulator.advance(Stream::Stdout, b"TypeScript sample ran\r\n");
        self.runs.consoles.insert(id, Console::new(emulator));
        self.runs
            .model
            .set_state(id, State::Exited(ExitStatus::Code(0)));
        self.runs.scene = Some((Step::HistoryRun(kind), now));
        self.show_tool_window(ToolWindowId::Run, window, cx);
    }
}

impl Foundation {
    fn arrange_compile_typescript_scene(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.project_errors = false;
        self.sync_project_errors(cx);
        let file = root.join(FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&file))
        {
            self.open_document(file, cx);
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }
        let rows = tempest_format::parse_tsc_output(
            root,
            concat!(
                "src/session/store.ts(6,7): error TS6133: 'DEFAULT_RETRIES' is declared but its value is never read.\n",
                "src/session/store.ts(22,11): error TS2322: Type 'number | \"3\"' is not assignable to type 'number'.\n",
                "  Type 'string' is not assignable to type 'number'.\n",
            ),
        );
        let problems = &mut self.code_quality.project.problems;
        problems.source = Source::Compile("tsconfig.json".into());
        problems.status = ProjectStatus::Done;
        problems.replace(rows);
        self.problems_window.model.tab = Tab::Project;
        self.show_tool_window(ToolWindowId::Problems, window, cx);
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn arrange_tsconfig_chooser_scene(
        &mut self,
        kind: HistoryRunScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = root.join(FILE);
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&file))
        {
            self.open_document(file, cx);
            return;
        }
        if !self.documents_ready()
            || !self.active_syntax_ready()
            || matches!(self.owned_popup(), Some(Owned::Tsconfig(_)))
        {
            return;
        }
        self.open_tsconfig_chooser(
            CHOOSER_CONFIGS.into_iter().map(Into::into).collect(),
            window,
            cx,
        );
        if kind == HistoryRunScene::TsconfigChooserTelex {
            self.replace_and_mark_text_in_range(None, CHOOSER_MARK, None, window, cx);
            self.sync_tsconfig_chooser();
        }
        self.hold_scene_caret(cx);
    }
}
