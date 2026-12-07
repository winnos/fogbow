use std::{fs, io::Read as _, path::PathBuf};

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler, TestAppContext,
    VisualTestContext, Window, WindowHandle,
};
use gpui_component::Root;

use crate::{
    actions,
    foundation::Foundation,
    git_gutter_tests::click,
    git_test_support::{Fixture, WAIT},
    project_switch,
    state::{
        actions::ActionId,
        clone_dialog::{Focus, Invalid, Phase},
        dialog::Dialog,
        scenes::GitScene,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, register_fonts},
};

struct Workbench {
    owner: Entity<Foundation>,
    window: WindowHandle<Root>,
    visual: VisualTestContext,
    fixture: Fixture,
    project: PathBuf,
    destination: PathBuf,
    url: String,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, appearance: Appearance, with_project: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new();
        fixture.commit_file("README.md", "# Clone me\n");
        let url = fixture.bare_remote();
        fixture.git(&["push", "--", &url, "main"]);
        let project = fixture.root.with_file_name("project");
        fs::create_dir(&project).unwrap();
        let destination = fixture.root.with_file_name("remote");
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
            app.set_global(ThemeAdapter::new(appearance));
            app.bind_keys(actions::key_bindings(app));
            project_switch::install(fixture.support.clone(), &project, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.lsp_environment.path = fixture.path_env.clone();
                if with_project {
                    view.open_project(project.clone(), cx);
                }
                view
            });
            Root::new(owner, window, cx)
        });
        let owner = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        Self {
            owner,
            window,
            visual,
            fixture,
            project,
            destination,
            url,
        }
    }

    fn open(cx: &mut TestAppContext, appearance: Appearance) -> Self {
        let mut work = Self::new(cx, appearance, true);
        work.visual.dispatch_action(actions::CloneRepository);
        work.visual.run_until_parked();
        assert!(work.visual.debug_bounds("clone-dialog").is_some());
        work
    }

    fn read<T>(&self, read: impl FnOnce(&Foundation, &App) -> T) -> T {
        self.owner.read_with(&self.visual, read)
    }

    fn update(
        &mut self,
        update: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>),
    ) {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| update(view, window, cx)));
        self.visual.run_until_parked();
    }

    fn click(&mut self, id: &'static str) {
        let point = self.visual.debug_bounds(id).unwrap().center();
        click(&mut self.visual, point);
        self.visual.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn set(&mut self, text: &str) {
        self.keys("cmd-a");
        self.visual.simulate_input(text);
        self.visual.run_until_parked();
    }

    fn valid_url(&mut self) {
        self.set(&self.url.clone());
        self.read(|view, _| assert!(view.clone_dialog.as_ref().unwrap().model.request().is_ok()));
    }

    fn mark(&mut self, text: &str) {
        self.keys("cmd-a");
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range.end - range.start, text.encode_utf16().count());
        });
        self.read(|view, _| {
            let input = view.text_target().unwrap();
            assert_eq!(input.composition().unwrap().text, text);
            assert_eq!(input.text(), text);
            assert_ne!(input.buffer.serialize(), text);
            assert!(view.input.line_bounds.is_some());
        });
        self.update(|view, window, cx| {
            let range = view.marked_text_range(window, cx).unwrap();
            let bounds = view.input.line_bounds.unwrap();
            let candidate = view.bounds_for_range(range, bounds, window, cx).unwrap();
            assert_eq!(candidate.origin.y, bounds.origin.y);
            assert!(candidate.size.width > gpui::Pixels::ZERO);
        });
    }

    fn assert_field(&self, field: Focus, text: &str) {
        self.read(|view, _| {
            let form = view.clone_dialog.as_ref().unwrap();
            let line = if field == Focus::Url {
                &form.model.url
            } else {
                &form.model.directory
            };
            assert_eq!(line.buffer.serialize(), text);
            assert!(line.composition().is_none());
            assert!(form.finished.is_none());
        });
    }

    fn assert_invalid(&mut self, invalid: Invalid) {
        self.read(|view, _| {
            assert_eq!(
                view.clone_dialog.as_ref().unwrap().model.request(),
                Err(invalid)
            )
        });
        assert!(self.visual.debug_bounds("clone-dialog-message").is_some());
        self.click("clone-dialog-clone");
        self.read(|view, _| assert!(view.clone_dialog.as_ref().unwrap().finished.is_none()));
    }

    fn wait_for_clone(&mut self) {
        self.read(|view, _| {
            if let Some(form) = &view.clone_dialog {
                form.finished.as_ref().unwrap().recv_timeout(WAIT).unwrap();
            } else {
                assert!(view.dialog.as_ref().is_some_and(Dialog::is_clone_result));
            }
        });
        self.visual.run_until_parked();
    }

    fn assert_open_prompt(&self) {
        self.read(|view, _| {
            assert!(view.clone_dialog.is_none());
            let dialog = view.dialog.as_ref().unwrap();
            assert!(dialog.is_clone_result());
            assert_eq!(dialog.title, "Open remote now?");
            assert_eq!(
                dialog
                    .buttons
                    .iter()
                    .map(|button| button.title)
                    .collect::<Vec<_>>(),
                ["Not Now", "Open"]
            );
        });
        assert_eq!(
            fs::read_to_string(self.destination.join("README.md")).unwrap(),
            "# Clone me\n"
        );
    }

    fn clone_remote(&mut self) {
        self.valid_url();
        self.click("clone-dialog-clone");
        self.wait_for_clone();
        self.assert_open_prompt();
    }
}

