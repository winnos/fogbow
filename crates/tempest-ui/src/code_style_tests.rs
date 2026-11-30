use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{EntityInputHandler, TestAppContext};
use tempest_text::SelectionSet;

use crate::{
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        code_style::{Formatter, Origin},
        documents::DocumentId,
        lsp::tests::Fixture,
        settings::Settings,
        status::file_status,
    },
};

const PRETTIER: &str = r#"
const fs = require('node:fs');
exports.resolveConfig = async file =>
  JSON.parse(fs.readFileSync(exports.resolveConfigFile(file), 'utf8'));
exports.resolveConfigFile = file => require('node:path').join(process.cwd(), '.prettierrc.json');
"#;

const ESLINT: &str = r#"
const fs = require('node:fs');
exports.ESLint = class {
  static version = '10.14.0';
  async calculateConfigForFile(file) {
    const indent = Number(fs.readFileSync('eslint.config.mjs', 'utf8'));
    return {rules: {indent: [2, indent]}};
  }
  async findConfigFile() { return require('node:path').resolve('eslint.config.mjs'); }
  async lintText() { return [{messages: []}]; }
};
"#;

const SLOW_PRETTIER: &str = r#"
const fs = require('node:fs');
const { basename, dirname } = require('node:path');
exports.resolveConfig = async file => {
  const dir = basename(dirname(file));
  if (!fs.existsSync(dir + '.started')) {
    fs.appendFileSync('start-order', dir + '\n');
    fs.writeFileSync(dir + '.started', String(process.pid));
  }
  while (!fs.existsSync(dir + '.release')) {
    await new Promise(resolve => setTimeout(resolve, 10));
  }
  return {tabWidth: Number(fs.readFileSync(dir + '.release', 'utf8')) || 4};
};
exports.resolveConfigFile = async () => null;
"#;

fn install_tool(root: &Path, name: &str, module: &str) {
    let module_dir = root.join("node_modules").join(name);
    fs::create_dir(&module_dir).unwrap();
    fs::write(module_dir.join("index.js"), module).unwrap();
    symlink("/usr/bin/true", root.join("node_modules/.bin").join(name)).unwrap();
}

fn project(
    cx: &mut TestAppContext,
    prettier: Option<&str>,
    eslint: bool,
    trusted: bool,
) -> (Fixture, Workbench) {
    cx.executor().allow_parking();
    let mut fixture = Fixture::new(false);
    let bin = fixture.root.join("node_modules/.bin");
    fs::remove_file(bin.join("node")).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    fixture.environment.path = path;
    fs::write(
        fixture.root.join("package.json"),
        r#"{"devDependencies":{"prettier":"3","eslint":"10"}}"#,
    )
    .unwrap();
    if let Some(module) = prettier {
        install_tool(&fixture.root, "prettier", module);
    }
    if eslint {
        install_tool(&fixture.root, "eslint", ESLINT);
    }
    let mut work = Workbench::new(&fixture.root, cx);
    work.update(|view, _, cx| {
        view.lsp_environment = fixture.environment.clone();
        view.apply_settings(
            Ok(Settings {
                tab_size: 2,
                prettier_enabled: prettier.is_some(),
                eslint_enabled: eslint,
                project_errors: false,
                ..Settings::default()
            }),
            cx,
        );
        view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
    });
    work.until("folder trust prompt", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(trusted, cx));
    work.until("folder trust answer", |work| {
        work.read(|view, _| view.server_trust() == Some(trusted))
    });
    (fixture, work)
}

fn indent(work: &Workbench, id: DocumentId) -> (usize, usize, bool) {
    work.read(|view, _| {
        let indent = view.documents.get(id).unwrap().indentation(&view.settings);
        (indent.size, indent.tab_width, indent.insert_spaces)
    })
}

fn wait_indent(work: &mut Workbench, id: DocumentId, expected: (usize, usize, bool)) {
    work.until("style did not reach the expected indentation", |work| {
        indent(work, id) == expected
    });
}

fn command(work: &mut Workbench, offset: usize, action: ActionId) {
    work.update(|view, window, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .selections = SelectionSet::caret(offset);
        view.editor_command(action, window, cx);
    });
    work.settle();
}

