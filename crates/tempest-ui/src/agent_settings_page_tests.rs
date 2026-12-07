use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use gpui::{EntityInputHandler, TestAppContext, size};
use tempest_agent::discovery::Located;

use crate::{
    actions,
    agent_settings_page::display_path,
    foundation::read_settings,
    refactor_test_support::Workbench,
    state::{
        agent_chat::settings::{AgentChoice, Control, Draft, Field, Mode},
        settings_dialog::Page,
        trust::FolderTrust,
    },
    theme_adapter::length,
};

const ORIGINAL: &str = "{\r\n  // keep this\r\n  \"editor.tabSize\": 2,\r\n}\r\n";

fn workbench(root: &Path, config: &Path, trusted: bool, cx: &mut TestAppContext) -> Workbench {
    cx.executor().allow_parking();
    fs::write(config.join("settings.json"), ORIGINAL).unwrap();
    let bin = root.join("agent-bin");
    fs::create_dir(&bin).unwrap();
    let mut work = Workbench::new(root, cx);
    work.visual
        .simulate_resize(size(length(1440.), length(1050.)));
    work.update(|view, _, cx| {
        view.run_environment = Some(bin.into_os_string());
        view.config_directory = Some(config.to_owned());
        view.apply_settings(read_settings(config), cx);
        let mut trust = FolderTrust::load(root.to_owned(), config.to_owned());
        view.folder_trust = Some(if trusted {
            let (trust, result) = trust.persist();
            result.unwrap();
            trust
        } else {
            trust.dont_trust();
            trust
        });
    });
    work
}

fn open(work: &mut Workbench) {
    work.visual.dispatch_action(actions::AgentsSettings);
    work.settle();
    assert!(work.bounds("settings-agents-page").is_some());
}

fn draft(view: &crate::foundation::Foundation) -> &Draft {
    view.settings_dialog
        .as_ref()
        .unwrap()
        .agents
        .as_ref()
        .unwrap()
}

fn text(work: &Workbench, field: Field) -> String {
    work.read(|view, _| draft(view).input(field).text())
}

fn enter_text(work: &mut Workbench, field: Field, value: &str) {
    work.click(field.key());
    work.keys("home shift-end");
    work.update(|view, window, cx| view.replace_text_in_range(None, value, window, cx));
    work.settle();
}

