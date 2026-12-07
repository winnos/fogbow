use gpui::{AppContext, TestAppContext};
use gpui_component::Root;
use tempest_ui::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ACTIONS, ActionContext, ActionId},
        theme::Appearance,
    },
    theme_adapter::{self, ThemeAdapter},
};

#[gpui::test]
fn shell_exposes_quit_and_keeps_unbuilt_actions_disabled(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        theme_adapter::apply_to_gpui_component(&ThemeAdapter::new(Appearance::Dark), app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        window.activate_window();
        let shell = cx.new(|cx| Foundation::new(window, cx));
        Root::new(shell, window, cx)
    });
    cx.run_until_parked();
    window
        .update(cx, |_, window, cx| {
            assert!(window.is_action_available(&actions::Quit, cx));
        })
        .unwrap();
    cx.update(|app| {
        for spec in ACTIONS {
            assert_eq!(
                actions::enabled(spec.id, &ActionContext::default(), app),
                matches!(
                    spec.id,
                    ActionId::Quit
                        | ActionId::CloseWindow
                        | ActionId::Settings
                        | ActionId::KeyboardShortcuts
                        | ActionId::About
                        | ActionId::Project
                        | ActionId::Terminal
                        | ActionId::Run
                        | ActionId::NpmScripts
                        | ActionId::Services
                        | ActionId::CommandPalette
                        | ActionId::GoToFile
                        | ActionId::RecentFiles
                        | ActionId::SelectTypeScriptVersion
                        | ActionId::CloneRepository
                        | ActionId::FindToolWindow
                        | ActionId::SearchEverywhere
                        | ActionId::Debug
                        | ActionId::Tests
                        | ActionId::Structure
                        | ActionId::CallHierarchyWindow
                        | ActionId::RecentLocations
                        | ActionId::Problems
                        | ActionId::TypeScriptServerSettings
                        | ActionId::CodeStyleSettings
                        | ActionId::PostfixTemplateSettings
                        | ActionId::WebLanguageSettings
                        | ActionId::Coverage
                        | ActionId::Bookmarks
                        | ActionId::TodoWindow
                        | ActionId::ToggleNavigationBar
                        | ActionId::ToggleFullScreen
                        | ActionId::QuickSwitch
                        | ActionId::FrameworksSettings
                        | ActionId::FileWatchersSettings
                        | ActionId::PythonSettings
                        | ActionId::RustSettings
                        | ActionId::AgentChat
                        | ActionId::AgentsSettings
                ),
                "{:?}",
                spec.id
            );
        }
    });
}

#[gpui::test]
fn native_validation_tracks_about_dialog_and_its_dismissal(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        theme_adapter::apply_to_gpui_component(&ThemeAdapter::new(Appearance::Dark), app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        window.activate_window();
        Foundation::new(window, cx)
    });
    cx.run_until_parked();
    cx.update(|app| {
        assert!(app.is_action_available(&actions::About));
        assert!(app.is_action_available(&actions::Quit));
        app.dispatch_action(&actions::About);
    });
    cx.run_until_parked();
    cx.update(|app| {
        for spec in ACTIONS {
            assert!(
                !app.is_action_available(actions::action(spec.id).as_ref()),
                "{:?}",
                spec.id
            );
        }
    });
    cx.simulate_keystrokes(window.into(), "escape");
    cx.run_until_parked();
    cx.update(|app| {
        assert!(app.is_action_available(&actions::About));
        assert!(app.is_action_available(&actions::Quit));
        app.dispatch_action(&actions::About);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(window.into(), "enter");
    cx.run_until_parked();
    cx.update(|app| assert!(app.is_action_available(&actions::About)));
}
