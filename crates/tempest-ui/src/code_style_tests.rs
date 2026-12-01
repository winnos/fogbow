use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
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
fn tabs_use_the_tab_width_before_resolution_and_regardless_of_trust(cx: &mut TestAppContext) {
    for trusted in [true, false] {
        let (_fixture, mut work) = project(cx, None, false, trusted);
        work.write(
            ".editorconfig",
            "[*]\nindent_style=tab\nindent_size=6\ntab_width=3\n",
        );
        let path = work.write("a.ts", "");
        let id = work.open(&path);
        work.until("code style settles", |work| {
            work.read(|view, _| view.code_style_settled())
        });
        assert_eq!(indent(&work, id), (3, 3, false), "trusted = {trusted}");
    }
    // Hold the external resolution open to check the fallback independently.
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, true);
    work.write(
        ".editorconfig",
        "[*]\nindent_style=tab\nindent_size=6\ntab_width=3\n",
    );
    let (path, id) = open_slow(&mut work, "slow");
    let _ = pid(&mut work, "slow");
    assert_eq!(
        indent(&work, id),
        (3, 3, false),
        "before resolution: {path:?}"
    );
    work.write("slow.release", "4");
    work.until("style settles after release", |work| {
        work.read(|view, _| view.code_style_settled())
    });
}

#[gpui::test]
fn untrusted_style_resolution_does_not_read_external_tools(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(SLOW_PRETTIER), false, false);
    work.write(
        ".editorconfig",
        "[*]\nindent_style=tab\nindent_size=6\ntab_width=3\n",
    );
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    work.until("untrusted style settles", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert!(work.read(|view, _| view.documents.get(id).unwrap().code_style.is_none()));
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

#[gpui::test]
fn a_theme_change_preserves_the_code_style_generation(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, false, true);
    let path = work.write("a.ts", "");
    work.open(&path);
    work.until("initial styles settle", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    let before = work.read(|view, _| view.code_style.generation());
    work.update(|view, _, cx| {
        let mut settings = view.settings.clone();
        settings.theme = crate::state::settings::Theme::Light;
        view.apply_settings(Ok(settings), cx);
    });
    work.settle();
    assert_eq!(work.read(|view, _| view.code_style.generation()), before);
}

#[gpui::test]
fn power_save_defers_automatic_style_reads_until_resume(cx: &mut TestAppContext) {
    let prettier_module =
        format!("{SLOW_PRETTIER}\nfs.appendFileSync('prettier-starts', process.pid + '\\n');");
    let (_fixture, mut work) = project(cx, Some(&prettier_module), true, true);
    let prettier = work.root.join("node_modules/.bin/prettier");
    fs::remove_file(&prettier).unwrap();
    fs::write(
        &prettier,
        "#!/bin/sh\nprintf 'export const formatted = 1;\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&prettier, fs::Permissions::from_mode(0o755)).unwrap();
    let eslint = work.root.join("node_modules/eslint/index.js");
    let eslint_module = ESLINT.replace(
        "async calculateConfigForFile(file) {",
        "async calculateConfigForFile(file) {\n    fs.appendFileSync('eslint-styles', file + '\\n');",
    );
    fs::write(
        eslint,
        format!("{eslint_module}\nfs.appendFileSync('eslint-starts', process.pid + '\\n');"),
    )
    .unwrap();
    work.write("eslint.config.mjs", "6");
    work.write("deferred.release", "5");
    work.update(|view, _, cx| view.set_power_save(true, cx));
    let (_, id) = open_slow(&mut work, "deferred");
    work.until("no style read left in flight", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert!(
        ["prettier-starts", "eslint-starts", "eslint-styles"]
            .iter()
            .all(|log| !work.root.join(log).exists()),
        "background readers started during Power Save"
    );
    work.until("Reformat is available in Power Save", |work| {
        work.read(|view, _| view.action_context().can_reformat)
    });
    work.keys("alt-cmd-l");
    work.until("explicit Reformat completes in Power Save", |work| {
        work.text(id) == "export const formatted = 1;\n"
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    wait_indent(&mut work, id, (5, 2, true));
    for log in ["prettier-starts", "eslint-starts", "eslint-styles"] {
        assert_eq!(
            fs::read_to_string(work.root.join(log))
                .unwrap()
                .lines()
                .count(),
            1,
            "{log}"
        );
    }
}

#[gpui::test]
fn eslint_style_uses_fresh_rules_after_a_config_save_in_power_save(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, true, true);
    let config = cached_eslint_config(&mut work);
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    wait_indent(&mut work, id, (6, 2, true));
    work.update(|view, _, cx| view.set_power_save(true, cx));
    save_config(&mut work, &config, "8");
    work.open(&path);
    assert_eq!(indent(&work, id), (6, 2, true));
    work.update(|view, _, cx| view.set_power_save(false, cx));
    wait_indent(&mut work, id, (8, 2, true));
}

#[gpui::test]
fn eslint_style_uses_fresh_rules_after_an_external_config_change(cx: &mut TestAppContext) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let (_fixture, mut work) = project(cx, None, true, true);
    let config = cached_eslint_config(&mut work);
    let path = work.write("a.ts", "");
    let id = work.open(&path);
    wait_indent(&mut work, id, (6, 2, true));
    let modified = fs::metadata(&config).unwrap().modified().unwrap();
    work.update(|view, _, cx| {
        fs::write(&config, "8").unwrap();
        fs::File::options()
            .write(true)
            .open(&config)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: "eslint.config.mjs".into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            );
        });
    });
    wait_indent(&mut work, id, (8, 2, true));
}