fn fake_agent(path: &Path) {
    fs::write(
        path,
        "#!/usr/bin/python3\nfrom pathlib import Path\nPath(__file__).with_name('agent-ran').touch()\n",
    ).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[gpui::test]
fn revisiting_agents_settings_discovers_a_new_executable(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    open(&mut work);
    work.until("missing agent did not resolve", |work| {
        work.read(|view, _| {
            matches!(
                view.agent_settings_location(0),
                Some(Located::NotInstalled(_))
            )
        })
    });
    work.click("settings-typescript-server");
    work.read(|view, _| {
        assert_eq!(
            view.settings_dialog.as_ref().unwrap().page,
            Page::TypeScriptServer
        );
        assert!(view.agent_settings_discovery.is_none());
    });
    fake_agent(&root.path().join("agent-bin/claude"));
    work.click("settings-agents");
    work.until("newly installed agent did not resolve", |work| {
        work.read(|view, _| {
            matches!(
                view.agent_settings_location(0),
                Some(Located::Executable(_))
            )
        })
    });
}

#[gpui::test]
fn agents_page_is_under_tools_and_uses_the_staged_discovery_path(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    let staged = root.path().join("agent-bin/claude");
    fake_agent(&staged);
    work.visual
        .dispatch_action(actions::TypeScriptServerSettings);
    work.settle();
    let watchers = work.bounds("settings-file-watchers").unwrap();
    let agents = work.bounds("settings-agents").unwrap();
    assert_eq!(watchers.bottom(), agents.top());
    work.click("settings-agents");
    work.until("agent status did not resolve", |work| {
        work.read(|view, _| (0..4).all(|index| view.agent_settings_location(index).is_some()))
    });
    work.read(|view, _| {
        assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::Agents);
        assert!(matches!(
            view.agent_settings_location(0), Some(Located::Executable(path)) if view.agent_settings_display_path(path) == "agent-bin/claude"
        ));
        assert!(matches!(view.agent_settings_location(1), Some(Located::NotInstalled(Some(_)))));
        assert!(matches!(view.agent_settings_location(2), Some(Located::NotInstalled(Some(_)))));
        assert_eq!(view.agent_settings_location(3), Some(&Located::NotInstalled(None)));
    });
    for selector in [
        "settings-agents-claude-status",
        "settings-agents-gemini-status",
        "settings-agents-codex-status",
        "settings-agents-custom-status",
    ] {
        assert!(work.bounds(selector).is_some(), "{selector}");
    }
    assert!(work.bounds("settings-agents-claude-copy").is_none());
    work.click("settings-agents-gemini-copy");
    assert_eq!(
        work.visual
            .read(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "npm install -g @google/gemini-cli"
    );
    assert!(!staged.with_file_name("agent-ran").exists());
}

#[gpui::test]
fn agent_settings_puts_a_heading_in_each_agent_block(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), false, cx);
    open(&mut work);
    let mut previous_block_end = None;
    for (heading, status, permission) in [
        (
            "settings-agents-heading:Claude Code",
            "settings-agents-claude-status",
            "settings-agents-claude-ask",
        ),
        (
            "settings-agents-heading:Gemini CLI",
            "settings-agents-gemini-status",
            "settings-agents-gemini-ask",
        ),
        (
            "settings-agents-heading:Codex",
            "settings-agents-codex-status",
            "settings-agents-codex-ask",
        ),
        (
            "settings-agents-heading:Custom ACP agent",
            "settings-agents-custom-status",
            "settings-agents-custom-ask",
        ),
    ] {
        let heading = work.bounds(heading).unwrap();
        let status = work.bounds(status).unwrap();
        let permission = work.bounds(permission).unwrap();
        assert!(heading.top() >= status.top());
        assert!(heading.bottom() <= status.bottom());
        assert!(status.bottom() < permission.top());
        if let Some(end) = previous_block_end {
            assert!(end < heading.top());
        }
        previous_block_end = Some(permission.bottom());
    }
}

#[gpui::test]
fn settings_does_not_check_agent_paths_in_an_untrusted_project(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), false, cx);
    fake_agent(&root.path().join("gemini"));
    fs::write(
        config.path().join("settings.json"),
        r#"{"agents.gemini.path":"./gemini"}"#,
    )
    .unwrap();
    work.update(|view, _, cx| {
        view.run_environment = Some(".".into());
        view.apply_settings(read_settings(config.path()), cx);
    });
    open(&mut work);
    work.read(|view, _| {
        assert!(view.agent_settings_discovery.is_none());
        assert!(view.runs.path_probe.is_none());
    });
    assert!(work.bounds("settings-agents-gemini-status").is_some());
    assert!(work.bounds("settings-agents-gemini-copy").is_none());
    assert!(!root.path().join("agent-ran").exists());
}

#[test]
fn paths_under_home_display_with_a_tilde() {
    let home = std::env::home_dir().unwrap();
    let path = home.join("bin/synthetic-agent");
    assert_eq!(display_path(&path), "~/bin/synthetic-agent");
    assert_eq!(display_path(Path::new("bin/agent")), "bin/agent");
}

