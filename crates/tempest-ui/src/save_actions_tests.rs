use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::TestAppContext;
use serde_json::{Value, json};
use tempest_lsp::{lifecycle::Encoding, sync::Range};
use tempest_process::Spec;
use tempest_text::{Buffer, EditCommand, EditKind};

use super::Pending;
use crate::{
    eslint::ESLINT_SERVER,
    refactor_test_support::Workbench,
    reformat_tests::{ready, select},
    state::{
        actions::ActionId,
        dialog::Choice,
        documents::DocumentId,
        lsp::tests::{Fixture, assert_process_groups_stopped, process_group_alive, runtime},
        save_actions::{Outcome, State, Step, StepReport, StopReason},
        settings::{self, Settings},
    },
};

const REMOVE: &str = "source.removeUnusedImports.ts";
const SORT: &str = "source.organizeImports";
const FORMAT: &str = "textDocument/formatting";
const CHANGE: &str = "textDocument/didChange";
const RAW: &str = "import { zed, unused, alpha } from './values.js';\nlet flag = zed == alpha;   ";
const REMOVED: &str = "import { zed, alpha } from './values.js';\n";
const SORTED: &str = "import { alpha, zed } from './values.js';\n";
const FIXED: &str = "let flag = zed === alpha;   ";
const CLEAN: &str = "import { alpha, zed } from './values.js';\nconst flag = zed === alpha;\n";
const TYPED: &str = "// mine";
const CONFIG: &str = "[*]\ntab_width=8\ntrim_trailing_whitespace=true\ninsert_final_newline=true\n";
const ALL: &[Step] = &[Step::OptimizeImports, Step::EslintFix, Step::Reformat];

struct SaveTest {
    work: Workbench,
    fixture: Fixture,
    path: PathBuf,
    id: DocumentId,
    saved_revision: u64,
    platform_shutdown: bool,
}

impl SaveTest {
    fn new(cx: &mut TestAppContext, trusted: bool, steps: &[Step]) -> Self {
        Self::with_timeout(cx, trusted, steps, Duration::from_secs(10))
    }