#[gpui::test]
fn the_url_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.mark("tiếng");
}

#[gpui::test]
fn the_directory_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Light);
    work.click("clone-dialog-directory");
    work.mark("tiếng");
}

#[gpui::test]
fn enter_while_composing_in_the_url_field_commits_the_mark_and_does_not_clone(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    let source = work.fixture.root.with_file_name("tiếng.git");
    fs::rename(work.fixture.root.with_file_name("remote.git"), &source).unwrap();
    let url = format!("file://{}", source.display());
    work.mark(&url);
    work.keys("enter");
    work.assert_field(Focus::Url, &url);
    work.read(|view, _| assert!(view.clone_dialog.as_ref().unwrap().model.request().is_ok()));
    assert!(!work.fixture.root.with_file_name("tiếng").exists());
}

#[gpui::test]
fn enter_while_composing_in_the_directory_field_commits_the_mark_and_does_not_clone(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, Appearance::Light);
    work.valid_url();
    work.keys("tab");
    work.mark("tiếng");
    work.keys("enter");
    work.assert_field(Focus::Directory, "tiếng");
    work.read(|view, _| assert!(view.clone_dialog.as_ref().unwrap().model.request().is_ok()));
    assert!(!work.fixture.root.with_file_name("tiếng").exists());
}

#[gpui::test]
fn tab_commits_the_mark_before_moving_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.mark("tiếng");
    work.keys("tab");
    work.assert_field(Focus::Url, "tiếng");
    work.read(|view, _| {
        assert_eq!(
            view.clone_dialog.as_ref().unwrap().model.focus,
            Focus::Directory
        )
    });
    work.mark("tiếng riêng");
    work.keys("shift-tab");
    work.assert_field(Focus::Directory, "tiếng riêng");
    work.read(|view, _| assert_eq!(view.clone_dialog.as_ref().unwrap().model.focus, Focus::Url));
}

#[gpui::test]
fn escape_while_composing_in_the_url_field_does_not_close_the_dialog(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Light);
    work.valid_url();
    work.mark("tiếng");
    work.keys("escape");
    work.assert_field(Focus::Url, &work.url);
    work.read(|view, _| assert_eq!(view.clone_dialog.as_ref().unwrap().model.focus, Focus::Url));
    work.keys("escape");
    work.read(|view, _| assert!(view.clone_dialog.is_none()));
}

#[gpui::test]
fn a_pasted_newline_is_flattened(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.visual.update(|_, app| {
        app.write_to_clipboard(ClipboardItem::new_string("first\r\nsecond\nthird".into()))
    });
    work.keys("cmd-v");
    work.assert_field(Focus::Url, "first second third");
}

#[gpui::test]
fn the_directory_is_derived_from_the_url(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    work.assert_field(Focus::Directory, work.destination.to_str().unwrap());
}

#[gpui::test]
fn an_edited_directory_stops_following(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    work.keys("tab");
    work.set("custom");
    work.keys("shift-tab");
    work.set("https://example.invalid/new.git");
    work.assert_field(Focus::Directory, "custom");
}

#[gpui::test]
fn browse_uses_the_folder_prompt_and_keeps_the_selection_on_url_edits(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    let selected = work.destination.with_file_name("selected");
    fs::create_dir(&selected).unwrap();
    work.click("clone-dialog-browse");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![selected.clone()])
    });
    work.visual.run_until_parked();
    work.assert_field(Focus::Directory, selected.to_str().unwrap());
    work.keys("shift-tab");
    work.set("https://example.invalid/new.git");
    work.assert_field(Focus::Directory, selected.to_str().unwrap());
}