fn cached_eslint_config(work: &mut Workbench) -> PathBuf {
    let module = ESLINT
        .replace("async calculateConfigForFile(file) {", "constructor() {")
        .replace(
            "return {rules: {indent: [2, indent]}};",
            "this.rules = {indent: [2, indent]};\n  }\n  async calculateConfigForFile() { return {rules: this.rules};",
        );
    work.write("node_modules/eslint/index.js", &module);
    work.write("eslint.config.mjs", "6")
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

#[gpui::test]
fn complete_statement_follows_the_resolved_semicolons(cx: &mut TestAppContext) {
    use crate::state::code_style::Semicolons;

    let (_fixture, mut work) = project(cx, Some(PRETTIER), false, true);
    work.write(".prettierrc.json", r#"{"semi":false}"#);
    let source = "start();\nfoo(a";
    let path = work.write("a.ts", source);
    let id = work.open(&path);
    work.until("Prettier's semicolon setting", |work| {
        work.read(|view, _| {
            view.documents
                .get(id)
                .unwrap()
                .code_style
                .as_ref()
                .is_some_and(|style| {
                    style.semicolons.value == Semicolons::Remove
                        && matches!(style.semicolons.origin, Origin::Prettier { .. })
                })
        })
    });
    command(&mut work, source.len(), ActionId::CompleteStatement);
    assert_eq!(work.text(id), "start();\nfoo(a)\n");
}

#[gpui::test]
fn each_open_document_sends_its_style_once_and_again_when_it_changes(cx: &mut TestAppContext) {
    use crate::reformat_tests::{open, ready, requests, response, with_fake_formatters};

    with_fake_formatters(cx, true, false, |work, fixture| {
        work.write(
            ".editorconfig",
            "[a.ts]\nindent_size = 3\n[b.ts]\nindent_size = 7\n",
        );
        open(work, "a.ts", "export const a = 1;\n");
        open(work, "b.ts", "export const b = 2;\n");
        ready(work);
        response(fixture, Vec::new());

        for (name, width, count) in [("a.ts", 3, 1), ("a.ts", 3, 2), ("b.ts", 7, 3)] {
            let id = work.open(&work.root.join(name));
            wait_indent(work, id, (width, width, true));
            work.keys("alt-cmd-l");
            work.until("formatting request sent", |_| {
                requests(fixture).len() == count
            });
        }
        let config = work.root.join(".editorconfig");
        save_config(
            work,
            &config,
            "[a.ts]\nindent_size = 3\n[b.ts]\nindent_size = 5\n",
        );
        let id = work.open(&work.root.join("b.ts"));
        wait_indent(work, id, (5, 5, true));
        work.keys("alt-cmd-l");
        work.until("formatting request after config edit", |_| {
            requests(fixture).len() == 4
        });
        let widths: Vec<_> = fixture
            .messages()
            .into_iter()
            .filter_map(|message| {
                message["params"]["settings"]["typescript"]["format"]["indentSize"].as_u64()
            })
            .collect();
        assert_eq!(widths, [3, 7, 5]);
    });
}

#[gpui::test]
fn the_reformat_request_and_the_pushed_style_carry_the_same_indent(cx: &mut TestAppContext) {
    use crate::reformat_tests::{open, ready, requests, response, with_fake_formatters};

    with_fake_formatters(cx, true, false, |work, fixture| {
        work.write(
            ".editorconfig",
            "[*]\nindent_style = tab\nindent_size = 2\ntab_width = 8\n",
        );
        let id = open(work, "a.ts", "export const a = 1;\n");
        wait_indent(work, id, (8, 8, false));
        ready(work);
        response(fixture, Vec::new());
        work.keys("alt-cmd-l");
        work.until("formatting request sent", |_| requests(fixture).len() == 1);
        let messages = fixture.messages();
        let (format_index, request) = messages
            .iter()
            .enumerate()
            .find(|(_, row)| row["method"] == "textDocument/formatting")
            .unwrap();
        let options = &request["params"]["options"];
        let style = messages[..format_index]
            .iter()
            .rev()
            .find_map(|row| row.pointer("/params/settings/typescript/format"))
            .expect("style pushed before formatting");
        assert_eq!(options["indentSize"], 8);
        assert_eq!(options["tabSize"], 8);
        assert_eq!(options["insertSpaces"], false);
        assert_eq!(style["indentSize"], options["indentSize"]);
        assert_eq!(style["tabSize"], options["tabSize"]);
        assert_eq!(style["convertTabsToSpaces"], options["insertSpaces"]);
    });
}

#[gpui::test]
fn formatting_right_after_open_carries_the_file_style_outside_render(cx: &mut TestAppContext) {
    use crate::reformat_tests::{open, ready, requests, response, with_fake_formatters};

    with_fake_formatters(cx, true, false, |work, fixture| {
        work.write(".editorconfig", "[new.ts]\nindent_size = 5\n");
        open(work, "existing.ts", "export const existing = 1;\n");
        ready(work);
        response(fixture, Vec::new());
        let path = work.write("new.ts", "export const value = 1;\n");
        let opened =
            crate::document_view::read_document(path.clone(), Some(work.root.clone())).unwrap();
        let task = work.update(|view, _, cx| {
            let id = view.documents.request_open(path, None).unwrap().id;
            view.documents.complete_configured_open(id, Ok(opened));
            assert!(!view.lsp_attached.contains_key(&id));
            let (task, _) = view.format_edit(id, None, cx);
            task
        });
        work.until("immediate formatting request", |_| {
            requests(fixture).len() == 1
        });
        drop(task);

        let messages = fixture.messages();
        let open_index = messages
            .iter()
            .position(|row| {
                row["method"] == "textDocument/didOpen"
                    && row["params"]["textDocument"]["uri"]
                        .as_str()
                        .unwrap()
                        .ends_with("/new.ts")
            })
            .unwrap();
        let format_index = messages
            .iter()
            .position(|row| row["method"] == "textDocument/formatting")
            .unwrap();
        let style = messages[open_index + 1..format_index]
            .iter()
            .find_map(|row| row.pointer("/params/settings/typescript/format"))
            .expect("style sent between opening and the immediate request");
        assert_eq!(style["indentSize"], 5);
    });
}

#[gpui::test]
fn an_import_path_change_discards_the_open_completion_list(cx: &mut TestAppContext) {
    use crate::{
        refactor_test_support::with_server,
        state::code_style::{ImportPathStyle, Quotes},
    };

    with_server(
        cx,
        r#"
    if method == 'textDocument/completion':
        send(dict(id=message['id'], result=[dict(label='StyleProbeType')]))
"#,
        |work, fixture| {
            let peer = fs::read_to_string(&fixture.server).unwrap().replace(
                "capabilities=dict(executeCommandProvider=",
                "capabilities=dict(completionProvider=dict(triggerCharacters=['.']), executeCommandProvider=",
            );
            fs::write(&fixture.server, peer).unwrap();
            work.update(|view, _, cx| {
                view.apply_settings(
                    Ok(Settings {
                        code_style_import_path: ImportPathStyle::Relative,
                        project_errors: false,
                        ..view.settings.clone()
                    }),
                    cx,
                );
            });
            let source = "export type Result = StylePro";
            let path = work.write("a.ts", source);
            let id = work.open(&path);
            work.until("completion server and file style ready", |work| {
                work.read(|view, _| {
                    view.completion_server_available()
                        && view.documents.get(id).unwrap().code_style.is_some()
                })
            });
            work.update(|view, window, cx| {
                window.activate_window();
                view.focus_editor(window, cx);
                view.select_at(source.len(), false, false, cx);
            });
            let draw = |work: &mut Workbench| {
                work.visual.update(|window, app| {
                    window.refresh();
                    window.draw(app).clear(app);
                });
                work.settle();
            };
            draw(work);
            work.keys("ctrl-space");
            let list_id = |work: &Workbench| {
                work.read(|view, _| {
                    view.documents
                        .get(id)
                        .unwrap()
                        .completion
                        .showing
                        .as_ref()
                        .map(|list| list.id)
                })
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            let original = loop {
                draw(work);
                if let Some(list) = list_id(work) {
                    break list;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "completion list did not open. Peer methods: {:?}",
                    fixture
                        .messages()
                        .iter()
                        .filter_map(|frame| frame["method"].as_str())
                        .collect::<Vec<_>>(),
                );
                std::thread::yield_now();
            };

            work.update(|view, _, cx| {
                view.apply_settings(
                    Ok(Settings {
                        code_style_quotes: Quotes::Single,
                        code_style_type_only_imports: true,
                        ..view.settings.clone()
                    }),
                    cx,
                );
                view.sync_code_style(cx);
            });
            assert_eq!(list_id(work), Some(original));
            work.update(|view, _, cx| {
                view.apply_settings(
                    Ok(Settings {
                        code_style_import_path: ImportPathStyle::NonRelative,
                        ..view.settings.clone()
                    }),
                    cx,
                );
                view.sync_code_style(cx);
            });
            assert_eq!(
                list_id(work),
                None,
                "discard the list with the old import path"
            );
        },
    );
}

#[gpui::test]
fn power_save_applies_quote_settings_to_the_page_and_server(cx: &mut TestAppContext) {
    use crate::reformat_tests::{open, ready, requests, response, with_fake_formatters};
    use crate::state::code_style::Quotes;

    with_fake_formatters(cx, true, false, |work, fixture| {
        let id = open(work, "a.ts", "export {};\n");
        ready(work);
        work.until("initial code style", |work| {
            work.read(|view, _| view.documents.get(id).unwrap().code_style.is_some())
        });
        work.update(|view, _, cx| {
            view.set_power_save(true, cx);
            view.apply_settings(
                Ok(Settings {
                    code_style_quotes: Quotes::Single,
                    ..view.settings.clone()
                }),
                cx,
            );
        });
        response(fixture, Vec::new());
        work.keys("alt-cmd-l");
        work.until("format request sent during Power Save", |_| {
            requests(fixture).len() == 1
        });
        let frames = fixture.messages();
        let format = frames
            .iter()
            .position(|row| row["method"] == "textDocument/formatting")
            .unwrap();
        let quote = frames[..format]
            .iter()
            .rev()
            .find_map(|row| row.pointer("/params/settings/typescript/inlayHints/quotePreference"));
        let page = work.read(|view, _| view.code_style_page_data());
        let row = page.rows.iter().find(|row| row.label == "Quotes").unwrap();
        assert_eq!(
            (
                row.value.as_str(),
                quote.and_then(serde_json::Value::as_str)
            ),
            ("Single", Some("single"))
        );
    });
}

#[gpui::test]
fn power_save_applies_saved_editorconfig_to_the_open_document(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, None, false, true);
    let config = work.write(".editorconfig", "[*]\nindent_size = 2\n");
    let path = work.write("a.ts", "export {};\n");
    let id = work.open(&path);
    work.until("initial code style", |work| {
        work.read(|view, _| view.documents.get(id).unwrap().code_style.is_some())
    });
    work.update(|view, _, cx| view.set_power_save(true, cx));
    save_config(&mut work, &config, "[*]\nindent_size = 6\n");
    work.open(&path);
    work.until("EditorConfig refresh settles", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert_eq!(indent(&work, id), (6, 6, true));
}

#[gpui::test]
fn power_save_switches_the_page_and_reformat_to_typescript_when_prettier_is_disabled(
    cx: &mut TestAppContext,
) {
    use crate::reformat_tests::{open, ready, requests, response, with_fake_formatters};

    with_fake_formatters(cx, true, true, |work, fixture| {
        let bin = fixture.root.join("node_modules/.bin");
        fs::remove_file(bin.join("node")).unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        install_tool(&fixture.root, "prettier", PRETTIER);
        work.write("package.json", r#"{"devDependencies":{"prettier":"3"}}"#);
        work.write(".prettierrc.json", r#"{"tabWidth":6,"singleQuote":true}"#);
        work.update(|view, _, _| view.lsp_environment.path = path);
        open(work, "a.ts", "export {};\n");
        ready(work);
        work.until("initial Prettier style", |work| {
            work.read(|view, _| {
                let page = view.code_style_page_data();
                page.header == "a.ts · formatted by Prettier" && page.rows[0].value == "6"
            })
        });
        work.update(|view, _, cx| {
            view.set_power_save(true, cx);
            view.apply_settings(
                Ok(Settings {
                    prettier_enabled: false,
                    ..view.settings.clone()
                }),
                cx,
            );
        });
        response(fixture, Vec::new());
        work.keys("alt-cmd-l");
        work.until("TypeScript formats during Power Save", |_| {
            requests(fixture).len() == 1
        });
        let page = work.read(|view, _| view.code_style_page_data());
        assert_eq!(page.header, "a.ts · formatted by TypeScript");
        assert_eq!(page.rows[0].value, Settings::default().tab_size.to_string());
        let quotes = page.rows.iter().find(|row| row.label == "Quotes").unwrap();
        assert_eq!(quotes.source, "default");
        assert_eq!(
            requests(fixture)[0]["params"]["options"]["indentSize"],
            Settings::default().tab_size
        );
    });
}

#[gpui::test]
fn power_save_does_not_show_a_refresh_when_tool_reads_are_deferred(cx: &mut TestAppContext) {
    let (_fixture, mut work) = project(cx, Some(PRETTIER), false, true);
    work.write(".prettierrc.json", r#"{"tabWidth":4}"#);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    let path = work.write("a.ts", "export {};\n");
    work.open(&path);
    work.until("in-process style resolution settles", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    let page = work.read(|view, _| view.code_style_page_data());
    assert!(!page.refreshing, "no tool read is in flight");
    assert!(
        page.deferred,
        "Prettier has still to be read after Power Save"
    );
}

#[gpui::test]
fn power_save_updates_editorconfig_and_keeps_cached_prettier_options(cx: &mut TestAppContext) {
    let prettier = r#"
const fs = require('node:fs');
exports.resolveConfig = async (file, options) => ({
  singleQuote: true,
  ...(options.editorconfig ? {
    useTabs: false,
    tabWidth: Number(fs.readFileSync('.editorconfig', 'utf8').match(/indent_size=(\d+)/)[1]),
  } : {}),
});
exports.resolveConfigFile = () => {
  fs.appendFileSync('style-reads', 'read\n');
  return require('node:path').resolve('.prettierrc.json');
};
"#;
    let (_fixture, mut work) = project(cx, Some(prettier), false, true);
    let config = work.write(".editorconfig", "[*]\nindent_style=space\nindent_size=2\n");
    let path = work.write("a.ts", "export {};\n");
    let id = work.open(&path);
    work.until("Prettier style has been read", |work| {
        work.read(|view, _| view.code_style_for_page().formatter == Formatter::Prettier)
    });
    let reads = work.root.join("style-reads");
    assert_eq!(fs::read_to_string(&reads).unwrap(), "read\n");
    work.update(|view, _, cx| view.set_power_save(true, cx));
    save_config(
        &mut work,
        &config,
        "[*]\nindent_style=space\nindent_size=6\n",
    );
    work.open(&path);
    work.until("EditorConfig refresh settles", |work| {
        work.read(|view, _| view.code_style_settled())
    });
    assert_eq!(indent(&work, id), (6, 6, true));
    let page = work.read(|view, _| view.code_style_page_data());
    assert_eq!(page.rows[0].source, ".editorconfig:3");
    assert_eq!(page.rows[2].value, "Single");
    assert!(page.deferred);
    assert_eq!(fs::read_to_string(&reads).unwrap(), "read\n");
    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.until("deferred Prettier read completes", |work| {
        work.read(|view, _| view.code_style_settled())
            && fs::read_to_string(&reads).unwrap() == "read\nread\n"
    });
}