    fn with_timeout(
        cx: &mut TestAppContext,
        trusted: bool,
        steps: &[Step],
        request_timeout: Duration,
    ) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.request_timeout = request_timeout;
        let root = fixture.root.canonicalize().unwrap();
        let script = fs::read_to_string(&fixture.server)
            .unwrap()
            .replace("result=dict(capabilities={})", "result=dict(capabilities=dict(textDocumentSync=1, documentFormattingProvider=True, completionProvider={}, signatureHelpProvider={}, codeActionProvider=dict(codeActionKinds=['source.removeUnusedImports.ts', 'source.organizeImports.ts'])))")
            .replace("    if method == 'textDocument/didSave':", r#"
    if method == 'textDocument/completion':
        send(dict(id=message['id'], result=[dict(label='example')]))
    if method == 'textDocument/signatureHelp':
        send(dict(id=message['id'], result=dict(signatures=[dict(label='example(value)')])))
    if method in ('textDocument/codeAction', 'textDocument/formatting'):
        step = message['params']['context']['only'][0] if method == 'textDocument/codeAction' else 'format'
        if step not in ('source.removeUnusedImports.ts', 'source.organizeImports', 'format'):
            send(dict(id=message['id'], result=[]))
            continue
        deadline = launch_clock.monotonic() + 12
        while os.path.exists(log + '.' + step + '.hold') and launch_clock.monotonic() < deadline:
            launch_clock.sleep(.01)
        with open(log + '.' + step) as response:
            send(dict(id=message['id'], result=json.load(response)))
    if False and method == 'textDocument/didSave':"#);
        fs::write(&fixture.server, script).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"eslint":"1"}}"#,
        )
        .unwrap();
        symlink("/usr/bin/true", root.join("node_modules/.bin/eslint")).unwrap();
        fs::write(root.join("eslint.config.mjs"), "export default [];\n").unwrap();
        fs::write(root.join(".editorconfig"), CONFIG).unwrap();
        let support = fixture.temp.path().join("support");
        let mut work = Workbench::new(&root, cx);
        work.update(|view, _, cx| {
            view.settings = settings::load(
                &Settings::default(),
                Some(
                    &json!({
                        "problems.projectErrors": false,
                        "actionsOnSave.optimizeImports": steps.contains(&Step::OptimizeImports),
                        "actionsOnSave.eslintFix": steps.contains(&Step::EslintFix),
                        "actionsOnSave.reformat": steps.contains(&Step::Reformat),
                    })
                    .to_string(),
                ),
            )
            .unwrap();
            view.lsp_environment = fixture.environment.clone();
            let worker_root = root.clone();
            let worker_path = fixture.environment.path.clone();
            view.code_quality.eslint.command = Some(Box::new(move || Spec {
                program: "/usr/bin/python3".into(),
                args: vec![
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("src/eslint/fake-worker.py")
                        .into_os_string(),
                ],
                cwd: worker_root.clone(),
                env: vec![("PATH".into(), worker_path.clone())],
                env_remove: vec![],
            }));
            view.begin_folder_trust(support, cx);
        });
        work.until("folder trust prompt did not appear", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(trusted, cx));
        work.until("folder trust did not settle", |work| {
            work.read(|view, _| view.server_trust() == Some(trusted) && view.dialog.is_none())
        });
        let path = work.write("a.ts", RAW);
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        for (kind, new_text) in [(REMOVE, REMOVED), (SORT, SORTED)] {
            let range = json!({"start":{"line":0,"character":0},"end":{"line":1,"character":0}});
            let actions = json!([{"title":kind,"kind":kind,"edit":{"changes":{
                &uri: [{"range":range,"newText":new_text}]
            }}}]);
            fs::write(
                fixture.log.with_extension(format!("jsonl.{kind}")),
                actions.to_string(),
            )
            .unwrap();
        }
        let format = json!([{"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":3}},"newText":"const"}]);
        fs::write(
            fixture.log.with_extension("jsonl.format"),
            format.to_string(),
        )
        .unwrap();
        let id = work.open(&path);
        if trusted {
            ready(&mut work);
        }
        Self {
            work,
            fixture,
            path,
            id,
            saved_revision: 0,
            platform_shutdown: false,
        }
    }

    fn save(&mut self) {
        self.work.keys("cmd-s");
    }

    fn disk(&self) -> String {
        fs::read_to_string(&self.path).unwrap()
    }

    fn held(&self, step: &str) -> PathBuf {
        let path = if step == "fix" {
            self.work.root.join("hold-fix")
        } else {
            self.fixture
                .log
                .with_extension(format!("jsonl.{step}.hold"))
        };
        fs::write(&path, "").unwrap();
        path
    }

    fn wait_for_request(&mut self, step: &str) {
        let fixture = &self.fixture;
        self.work.until("the save step was not requested", |work| {
            if step == "fix" {
                !fixes(&work.root).is_empty()
            } else {
                fixture.messages().iter().any(|row| {
                    row["params"]["context"]["only"] == json!([step])
                        || step == "format" && row["method"] == FORMAT
                })
            }
        });
    }

    fn saved(&mut self, text: &str) {
        self.work
            .until("the save did not finish with the expected bytes", |work| {
                fs::read_to_string(&self.path).unwrap() == text
                    && work.read(|view, _| {
                        view.documents.successful_save_revision() > self.saved_revision
                            && view
                                .documents
                                .get(self.id)
                                .is_none_or(|doc| doc.file.is_some())
                            && !view.saving_with_actions(self.id)
                    })
            });
        self.saved_revision = self
            .work
            .read(|view, _| view.documents.successful_save_revision());
    }

    fn reports(&self, check: impl FnOnce(&[StepReport])) {
        self.work.read(|view, _| {
            let Some(State::Done { reports }) = view.save_actions.get(&self.id) else {
                panic!("missing completed save actions");
            };
            check(reports);
        });
    }

    fn type_at_end(&mut self) {
        let end = self.work.text(self.id).len();
        select(&mut self.work, end, end);
        self.work
            .update(|view, _, cx| view.edit(EditCommand::Insert(TYPED), EditKind::Typing, cx));
    }

    fn prettier(&mut self, script: Option<&str>) {
        self.work.write(
            "package.json",
            r#"{"devDependencies":{"eslint":"1","prettier":"1"}}"#,
        );
        if let Some(script) = script {
            let executable = self.work.write(
                "node_modules/.bin/prettier",
                format!("#!/bin/sh\n{script}\n"),
            );
            fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

impl Drop for SaveTest {
    fn drop(&mut self) {
        if self.platform_shutdown {
            return;
        }
        let (session, exits) = self.work.update(|view, _, _| {
            (
                view.take_language_server_for_shutdown(),
                view.code_quality.shutdown(),
            )
        });
        if let Some(session) = session {
            runtime().block_on(session.shutdown());
        }
        futures::executor::block_on(futures::future::join_all(exits));
    }
}

fn fixes(root: &Path) -> Vec<Value> {
    fs::read_to_string(root.join("eslint-requests"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["op"] == "fix")
        .collect()
}

fn filters(messages: &[Value]) -> Vec<&str> {
    messages
        .iter()
        .filter(|row| row["method"] == "textDocument/codeAction")
        .filter_map(|row| row["params"]["context"]["only"][0].as_str())
        .filter(|kind| matches!(*kind, REMOVE | SORT))
        .collect()
}

fn formatted(messages: &[Value]) -> impl Iterator<Item = &Value> {
    messages.iter().filter(|row| row["method"] == FORMAT)
}

fn server_text(messages: &[Value]) -> String {
    let mut text = String::new();
    for message in messages {
        if message["method"] == "textDocument/didOpen" {
            text = message["params"]["textDocument"]["text"]
                .as_str()
                .unwrap()
                .into();
        } else if message["method"] == CHANGE {
            for change in message["params"]["contentChanges"].as_array().unwrap() {
                let buffer = Buffer::new(&text);
                let range: Range = serde_json::from_value(change["range"].clone()).unwrap();
                let start = Encoding::Utf16.byte(&buffer, range.start);
                let end = Encoding::Utf16.byte(&buffer, range.end);
                text.replace_range(start..end, change["text"].as_str().unwrap());
            }
        }
    }
    text
}

fn legacy_text(typed: bool) -> String {
    if typed {
        format!("{RAW}{TYPED}\n")
    } else {
        format!("{}\n", RAW.trim_end())
    }
}

#[gpui::test]
fn with_every_step_off_cmd_s_saves_exactly_as_before(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[]);
    test.save();
    test.saved(&legacy_text(false));
    assert_eq!(test.work.text(test.id), legacy_text(false));
    test.work.read(|view, _| {
        assert!(view.save_actions.is_empty());
        assert!(!view.documents.get(test.id).unwrap().dirty);
    });
    assert!(filters(&test.fixture.messages()).is_empty());
    assert!(fixes(&test.work.root).is_empty());
    assert_eq!(formatted(&test.fixture.messages()).count(), 0);
    test.work.keys("cmd-z");
    assert_eq!(test.work.text(test.id), RAW);
}

#[gpui::test]
fn steps_run_in_the_documented_order(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.save();
    test.saved(CLEAN);
    let messages = test.fixture.messages();
    assert_eq!(filters(&messages), [REMOVE, SORT]);
    let sort = messages
        .iter()
        .position(|row| row["params"]["context"]["only"] == json!([SORT]))
        .unwrap();
    assert_eq!(
        server_text(&messages[..sort]),
        format!("{REMOVED}{}", RAW.split_once('\n').unwrap().1)
    );
    assert_eq!(
        fixes(&test.work.root)[0]["text"],
        format!("{SORTED}{}", RAW.split_once('\n').unwrap().1),
    );
    let format = messages
        .iter()
        .position(|row| row["method"] == FORMAT)
        .unwrap();
    assert!(sort < format);
    assert_eq!(server_text(&messages[..format]), format!("{SORTED}{FIXED}"));
    test.reports(|reports| {
        assert_eq!(
            reports.iter().map(|report| report.step).collect::<Vec<_>>(),
            [
                Step::OptimizeImports,
                Step::EslintFix,
                Step::Reformat,
                Step::Cleanup
            ]
        );
        assert!(
            reports
                .iter()
                .all(|report| report.outcome == Outcome::Applied)
        );
    });
}

#[gpui::test]
fn only_enabled_steps_run(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[]);
    for (step, expected) in [
        (
            Step::OptimizeImports,
            "import { alpha, zed } from './values.js';\nlet flag = zed == alpha;\n",
        ),
        (
            Step::EslintFix,
            "import { zed, unused, alpha } from './values.js';\nlet flag = zed === alpha;\n",
        ),
        (
            Step::Reformat,
            "import { zed, unused, alpha } from './values.js';\nconst flag = zed == alpha;\n",
        ),
    ] {
        test.work.update(|view, _, _| {
            view.settings.actions_on_save_optimize_imports = step == Step::OptimizeImports;
            view.settings.actions_on_save_eslint_fix = step == Step::EslintFix;
            view.settings.actions_on_save_reformat = step == Step::Reformat;
        });
        let messages = test.fixture.messages().len();
        let fixes_before = fixes(&test.work.root).len();
        test.save();
        test.saved(expected);
        let trace = test.fixture.messages();
        let new = &trace[messages..];
        assert_eq!(
            filters(new).len(),
            if step == Step::OptimizeImports { 2 } else { 0 }
        );
        assert_eq!(
            fixes(&test.work.root).len() - fixes_before,
            usize::from(step == Step::EslintFix)
        );
        assert_eq!(formatted(new).count(), usize::from(step == Step::Reformat));
        test.reports(|reports| {
            assert_eq!(
                reports.iter().map(|report| report.step).collect::<Vec<_>>(),
                [step, Step::Cleanup]
            );
        });
        test.work.keys("cmd-z");
        assert_eq!(test.work.text(test.id), RAW);
    }
}

#[gpui::test]
fn prettier_reformat_sees_the_text_the_eslint_step_produced(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.prettier(Some(
        "/bin/cat > prettier-input\n/usr/bin/sed 's/let flag/const flag/' prettier-input",
    ));
    test.save();
    test.saved(CLEAN);
    assert_eq!(
        fs::read_to_string(test.work.root.join("prettier-input")).unwrap(),
        format!("{SORTED}{FIXED}"),
    );
    assert_eq!(formatted(&test.fixture.messages()).count(), 0);
}

#[gpui::test]
fn the_reformat_step_sees_the_text_the_eslint_step_produced(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix, Step::Reformat]);
    test.save();
    test.saved("import { zed, unused, alpha } from './values.js';\nconst flag = zed === alpha;\n");
    let messages = test.fixture.messages();
    let format = messages
        .iter()
        .position(|row| row["method"] == FORMAT)
        .unwrap();
    let imports = RAW.split_once('\n').unwrap().0;
    assert_eq!(
        server_text(&messages[..format]),
        format!("{imports}\n{FIXED}")
    );
}