#[gpui::test]
fn an_empty_or_option_like_url_disables_clone(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.assert_invalid(Invalid::Url);
    work.set("--help");
    work.assert_invalid(Invalid::Url);
}

#[gpui::test]
fn a_missing_local_source_disables_clone(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.set("./missing.git");
    work.assert_invalid(Invalid::MissingSource);
    work.set(&format!(
        "file://{}",
        work.destination.with_file_name("missing.git").display()
    ));
    work.assert_invalid(Invalid::MissingSource);
}

#[gpui::test]
fn a_missing_parent_disables_clone(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    work.keys("tab");
    work.set("missing/clone");
    work.assert_invalid(Invalid::MissingParent);
}

#[gpui::test]
fn a_non_empty_target_disables_clone(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    fs::create_dir(&work.destination).unwrap();
    fs::write(work.destination.join("existing"), "keep me").unwrap();
    work.keys("tab");
    work.assert_invalid(Invalid::TargetNotEmpty);
    assert!(work.destination.join("existing").is_file());
}

#[gpui::test]
fn clone_succeeds_and_asks_to_open(cx: &mut TestAppContext) {
    Workbench::open(cx, Appearance::Dark).clone_remote();
}

#[gpui::test]
fn open_switches_the_project_and_shows_the_trust_dialog(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.clone_remote();
    work.keys("enter");
    let owner = work.window.root(cx).unwrap().read_with(cx, |root, _| {
        root.view().clone().downcast::<Foundation>().unwrap()
    });
    owner.read_with(cx, |view, _| {
        assert_eq!(view.project_root.as_ref(), Some(&work.destination));
        assert!(view.trust_dialog_visible());
        assert_eq!(view.server_trust(), None);
    });
}

#[gpui::test]
fn not_now_keeps_the_project(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.clone_remote();
    work.keys("shift-tab enter");
    work.read(|view, _| {
        assert_eq!(view.project_root.as_ref(), Some(&work.project));
        assert!(view.dialog.is_none());
    });
    assert!(work.destination.join("README.md").is_file());
}

#[gpui::test]
fn cancel_during_a_clone_removes_the_destination_and_returns_to_editing(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    let hook = hold_clone_checkout(&work);

    work.valid_url();
    work.keys("enter");
    let mut socket = hook.wait_until_running();
    work.visual.run_until_parked();
    work.read(|view, _| {
        let form = view.clone_dialog.as_ref().unwrap();
        assert!(matches!(&form.model.phase, Phase::Cloning(activity) if activity.phase.is_some()));
    });
    assert!(work.destination.join("README.md").is_file());
    work.keys("escape");
    work.wait_for_clone();
    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
    assert!(!work.destination.exists());
    work.read(|view, _| {
        let form = view.clone_dialog.as_ref().unwrap();
        assert!(matches!(form.model.phase, Phase::Editing));
        assert_eq!(form.model.url.text(), work.url);
        assert_eq!(
            form.model.directory.text(),
            work.destination.to_str().unwrap()
        );
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn a_failed_clone_shows_gits_message_and_keeps_the_fields(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    let bad = work.fixture.root.with_file_name("not-a-repo.git");
    fs::create_dir(&bad).unwrap();
    let url = format!("file://{}", bad.display());
    work.set(&url);
    work.keys("enter");
    work.wait_for_clone();
    work.read(|view, _| {
        let form = view.clone_dialog.as_ref().unwrap();
        let Phase::Failed(message) = &form.model.phase else {
            panic!("expected the Git error");
        };
        assert!(
            message.contains("does not appear to be a git repository"),
            "{message}"
        );
        assert_eq!(form.model.url.text(), url);
        assert_eq!(
            form.model.directory.text(),
            bad.with_extension("").to_str().unwrap()
        );
    });
    assert!(work.visual.debug_bounds("clone-dialog-message").is_some());
    assert!(!bad.with_extension("").exists());
}

#[gpui::test]
fn shortcuts_are_blocked_while_the_dialog_is_open(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.keys("cmd-shift-p cmd-q cmd-9 cmd-s");
    work.read(|view, _| {
        assert!(view.clone_dialog.is_some());
        assert!(view.popup.is_none());
        assert!(!view.quit_started);
        let context = view.action_context();
        for id in [
            ActionId::CloneRepository,
            ActionId::CommandPalette,
            ActionId::OpenFolder,
            ActionId::Save,
        ] {
            assert!(!id.spec().enabled(&context, true), "{id:?}");
        }
        assert!(ActionId::Paste.spec().enabled(&context, true));
    });
}

#[gpui::test]
fn clone_works_with_no_project_open(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Appearance::Light, false);
    work.read(|view, _| assert!(view.project_root.is_none()));
    work.visual.dispatch_action(actions::CloneRepository);
    work.visual.run_until_parked();
    let destination = work.destination.clone();
    work.valid_url();
    work.keys("tab");
    work.set(destination.to_str().unwrap());
    work.keys("enter");
    work.wait_for_clone();
    work.assert_open_prompt();
}

#[gpui::test]
fn the_command_palette_opens_clone_repository(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Appearance::Dark, true);
    work.keys("cmd-shift-p");
    work.visual.simulate_input("Clone Repository");
    work.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        let index = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(popup.actions[index], ActionId::CloneRepository);
    });
    work.keys("enter");
    work.visual.update(|window, app| {
        assert!(window.simulate_next_frame(app) > 0);
    });
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("clone-dialog").is_some());
}