fn save_config(work: &mut Workbench, path: &Path, new_text: &str) {
    let id = work.open(path);
    work.keys("cmd-a");
    work.update(|view, window, cx| {
        view.replace_text_in_range(None, new_text, window, cx);
        view.save_document(id, cx);
    });
    work.until("configuration save", |_| {
        fs::read_to_string(path).unwrap() == new_text
    });
}

#[gpui::test]
fn prettier_tab_width_four_drives_enter_tab_reindent_and_complete_statement(
    cx: &mut TestAppContext,
) {
    let (_fixture, mut work) = project(cx, Some(PRETTIER), false, true);
    work.write(".prettierrc.json", r#"{"tabWidth":4}"#);
    let path = work.write("a.ts", "if (ok) {\nvalue()\n}\n");
    let id = work.open(&path);
    wait_indent(&mut work, id, (4, 2, true));
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(
            file_status(doc, &view.settings).unwrap().indentation,
            "4 spaces"
        );
        let options = crate::reformat::options(doc, &view.settings);
        assert_eq!(options.indent_size, Some(4));
        assert_eq!(options.tab_size, 2);
    });
    command(&mut work, 9, ActionId::InsertNewline);
    assert_eq!(work.text(id), "if (ok) {\n    \nvalue()\n}\n");
    work.keys("cmd-z");
    command(&mut work, 10, ActionId::Indent);
    assert_eq!(work.text(id), "if (ok) {\n    value()\n}\n");
    work.keys("cmd-z");
    command(&mut work, 10, ActionId::ReindentLines);
    work.until("reindent", |work| {
        work.text(id) == "if (ok) {\n    value()\n}\n"
    });
    let source = "if (x > 1";
    let other = work.write("complete.ts", source);
    let other_id = work.open(&other);
    wait_indent(&mut work, other_id, (4, 2, true));
    command(&mut work, source.len(), ActionId::CompleteStatement);
    work.until("complete statement", |work| {
        work.text(other_id) == "if (x > 1) {\n    \n}"
    });
}

#[gpui::test]
fn prettier_tabs_insert_one_tab_per_level_and_keep_the_rendered_width(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(PRETTIER), false, true);
    work.write(".prettierrc.json", r#"{"tabWidth":4,"useTabs":true}"#);
    let path = work.write("a.ts", "if (ok) {");
    let id = work.open(&path);
    work.until("Prettier style", |work| {
        work.read(|view, _| view.documents.get(id).unwrap().code_style.is_some())
    });
    assert_eq!(indent(&work, id), (2, 2, false));
    command(&mut work, 9, ActionId::InsertNewline);
    assert_eq!(work.text(id), "if (ok) {\n\t");
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(
            file_status(doc, &view.settings).unwrap().indentation,
            "Tab (2)"
        );
    });
}

#[gpui::test]
fn eslint_indent_four_drives_enter_without_prettier(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, true, true);
    work.write("eslint.config.mjs", "4");
    let path = work.write("a.ts", "if (ok) {");
    let id = work.open(&path);
    wait_indent(&mut work, id, (4, 2, true));
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(
            doc.code_style.as_ref().unwrap().formatter,
            Formatter::TypeScript
        );
        assert_eq!(
            crate::reformat::options(doc, &view.settings).indent_size,
            Some(4)
        );
    });
    command(&mut work, 9, ActionId::InsertNewline);
    assert_eq!(work.text(id), "if (ok) {\n    ");
}

#[gpui::test]
fn before_resolution_and_when_untrusted_indentation_is_todays(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, false);
    work.write(
        ".editorconfig",
        "[*]\nindent_style=tab\nindent_size=6\ntab_width=3\n",
    );
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    assert_eq!(indent(&work, id), (6, 3, false));
    work.until("untrusted style settles", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert_eq!(indent(&work, id), (6, 3, false));
    assert!(!work.root.join("start-order").exists());
}