fn concurrent_typing(
    cx: &mut TestAppContext,
    step: &str,
    safe_text: &str,
    report: Step,
    earlier: usize,
) {
    let mut test = SaveTest::new(cx, true, ALL);
    let hold = test.held(step);
    test.save();
    test.wait_for_request(step);
    test.type_at_end();
    fs::remove_file(hold).unwrap();
    test.saved(safe_text);
    assert_eq!(test.work.text(test.id), format!("{safe_text}{TYPED}"));
    test.work
        .read(|view, _| assert!(view.documents.get(test.id).unwrap().dirty));
    test.reports(|reports| {
        assert_eq!(reports.len(), earlier + 1);
        assert_eq!(reports[earlier].step, report);
        assert_eq!(
            reports[earlier].outcome,
            Outcome::Stopped(StopReason::FileChanged)
        );
    });
}

#[gpui::test]
fn typing_during_optimize_imports_discards_the_result_and_keeps_the_typed_text(
    cx: &mut TestAppContext,
) {
    concurrent_typing(cx, REMOVE, RAW, Step::OptimizeImports, 0);
}

#[gpui::test]
fn after_a_concurrent_edit_the_file_holds_the_last_applied_import_pass_and_stays_dirty(
    cx: &mut TestAppContext,
) {
    let safe = format!("{REMOVED}{}", RAW.split_once('\n').unwrap().1);
    concurrent_typing(cx, SORT, &safe, Step::OptimizeImports, 0);
}

#[gpui::test]
fn typing_during_eslint_fix_discards_the_result_and_keeps_the_typed_text(cx: &mut TestAppContext) {
    let safe = format!("{SORTED}{}", RAW.split_once('\n').unwrap().1);
    concurrent_typing(cx, "fix", &safe, Step::EslintFix, 1);
}

#[gpui::test]
fn typing_during_reformat_discards_the_result_and_keeps_the_typed_text(cx: &mut TestAppContext) {
    concurrent_typing(cx, "format", &format!("{SORTED}{FIXED}"), Step::Reformat, 2);
}