#[gpui::test]
fn apply_writes_all_agent_options_and_preserves_other_settings(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    open(&mut work);
    for (field, value) in Field::ALL.into_iter().zip([
        "bin/claude",
        "bin/gemini",
        "bin/codex",
        "bin/custom",
        "--stdio 'two words'",
    ]) {
        enter_text(&mut work, field, value);
    }
    for selector in [
        "settings-agents-default-codex",
        "settings-agents-claude-full-access",
        "settings-agents-gemini-full-access",
        "settings-agents-codex-full-access",
        "settings-agents-custom-full-access",
    ] {
        work.click(selector);
    }
    let file = config.path().join("settings.json");
    assert_eq!(fs::read_to_string(&file).unwrap(), ORIGINAL);
    work.click("settings-agents-apply");
    let stored = fs::read_to_string(file).unwrap();
    assert!(stored.contains("// keep this\r\n  \"editor.tabSize\": 2,\r\n"));
    work.read(|view, _| {
        let settings = read_settings(config.path()).unwrap();
        assert_eq!(view.settings, settings);
        assert_eq!(settings.agents_default, AgentChoice::Codex);
        assert_eq!(
            [
                settings.agents_claude_mode,
                settings.agents_gemini_mode,
                settings.agents_codex_mode,
                settings.agents_custom_mode,
            ],
            [Mode::FullAccess; 4]
        );
        assert_eq!(settings.agents_claude_path, "bin/claude");
        assert_eq!(settings.agents_gemini_path, "bin/gemini");
        assert_eq!(settings.agents_codex_path, "bin/codex");
        assert_eq!(settings.agents_custom_command, "bin/custom");
        assert_eq!(settings.agents_custom_arguments, "--stdio 'two words'");
    });
}

#[gpui::test]
fn all_agent_text_fields_commit_or_clear_the_mark_before_acting_on_keys(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    open(&mut work);
    for field in Field::ALL {
        for key in ["escape", "enter", "tab"] {
            enter_text(&mut work, field, "previous");
            work.keys("home shift-end");
            work.mark("tie");
            work.mark("tiếng");
            work.update(|view, window, cx| {
                assert_eq!(view.marked_text_range(window, cx), Some(0..5));
                assert_eq!(view.text_target().unwrap().buffer.serialize(), "previous");
            });
            work.keys(key);
            work.read(|view, _| {
                assert_eq!(draft(view).focus, Some(Control::Text(field)));
                assert!(view.text_target().unwrap().composition().is_none());
            });
            assert_eq!(
                text(&work, field),
                if key == "escape" {
                    "previous"
                } else {
                    "tiếng"
                }
            );
            assert_eq!(
                fs::read_to_string(config.path().join("settings.json")).unwrap(),
                ORIGINAL
            );
        }
    }
    work.keys("escape");
    assert!(work.bounds("settings-agents-page").is_none());
}

#[gpui::test]
fn clicking_another_field_and_apply_commit_only_the_focused_agent_field(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    open(&mut work);
    enter_text(&mut work, Field::GeminiPath, "keep");
    enter_text(&mut work, Field::ClaudePath, "bin/");
    work.mark("tieng");
    work.mark("tiếng");
    work.click(Field::GeminiPath.key());
    assert_eq!(text(&work, Field::ClaudePath), "bin/tiếng");
    assert_eq!(text(&work, Field::GeminiPath), "keep");
    work.keys("end");
    work.mark("-nhật");
    work.click("settings-agents-apply");
    work.read(|view, _| {
        assert!(view.text_target().unwrap().composition().is_none());
        assert_eq!(view.settings.agents_claude_path, "bin/tiếng");
        assert_eq!(view.settings.agents_gemini_path, "keep-nhật");
        assert!(draft(view).error.is_none());
    });
}

#[gpui::test]
fn settings_skips_relative_path_entries_but_checks_a_trusted_configured_path(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), true, cx);
    let staged = root.path().join("agent-bin/gemini");
    fake_agent(&staged);
    work.update(|view, _, _| view.run_environment = Some("agent-bin".into()));
    open(&mut work);
    work.until("agent status did not resolve", |work| {
        work.read(|view, _| view.agent_settings_location(1).is_some())
    });
    work.read(|view, _| {
        assert!(matches!(
            view.agent_settings_location(1),
            Some(Located::NotInstalled(Some(_)))
        ));
    });
    enter_text(&mut work, Field::GeminiPath, "agent-bin/gemini");
    work.keys("enter");
    work.until("configured agent path did not resolve", |work| {
        work.read(|view, _| {
            matches!(
                view.agent_settings_location(1),
                Some(Located::Executable(_))
            )
        })
    });
    assert!(!staged.with_file_name("agent-ran").exists());
}