#[gpui::test]
fn saving_editorconfig_reapplies_without_reopening(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, false, true);
    let config = work.write(".editorconfig", "[*]\nindent_size = 3\n");
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    wait_indent(&mut work, id, (3, 3, true));
    save_config(&mut work, &config, "[*]\nindent_size = 6\n");
    wait_indent(&mut work, id, (6, 6, true));
    work.open(&path);
    assert_eq!(work.read(|view, _| view.documents.active), Some(id));
    work.read(|view, _| {
        assert_eq!(
            view.code_style_for_page().indent_size.origin,
            Origin::EditorConfig {
                file: config,
                line: Some(2)
            }
        );
    });
}

#[gpui::test]
fn saving_a_prettier_or_eslint_config_reresolves_open_files(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(PRETTIER), true, true);
    let prettier = work.write(".prettierrc.json", r#"{"tabWidth":4}"#);
    let eslint = work.write("eslint.config.mjs", "6");
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    wait_indent(&mut work, id, (4, 2, true));
    save_config(&mut work, &prettier, r#"{"tabWidth":5}"#);
    wait_indent(&mut work, id, (5, 2, true));
    work.update(|view, _, cx| {
        let mut settings = view.settings.clone();
        settings.prettier_enabled = false;
        view.apply_settings(Ok(settings), cx);
    });
    wait_indent(&mut work, id, (6, 2, true));
    save_config(&mut work, &eslint, "8");
    wait_indent(&mut work, id, (8, 2, true));
}

#[gpui::test]
fn a_settings_change_reresolves(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, false, true);
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    work.until("first style", |work| {
        work.read(|view, _| view.documents.get(id).unwrap().code_style.is_some())
    });
    work.update(|view, _, cx| {
        let mut settings = view.settings.clone();
        settings.tab_size = 7;
        settings.code_style_quotes = crate::state::code_style::Quotes::Single;
        view.apply_settings(Ok(settings), cx);
    });
    wait_indent(&mut work, id, (7, 7, true));
    work.read(|view, _| {
        assert_eq!(
            view.code_style_for_page().quotes.value,
            crate::state::code_style::Quotes::Single
        );
    });
}

fn open_slow(work: &mut Workbench, folder: &str) -> (PathBuf, DocumentId) {
    fs::create_dir(work.root.join(folder)).unwrap();
    let path = work.write(&format!("{folder}/a.ts"), "");
    let id = work.open(&path);
    (path, id)
}

fn pid(work: &mut Workbench, folder: &str) -> libc::pid_t {
    let started = work.root.join(format!("{folder}.started"));
    work.until("style process did not start", |_| {
        fs::read_to_string(&started).is_ok_and(|text| text.parse::<u32>().is_ok())
    });
    fs::read_to_string(started).unwrap().parse().unwrap()
}