#[gpui::test]
fn typing_during_cleanup_discards_the_result_and_keeps_the_typed_text(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let id = test.id;
    select(&mut test.work, RAW.len(), RAW.len());
    test.work.update(|view, _, cx| {
        assert!(view.start_save_actions(id, cx));
        // Control when the real cleanup reply is delivered relative to the user edit.
        let Some(Pending::Edit(cleanup)) = view.begin_save_step(id, Step::Cleanup, cx) else {
            panic!("cleanup should compute an edit");
        };
        view.edit(EditCommand::Insert(TYPED), EditKind::Typing, cx);
        let driver = cx.spawn(async move |this, cx| {
            let edit = cleanup.await;
            this.update(cx, |view, cx| {
                if view.complete_save_step(id, edit.map(Some), cx) {
                    view.finish_save_actions(id, None, cx);
                }
            })
            .unwrap();
        });
        let Some(State::Running { run, .. }) = view.save_actions.get_mut(&id) else {
            panic!("cleanup should be running");
        };
        run._task = driver;
    });
    test.saved(RAW);
    assert_eq!(test.work.text(id), format!("{RAW}{TYPED}"));
    test.reports(|reports| {
        assert_eq!(reports[0].step, Step::Cleanup);
        assert_eq!(
            reports[0].outcome,
            Outcome::Stopped(StopReason::FileChanged)
        );
    });
}

#[gpui::test]
fn a_telex_mark_started_during_a_step_stops_the_pipeline_and_keeps_the_mark(
    cx: &mut TestAppContext,
) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    test.work.mark("tiếng");
    let generation = test.work.read(|view, _| view.input.composition_generation);
    fs::remove_file(hold).unwrap();
    test.saved(RAW);
    test.reports(|reports| {
        assert_eq!(reports.len(), 1);
        assert_eq!(
            reports[0].outcome,
            Outcome::Stopped(StopReason::FileChanged)
        );
    });
    test.work.read(|view, _| {
        assert_eq!(view.input.composition_generation, generation);
        assert_eq!(view.composition().unwrap().text, "tiếng");
    });
}

#[gpui::test]
fn cmd_s_during_a_composition_commits_it_before_the_pipeline_starts(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    test.work.mark("tiếng");
    test.save();
    let saved = format!("tiếng{}\n", RAW.replace(" == ", " === ").trim_end());
    test.saved(&saved);
    assert_eq!(fixes(&test.work.root)[0]["text"], format!("tiếng{RAW}"));
    assert!(test.work.read(|view, _| view.composition().is_none()));
}

#[gpui::test]
fn one_undo_restores_the_text_from_before_cmd_s(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.save();
    test.saved(CLEAN);
    test.work.keys("cmd-z");
    assert_eq!(test.work.text(test.id), RAW);
    test.work.keys("cmd-shift-z");
    assert_eq!(test.work.text(test.id), CLEAN);
}

#[gpui::test]
fn the_first_step_never_joins_the_typing_group_before_cmd_s(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.type_at_end();
    let before = test.work.text(test.id);
    test.save();
    test.saved(&format!("{}   {TYPED}\n", CLEAN.trim_end()));
    test.work.keys("cmd-z");
    assert_eq!(test.work.text(test.id), before);
    test.work.keys("cmd-z");
    assert_eq!(test.work.text(test.id), RAW);
}

#[gpui::test]
fn a_failing_step_is_reported_and_later_steps_still_run_and_save(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.work.write("invalid-config", "");
    test.save();
    test.saved(&format!("{SORTED}const flag = zed == alpha;\n"));
    test.reports(|reports| {
        assert_eq!(
            reports[1].outcome,
            Outcome::Failed("Invalid ESLint config".into())
        );
        assert_eq!(reports[2].outcome, Outcome::Applied);
    });
}