#[gpui::test]
fn clone_dialog_progress_scene_uses_real_git_output(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Appearance::Dark, true);
    let remote = work.fixture.root.with_file_name("remote.git");
    let support = work.fixture.support.clone();
    work.update(|view, window, cx| {
        view.arrange_git_scene(GitScene::CloneProgress, &remote, &support, window, cx);
    });
    work.wait_for_clone();
    work.read(|view, _| assert!(view.git_scene_ready(GitScene::CloneProgress)));
    assert!(work.destination.join("README.md").is_file());
}

#[test]
fn clone_success_prompt_uses_the_focused_choice() {
    use crate::state::dialog::Choice;
    let mut dialog = Dialog::open_cloned(std::path::Path::new("/tmp/demo"));
    assert_eq!(dialog.key("enter", false, false), Some(Choice::OpenCloned));
    assert_eq!(dialog.key("tab", false, true), None);
    assert_eq!(dialog.key("enter", false, false), Some(Choice::Cancel));
}

#[gpui::test]
fn escape_while_composing_in_the_directory_field_does_not_close_the_dialog(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, Appearance::Dark);
    work.valid_url();
    work.keys("tab");
    let derived = work.read(|view, _| {
        view.clone_dialog
            .as_ref()
            .unwrap()
            .model
            .directory
            .buffer
            .serialize()
    });
    assert!(!derived.is_empty());
    work.mark("tiếng");
    work.keys("escape");
    work.assert_field(Focus::Directory, &derived);
    work.read(|view, _| {
        assert_eq!(
            view.clone_dialog.as_ref().unwrap().model.focus,
            Focus::Directory
        )
    });
    assert!(!work.fixture.root.with_file_name("tiếng").exists());
    work.keys("escape");
    work.read(|view, _| assert!(view.clone_dialog.is_none()));
}

fn hold_clone_checkout(work: &Workbench) -> crate::git_test_support::HeldHook {
    let hook = work.fixture.sleeping_hook("post-checkout");
    let template = work
        .fixture
        .root
        .with_file_name("clone-template")
        .join("hooks");
    fs::create_dir_all(&template).unwrap();
    fs::copy(
        work.fixture.root.join(".git/hooks/post-checkout"),
        template.join("post-checkout"),
    )
    .unwrap();
    let launcher = work.fixture.root.with_file_name("bin").join("git");
    let script = fs::read_to_string(&launcher).unwrap().replace(
        "exec git \"$@\"",
        "exec git -c \"init.templateDir=$PWD/clone-template\" \"$@\"",
    );
    fs::write(launcher, script).unwrap();

    hook
}

#[gpui::test]
fn app_shutdown_waits_for_projectless_clone_cleanup(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx, Appearance::Dark, false);
    work.visual.dispatch_action(actions::CloneRepository);
    work.visual.run_until_parked();
    let hook = hold_clone_checkout(&work);
    let destination = work.destination.clone();
    work.valid_url();
    work.keys("tab");
    work.set(destination.to_str().unwrap());
    work.keys("enter");
    let mut socket = hook.wait_until_running();
    assert!(destination.join("README.md").is_file());
    cx.quit();
    assert!(!destination.exists(), "quit returned before clone cleanup");
    assert_eq!(socket.read(&mut [0]).unwrap(), 0, "the clone hook survived");
}