fn assert_reaped(pid: libc::pid_t) {
    assert_eq!(
        unsafe { libc::killpg(pid, 0) },
        -1,
        "style process group {pid}"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[gpui::test]
fn a_late_result_for_a_closed_document_or_an_old_project_is_dropped(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    let (path, id) = open_slow(&mut work, "closed");
    pid(&mut work, "closed");
    assert_eq!(indent(&work, id), (2, 2, true));
    work.update(|view, _, cx| view.close_document(id, cx));
    work.write("closed.release", "");
    work.until("closed result did not drain", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    work.write("closed.release", "5");
    let reopened = work.open(&path);
    assert_ne!(reopened, id);
    wait_indent(&mut work, reopened, (5, 2, true));

    let (_, other) = open_slow(&mut work, "old-root");
    pid(&mut work, "old-root");
    let new_root = tempfile::tempdir().unwrap();
    work.update(|view, _, cx| view.open_project(new_root.path().into(), cx));
    work.write("old-root.release", "");
    work.until("old project style did not drain", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert_eq!(indent(&work, other), (2, 2, true));
}

#[gpui::test]
fn a_project_switch_cancels_a_running_style_read(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    open_slow(&mut work, "switch");
    let group = pid(&mut work, "switch");
    let incoming = tempfile::tempdir().unwrap();
    work.update(|view, window, cx| {
        crate::project_switch::install(
            fixture.temp.path().join("switch-settings"),
            &fixture.root,
            |_| {},
            cx,
        );
        view.request_project_switch(incoming.path().into(), window, cx);
    });
    work.until("project switch did not reap the style process", |_| {
        (unsafe { libc::killpg(group, 0) }) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    });
    assert_reaped(group);
}

#[gpui::test]
fn quit_cancels_a_running_style_read_and_waits_for_it(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    open_slow(&mut work, "quit");
    let group = pid(&mut work, "quit");
    let exits = work.update(|view, _, cx| view.kill_child_processes(cx));
    assert!(!exits.is_empty());
    crate::project_switch::block_on_exits(exits, Duration::from_secs(3));
    assert_reaped(group);
}

#[gpui::test]
fn opening_files_in_many_folders_runs_one_style_read_at_a_time(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    let (_, first) = open_slow(&mut work, "first");
    let first_pid = pid(&mut work, "first");
    let (_, second) = open_slow(&mut work, "second");
    let (_, third) = open_slow(&mut work, "third");
    assert!(!work.root.join("second.started").exists());
    assert!(!work.root.join("third.started").exists());
    work.write("first.release", "");
    let second_pid = pid(&mut work, "second");
    assert_reaped(first_pid);
    work.write("second.release", "");
    let third_pid = pid(&mut work, "third");
    assert_reaped(second_pid);
    work.write("third.release", "");
    for id in [first, second, third] {
        wait_indent(&mut work, id, (4, 2, true));
    }
    assert_reaped(third_pid);
    assert_eq!(
        fs::read_to_string(work.root.join("start-order")).unwrap(),
        "first\nsecond\nthird\n"
    );
}

#[gpui::test]
fn restart_waits_for_the_pending_style_process_to_exit(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    open_slow(&mut work, "restart");
    let group = pid(&mut work, "restart");
    work.until("language server ready", |work| {
        work.read(|view, _| view.language_server_ready())
    });
    assert!(work.update(|view, _, cx| view.restart_language_server(cx)));
    work.until("restart did not finish", |work| {
        work.read(|view, _| !view.lsp_restart_running)
    });
    assert_reaped(group);
    work.write("restart.release", "");
}

#[gpui::test]
fn a_tree_event_refreshes_editorconfig_for_an_open_file(cx: &mut TestAppContext) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let (_fixture, mut work) = project(cx, None, false, false);
    work.write(".editorconfig", "[*]\nindent_size = 3\n");
    let path = work.write("a.txt", "");
    let id = work.open(&path);
    assert_eq!(indent(&work, id), (3, 3, true));
    work.write(".editorconfig", "[*]\nindent_size = 5\n");
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: ".editorconfig".into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            );
        });
    });
    wait_indent(&mut work, id, (5, 5, true));
}

#[gpui::test]
fn prettier_can_resolve_different_overrides_for_files_in_one_directory(cx: &mut TestAppContext) {
    let source = r#"
exports.resolveConfig = async file => ({tabWidth: file.endsWith('.tsx') ? 6 : 4});
exports.resolveConfigFile = async () => null;
"#;
    let (_fixture, mut work) = project(cx, Some(source), false, true);
    let a = work.write("file.ts", "");
    let b = work.write("file.tsx", "");
    let first = work.open(&a);
    let second = work.open(&b);
    wait_indent(&mut work, first, (4, 2, true));
    wait_indent(&mut work, second, (6, 2, true));
}

#[gpui::test]
fn quit_reaps_the_shared_eslint_worker_during_a_style_request(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, None, true, true);
    let source = r#"
const fs = require('node:fs');
exports.ESLint = class {
  static version = '10.14.0';
  async calculateConfigForFile() {
    fs.writeFileSync('eslint.started', String(process.pid));
    return new Promise(resolve => setInterval(resolve => {}, 100));
  }
  async lintText() { return [{messages: []}]; }
};
"#;
    fs::write(fixture.root.join("node_modules/eslint/index.js"), source).unwrap();
    work.write("eslint.config.mjs", "export default []");
    let path = work.write("a.ts", "");
    work.open(&path);
    let group = pid(&mut work, "eslint");
    assert_eq!(
        work.read(|view, _| view.eslint_worker_pid()),
        Some(group as u32)
    );
    let exits = work.update(|view, _, cx| view.kill_child_processes(cx));
    assert!(
        exits.len() >= 2,
        "expected ESLint's worker and style request"
    );
    crate::project_switch::block_on_exits(exits, Duration::from_secs(3));
    assert_reaped(group);
}