#[gpui::test]
fn a_timed_out_lsp_step_counts_as_failed_and_the_file_still_saves(cx: &mut TestAppContext) {
    let mut test = SaveTest::with_timeout(cx, true, &[Step::Reformat], Duration::from_secs(2));
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    test.saved(&legacy_text(false));
    fs::remove_file(hold).unwrap();
    test.reports(|reports| {
        assert!(
            matches!(&reports[0].outcome, Outcome::Failed(reason) if reason.contains("timed out")),
            "{reports:?}"
        );
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
}

#[gpui::test]
fn both_import_passes_share_the_save_step_timeout(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::OptimizeImports]);
    let removal = test.held(REMOVE);
    let sort = test.held(SORT);
    test.save();
    test.wait_for_request(REMOVE);
    let half = test.fixture.environment.request_timeout / 2;
    cx.executor().advance_clock(half);
    fs::remove_file(removal).unwrap();
    test.wait_for_request(SORT);
    cx.executor().advance_clock(half);
    let body = RAW.split_once('\n').unwrap().1.trim_end();
    test.saved(&format!("{REMOVED}{body}\n"));
    fs::remove_file(sort).unwrap();
    test.reports(|reports| {
        assert_eq!(
            reports[0].outcome,
            Outcome::Failed("Optimize Imports timed out".into())
        );
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
}

#[gpui::test]
fn a_timed_out_eslint_step_counts_as_failed_and_the_file_still_saves(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let hold = test.held("fix");
    test.save();
    test.wait_for_request("fix");
    cx.executor().advance_clock(Duration::from_secs(10));
    test.saved(&legacy_text(false));
    fs::remove_file(hold).unwrap();
    test.reports(|reports| {
        assert!(
            matches!(&reports[0].outcome, Outcome::Failed(reason) if reason.contains("timed out")),
            "{reports:?}"
        );
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
}

#[gpui::test]
fn a_missing_prettier_bin_is_skipped_and_the_file_still_saves(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    test.prettier(None);
    test.save();
    test.saved(&legacy_text(false));
    test.reports(|reports| {
        assert!(
            matches!(&reports[0].outcome, Outcome::Skipped(reason) if reason.contains("prettier")),
            "{reports:?}"
        );
    });
    assert_eq!(formatted(&test.fixture.messages()).count(), 0);
}

#[gpui::test]
fn an_untrusted_folder_skips_prettier_and_eslint_steps_and_still_saves(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, false, &[Step::EslintFix, Step::Reformat]);
    test.prettier(Some(": > prettier-ran"));
    test.save();
    test.saved(&legacy_text(false));
    test.reports(|reports| {
        for report in &reports[..2] {
            assert!(matches!(&report.outcome, Outcome::Skipped(reason) if reason.contains("not trusted")), "{reports:?}");
        }
    });
    assert!(!test.work.root.join("prettier-ran").exists());
    assert!(!test.work.root.join("eslint-pids").exists());
}

#[gpui::test]
fn a_prettier_failure_is_reported_failed_and_the_file_still_saves(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    test.prettier(Some("printf 'Syntax failure\\n' >&2\nexit 2"));
    test.save();
    test.saved(&legacy_text(false));
    assert_eq!(test.work.text(test.id), legacy_text(false));
    test.reports(|reports| {
        assert!(matches!(&reports[0].outcome, Outcome::Failed(reason) if reason.contains("Syntax failure")), "{reports:?}");
    });
    assert_eq!(formatted(&test.fixture.messages()).count(), 0);
}

#[gpui::test]
fn cancel_skips_the_remaining_steps_and_saves_what_is_applied(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.prettier(Some(
        "/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > prettier-pids\nwait",
    ));
    test.save();
    let pids = prettier_pids(&mut test);
    let id = test.id;
    test.work
        .update(|view, _, cx| view.cancel_save_actions(id, cx));
    test.saved(&format!("{SORTED}{}\n", FIXED.trim_end()));
    test.reports(|reports| {
        assert_eq!(reports.len(), 4);
        assert_eq!(reports[2].outcome, Outcome::Stopped(StopReason::Cancelled));
        assert_eq!(reports[3].step, Step::Cleanup);
        assert_eq!(reports[3].outcome, Outcome::Applied);
    });
    assert_process_groups_stopped(&[pids[0]]);
}

#[gpui::test]
fn a_fix_after_cancelling_a_save_reaches_eslint_while_the_first_is_held(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let gate = test.work.write("hold-fix-a.ts", "");
    test.save();
    test.wait_for_request("fix");
    test.work
        .update(|view, _, cx| view.cancel_save_actions(test.id, cx));
    let path = test.work.write("b.ts", "const equal = a == b;\n");
    let id = test.work.open(&path);
    test.work.update(|view, _, cx| {
        view.edit(EditCommand::Insert("// dirty\n"), EditKind::Isolated, cx);
    });
    test.save();
    test.work
        .until("the cancelled fix still occupies the worker", |work| {
            fixes(&work.root)
                .iter()
                .any(|row| row["file"] == path.to_str().unwrap())
        });
    assert!(gate.is_file());
    test.work
        .until("the second fix did not save its result", |work| {
            work.text(id).contains("a === b")
                && fs::read_to_string(&path).unwrap().contains("a === b")
        });
}

#[gpui::test]
fn cancelling_a_save_reenables_a_held_manual_eslint_fix(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let enabled = |work: &Workbench| {
        work.read(|view, _| {
            ActionId::FixAllEslintProblems
                .spec()
                .enabled(&view.action_context(), true)
        })
    };
    cx.executor().advance_clock(Duration::from_secs(1));
    test.work
        .until("manual fix did not become available", enabled);
    let gate = test.work.write("hold-fix-a.ts", "");
    test.work.update(|view, _, cx| view.fix_all_eslint(cx));
    test.wait_for_request("fix");

    let path = test.work.write("b.ts", "const unused = a == b;\n");
    let id = test.work.open(&path);
    test.work.update(|view, _, cx| {
        view.edit(EditCommand::Insert("// dirty\n"), EditKind::Isolated, cx);
    });
    test.save();
    test.work
        .until("the second file did not enter ESLint fix on save", |work| {
            work.read(|view, _| {
                matches!(
                    view.save_actions.get(&id),
                    Some(State::Running {
                        step: Step::EslintFix,
                        ..
                    })
                )
            })
        });
    test.work
        .update(|view, _, cx| view.cancel_save_actions(id, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    test.work.until(
        "the restarted worker did not configure the active file",
        |work| {
            work.read(|view, _| {
                view.documents
                    .get(id)
                    .unwrap()
                    .diagnostics
                    .entries
                    .iter()
                    .any(|entry| entry.server == ESLINT_SERVER)
            })
        },
    );
    fs::remove_file(gate).unwrap();
    assert!(
        enabled(&test.work),
        "manual Fix All stays disabled after ESLint restarts"
    );
    test.work.update(|view, _, cx| view.fix_all_eslint(cx));
    test.work
        .until("the manual fix did not reach ESLint", |work| {
            fixes(&work.root)
                .iter()
                .any(|row| row["file"] == path.to_str().unwrap())
                && work.text(id).contains("a === b")
        });
}

#[gpui::test]
fn eslint_lint_and_fixes_preserve_the_documents_real_line_endings(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let source = "const equal = a == b;\r\nconst keep = 2;\r\n";
    let path = test.work.write("crlf.ts", source);
    let id = test.work.open(&path);
    let request_text = |operation: &str| {
        fs::read_to_string(test.path.parent().unwrap().join("eslint-requests"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|row| row["op"] == operation && row["file"] == path.to_str().unwrap())
            .map(|row| row["text"].as_str().unwrap().to_owned())
    };
    cx.executor().advance_clock(Duration::from_secs(1));
    test.work
        .until("ESLint did not lint the CRLF document", |_| {
            request_text("lint").is_some()
        });
    test.work.update(|view, _, cx| {
        view.edit(EditCommand::Insert("// dirty\n"), EditKind::Isolated, cx);
    });
    test.work.until("the CRLF document was not edited", |work| {
        work.text(id).contains("// dirty")
    });
    let edited = test.work.text(id);
    test.work.keys("cmd-s");
    test.work
        .until("ESLint did not fix the CRLF document", |_| {
            request_text("fix").is_some()
        });
    assert_eq!(request_text("lint").unwrap(), source);
    assert_eq!(request_text("fix").unwrap(), edited);
    test.work.until("the CRLF fix was not applied", |work| {
        work.text(id) == edited.replace(" == ", " === ")
    });
}

#[gpui::test]
fn a_second_cmd_s_while_running_is_ignored(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    test.save();
    assert_eq!(test.disk(), RAW);
    assert_eq!(formatted(&test.fixture.messages()).count(), 1);
    fs::remove_file(hold).unwrap();
    test.saved("import { zed, unused, alpha } from './values.js';\nconst flag = zed == alpha;\n");
    assert_eq!(formatted(&test.fixture.messages()).count(), 1);
}

#[gpui::test]
fn cancelling_during_import_removal_prevents_both_passes_from_applying(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    let hold = test.held(REMOVE);
    test.save();
    test.wait_for_request(REMOVE);
    let id = test.id;
    test.work
        .update(|view, _, cx| view.cancel_save_actions(id, cx));
    fs::remove_file(hold).unwrap();
    test.saved(&legacy_text(false));
    test.work
        .until("the language server did not observe the save", |_| {
            test.fixture
                .messages()
                .iter()
                .any(|row| row["method"] == "textDocument/didSave")
        });
    assert_eq!(test.work.text(id), legacy_text(false));
    assert_eq!(filters(&test.fixture.messages()), [REMOVE]);
    test.reports(|reports| assert_eq!(reports[0].outcome, Outcome::Stopped(StopReason::Cancelled)));
}

#[gpui::test]
fn closing_a_dirty_tab_during_import_removal_drops_the_pipeline(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.type_at_end();
    let hold = test.held(REMOVE);
    test.save();
    test.wait_for_request(REMOVE);
    test.work.keys("cmd-w");
    assert!(test.work.read(|view, _| view.dialog.is_some()));
    fs::remove_file(hold).unwrap();
    test.work
        .until("the close prompt left actions on save running", |work| {
            work.read(|view, _| !view.saving_with_actions(test.id))
        });
    assert_eq!(test.work.text(test.id), format!("{RAW}{TYPED}"));
    assert_eq!(test.disk(), RAW);
    test.work
        .update(|view, _, cx| view.respond_dialog(Choice::Save, cx));
    test.saved(&legacy_text(true));
    assert!(
        test.work
            .read(|view, _| view.documents.get(test.id).is_none())
    );
    assert_eq!(filters(&test.fixture.messages()), [REMOVE]);
}

#[gpui::test]
fn save_all_and_close_saves_skip_the_pipeline(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.type_at_end();
    test.work.update(|view, _, cx| view.save_all(cx));
    test.saved(&legacy_text(true));
    test.work.keys("cmd-z cmd-z cmd-w");
    test.work
        .update(|view, _, cx| view.respond_dialog(Choice::Save, cx));
    test.saved(&legacy_text(false));
    test.work.read(|view, _| {
        assert!(view.documents.get(test.id).is_none());
        assert!(view.save_actions.is_empty());
    });
    assert!(filters(&test.fixture.messages()).is_empty());
    assert!(fixes(&test.work.root).is_empty());
}

#[gpui::test]
fn quit_saves_skip_the_pipeline(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.type_at_end();
    test.work.keys("cmd-q");
    assert!(test.work.read(|view, _| view.quit_dialog_visible()));
    test.work
        .update(|view, _, cx| view.respond_dialog(Choice::SaveAll, cx));
    test.saved(&legacy_text(true));
    assert!(
        test.work
            .read(|view, _| view.quit_started && view.save_actions.is_empty())
    );
    assert!(filters(&test.fixture.messages()).is_empty());
    assert!(fixes(&test.work.root).is_empty());
}

#[gpui::test]
fn the_cleanup_runs_last_and_once(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let hold = test.held("format");
    let original_version = test
        .work
        .read(|view, _| view.documents.get(test.id).unwrap().version);
    test.save();
    test.wait_for_request("format");
    assert_eq!(test.work.text(test.id), RAW);
    let messages = test.fixture.messages();
    let options = &formatted(&messages).next().unwrap()["params"]["options"];
    assert_eq!(options["tabSize"], 8);
    for key in [
        "trimTrailingWhitespace",
        "trimFinalNewlines",
        "insertFinalNewline",
    ] {
        assert_eq!(options[key], false);
    }
    fs::remove_file(hold).unwrap();
    test.saved("import { zed, unused, alpha } from './values.js';\nconst flag = zed == alpha;\n");
    test.reports(|reports| {
        assert_eq!(reports[0].outcome, Outcome::Applied);
        assert_eq!(reports[1].step, Step::Cleanup);
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
    assert_eq!(
        test.work
            .read(|view, _| view.documents.get(test.id).unwrap().version),
        original_version + 2
    );
}

fn prettier_pids(test: &mut SaveTest) -> Vec<i32> {
    let path = test.work.root.join("prettier-pids");
    test.work.until("Prettier did not start", |_| {
        fs::read_to_string(&path).is_ok_and(|pids| pids.ends_with('\n'))
    });
    let pids: Vec<i32> = fs::read_to_string(path)
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    assert!(process_group_alive(pids[0]));
    assert_eq!(unsafe { libc::getpgid(pids[1]) }, pids[0]);
    pids
}

#[gpui::test]
fn quitting_during_prettier_kills_its_process_group_and_applies_nothing_more(
    cx: &mut TestAppContext,
) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    test.prettier(Some("/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > prettier-pids\nwait\nprintf 'late edit\\n'"));
    test.save();
    let pids = prettier_pids(&mut test);
    test.work.keys("cmd-q");
    assert!(
        test.work
            .read(|view, _| view.quit_started && !view.child_exits.is_empty())
    );
    test.platform_shutdown = true;
    cx.quit();
    assert_process_groups_stopped(&[pids[0]]);
    assert_eq!(test.disk(), RAW);
    assert_eq!(test.work.text(test.id), RAW);
}

#[gpui::test]
fn quitting_during_eslint_fix_reaps_the_worker_and_applies_nothing_more(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let hold = test.held("fix");
    test.save();
    test.wait_for_request("fix");
    let pid = test.work.read(|view, _| view.eslint_worker_pid()).unwrap() as i32;
    assert!(process_group_alive(pid));
    test.work.keys("cmd-q");
    assert!(
        test.work
            .read(|view, _| view.quit_started && !view.child_exits.is_empty())
    );
    test.platform_shutdown = true;
    cx.quit();
    assert_process_groups_stopped(&[pid]);
    fs::remove_file(hold).unwrap();
    assert_eq!(test.disk(), RAW);
    assert_eq!(test.work.text(test.id), RAW);
}

fn after_imports() -> String {
    format!("{SORTED}{}", RAW.split_once('\n').unwrap().1)
}

#[gpui::test]
fn two_quick_cmd_s_presses_run_every_step_once(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.work.keys("cmd-s cmd-s");
    test.saved(CLEAN);
    let messages = test.fixture.messages();
    assert_eq!(filters(&messages), [REMOVE, SORT]);
    assert_eq!(fixes(&test.work.root).len(), 1);
    assert_eq!(formatted(&messages).count(), 1);
    test.reports(|reports| assert_eq!(reports.len(), 4));
    test.work.keys("cmd-z");
    assert_eq!(test.work.text(test.id), RAW);
}

fn telex_during(
    cx: &mut TestAppContext,
    step: &str,
    safe_text: &str,
    stopped: Step,
    earlier: usize,
) {
    let mut test = SaveTest::new(cx, true, ALL);
    let hold = test.held(step);
    test.save();
    test.wait_for_request(step);
    test.work.mark("tiếng");
    fs::remove_file(hold).unwrap();
    test.saved(safe_text);
    test.reports(|reports| {
        assert_eq!(reports.len(), earlier + 1);
        assert_eq!(reports[earlier].step, stopped);
        assert_eq!(
            reports[earlier].outcome,
            Outcome::Stopped(StopReason::FileChanged)
        );
    });
    test.work
        .read(|view, _| assert_eq!(view.composition().unwrap().text, "tiếng"));
    assert_eq!(
        formatted(&test.fixture.messages()).count(),
        usize::from(step == "format")
    );
}

#[gpui::test]
fn a_telex_mark_during_the_sort_pass_with_every_step_on_keeps_the_removal_and_the_mark(
    cx: &mut TestAppContext,
) {
    let safe = format!("{REMOVED}{}", RAW.split_once('\n').unwrap().1);
    telex_during(cx, SORT, &safe, Step::OptimizeImports, 0);
}

#[gpui::test]
fn a_telex_mark_during_eslint_fix_with_every_step_on_stops_before_reformat(
    cx: &mut TestAppContext,
) {
    telex_during(cx, "fix", &after_imports(), Step::EslintFix, 1);
}

fn cancel_during(
    cx: &mut TestAppContext,
    step: &str,
    safe_text: &str,
    stopped: Step,
    earlier: usize,
) {
    let mut test = SaveTest::new(cx, true, ALL);
    let hold = test.held(step);
    test.save();
    test.wait_for_request(step);
    let id = test.id;
    test.work
        .update(|view, _, cx| view.cancel_save_actions(id, cx));
    let clean = format!("{}\n", safe_text.trim_end());
    test.saved(&clean);
    fs::remove_file(hold).unwrap();
    // A late reply from the cancelled step must not reach the buffer.
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    while std::time::Instant::now() < deadline {
        test.work.settle();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(test.work.text(id), clean);
    assert_eq!(test.disk(), clean);
    test.work
        .read(|view, _| assert!(!view.documents.get(id).unwrap().dirty));
    test.reports(|reports| {
        assert_eq!(reports.len(), earlier + 2);
        assert_eq!(reports[earlier].step, stopped);
        assert_eq!(
            reports[earlier].outcome,
            Outcome::Stopped(StopReason::Cancelled)
        );
        assert_eq!(reports[earlier + 1].step, Step::Cleanup);
        assert_eq!(reports[earlier + 1].outcome, Outcome::Applied);
    });
    let later = match stopped {
        Step::OptimizeImports => (0, 0),
        Step::EslintFix => (1, 0),
        _ => (1, 1),
    };
    assert_eq!(fixes(&test.work.root).len(), later.0);
    assert_eq!(formatted(&test.fixture.messages()).count(), later.1);
}

#[gpui::test]
fn cancelling_during_the_sort_pass_saves_the_removal_and_runs_nothing_more(
    cx: &mut TestAppContext,
) {
    let safe = format!("{REMOVED}{}", RAW.split_once('\n').unwrap().1);
    cancel_during(cx, SORT, &safe, Step::OptimizeImports, 0);
}

#[gpui::test]
fn cancelling_during_eslint_fix_saves_the_imports_result_and_skips_reformat(
    cx: &mut TestAppContext,
) {
    cancel_during(cx, "fix", &after_imports(), Step::EslintFix, 1);
}

#[gpui::test]
fn cancelling_during_a_tsserver_reformat_saves_the_fixed_text_and_drops_the_late_reply(
    cx: &mut TestAppContext,
) {
    cancel_during(cx, "format", &format!("{SORTED}{FIXED}"), Step::Reformat, 2);
}

#[gpui::test]
fn cancelling_during_cleanup_saves_the_snapshot_and_drops_the_late_cleanup(
    cx: &mut TestAppContext,
) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let id = test.id;
    test.work.update(|view, _, cx| {
        assert!(view.start_save_actions(id, cx));
        let Some(Pending::Edit(cleanup)) = view.begin_save_step(id, Step::Cleanup, cx) else {
            panic!("cleanup should compute an edit");
        };
        let Some(State::Running { run, .. }) = view.save_actions.get_mut(&id) else {
            panic!("cleanup should be running");
        };
        // Drive the cleanup by hand so its reply arrives after the cancel.
        run._task = gpui::Task::ready(());
        cx.spawn(async move |this, cx| {
            let edit = cleanup.await;
            this.update(cx, |view, cx| {
                if view.complete_save_step(id, edit.map(Some), cx) {
                    view.finish_save_actions(id, None, cx);
                }
            })
            .unwrap();
        })
        .detach();
        view.cancel_save_actions(id, cx);
    });
    test.work.until("the cancel did not finish saving", |work| {
        work.read(|view, _| view.documents.successful_save_revision() > 0)
    });
    test.work.settle();
    assert_eq!(test.disk(), legacy_text(false));
    assert_eq!(test.work.text(id), legacy_text(false));
    test.reports(|reports| {
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].step, Step::Cleanup);
        assert_eq!(reports[0].outcome, Outcome::Applied);
    });
}

#[gpui::test]
fn an_unsupported_language_skips_every_tool_step_and_still_gets_the_cleanup(
    cx: &mut TestAppContext,
) {
    let mut test = SaveTest::new(cx, true, ALL);
    test.prettier(Some(": > prettier-ran\n/bin/cat"));
    test.path = test.work.write("notes.md", "# Title   ");
    test.id = test.work.open(&test.path);
    let messages = test.fixture.messages().len();
    test.save();
    test.saved("# Title\n");
    test.reports(|reports| {
        assert_eq!(
            reports
                .iter()
                .map(|report| (report.step, &report.outcome))
                .collect::<Vec<_>>(),
            [
                (Step::OptimizeImports, &Outcome::Unchanged),
                (Step::EslintFix, &Outcome::Unchanged),
                (Step::Reformat, &Outcome::Unchanged),
                (Step::Cleanup, &Outcome::Applied),
            ]
        );
    });
    let sent = &test.fixture.messages()[messages..];
    assert!(filters(sent).is_empty());
    assert_eq!(formatted(sent).count(), 0);
    assert!(fixes(&test.work.root).is_empty());
    assert!(!test.work.root.join("prettier-ran").exists());
}

#[gpui::test]
fn with_the_server_down_optimize_imports_is_skipped_and_the_file_still_saves(
    cx: &mut TestAppContext,
) {
    let mut test = SaveTest::new(cx, true, &[Step::OptimizeImports]);
    let session = test
        .work
        .update(|view, _, _| view.take_language_server_for_shutdown())
        .unwrap();
    runtime().block_on(session.shutdown());
    test.save();
    test.saved(&legacy_text(false));
    test.reports(|reports| {
        assert!(
            matches!(&reports[0].outcome, Outcome::Skipped(reason) if reason.contains("cannot optimize imports")),
            "{reports:?}"
        );
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
}

#[path = "save_actions_status_tests.rs"]
mod save_actions_status;

#[gpui::test]
fn a_find_telex_mark_during_reformat_keeps_the_save_running(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");

    test.work.keys("cmd-f");
    test.work.mark("tiếng");
    test.work.read(|view, _| {
        let mark = view.input_composition().unwrap();
        assert_eq!(mark.identity, crate::state::input::InputIdentity::LineInput);
        assert_eq!(mark.text, "tiếng");
    });

    fs::remove_file(hold).unwrap();
    test.work.until("the save pipeline did not finish", |work| {
        work.read(|view, _| !view.saving_with_actions(test.id))
    });
    test.reports(|reports| {
        assert_eq!(reports[0].outcome, Outcome::Applied);
        assert_eq!(reports[1].step, Step::Cleanup);
        assert_eq!(reports[1].outcome, Outcome::Applied);
    });
    test.saved("import { zed, unused, alpha } from './values.js';\nconst flag = zed == alpha;\n");
    test.work
        .read(|view, _| assert_eq!(view.input_composition().unwrap().text, "tiếng"));
}

#[gpui::test]
fn a_close_prompt_reports_why_the_pending_save_stopped(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    test.type_at_end();
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");

    test.work.keys("cmd-w");
    assert!(test.work.read(|view, _| view.dialog.is_some()));
    test.work.keys("escape");
    test.work.until("the close prompt did not close", |work| {
        work.read(|view, _| view.dialog.is_none())
    });
    fs::remove_file(hold).unwrap();
    assert_eq!(test.disk(), RAW);
    assert_eq!(test.work.text(test.id), format!("{RAW}{TYPED}"));
    assert!(
        test.work
            .read(|view, _| view.documents.get(test.id).unwrap().dirty)
    );

    test.work
        .update(|view, _, cx| view.open_save_actions_report(cx));
    test.work.read(|view, _| {
        let report = view
            .dialog
            .as_ref()
            .expect("the stopped save should leave a report");
        assert!(
            report.body.contains("an unsaved changes dialog opened"),
            "{}",
            report.body
        );
    });
}
