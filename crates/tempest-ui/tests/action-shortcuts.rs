use gpui::{
    App, Context, IntoElement, KeyBindingContextPredicate, Render, TestAppContext, Window, div,
};
use std::{cell::Cell, rc::Rc};
use tempest_ui::{
    actions,
    state::actions::{ACTIONS, ActionContext, ActionId},
};

struct ShortcutTarget;
impl Render for ShortcutTarget {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn future_shortcut_changes_nothing(cx: &mut TestAppContext) {
    let calls = Rc::new(Cell::new(0));
    cx.update(|app: &mut App| {
        let bindings = actions::key_bindings(app);
        assert_eq!(
            bindings
                .iter()
                .filter(|binding| !gpui::is_no_action(binding.action()))
                .count(),
            ACTIONS
                .iter()
                .filter(|spec| spec.shortcut.is_some())
                .count()
                + tempest_ui::state::keymap::EXTRA_DEFAULTS.len()
                + tempest_ui::state::keymap::CONTEXT_DEFAULTS.len()
                + 3 * tempest_ui::state::keymap::COMMIT_MESSAGE_ACTIONS.len()
                + tempest_ui::state::keymap::CHORD_DEFAULTS.len()
        );
        assert_eq!(
            bindings
                .iter()
                .filter(|binding| gpui::is_no_action(binding.action()))
                .count(),
            10 + tempest_ui::state::keymap::Keymap::default()
                .terminal_passthrough()
                .len()
        );
        assert!(
            bindings
                .iter()
                .any(|binding| binding.action().partial_eq(&actions::NewFile))
        );
        assert!(bindings.iter().any(|binding| {
            binding.action().partial_eq(&actions::Services)
                && binding.keystrokes()
                    == gpui::KeyBinding::new("cmd-8", actions::Services, None).keystrokes()
        }));
        for id in [
            ActionId::TerminalCopy,
            ActionId::TerminalPaste,
            ActionId::TerminalSelectAll,
        ] {
            let action = actions::action(id);
            let mut matching = bindings
                .iter()
                .filter(|binding| binding.action().partial_eq(action.as_ref()));
            let binding = matching.next().expect("terminal clipboard shortcut");
            assert!(
                matches!(
                    binding.predicate().as_deref(),
                    Some(KeyBindingContextPredicate::Identifier(name)) if name.as_ref() == "Terminal"
                ),
                "{id:?} was bound outside Terminal"
            );
            assert!(matching.next().is_none(), "{id:?} has a duplicate binding");
        }
        for id in [
            ActionId::Paste,
            ActionId::Copy,
            ActionId::SelectAll,
            ActionId::Undo,
            ActionId::Redo,
            ActionId::Cut,
        ] {
            let action = actions::action(id);
            let matching = || {
                bindings
                    .iter()
                    .filter(|binding| binding.action().partial_eq(action.as_ref()))
            };
            let default = matching()
                .find(|binding| binding.predicate().is_none())
                .expect("global editing shortcut");
            let mut message = matching().filter(|binding| {
                matches!(
                    binding.predicate().as_deref(),
                    Some(KeyBindingContextPredicate::Identifier(name)) if name.as_ref() == "CommitMessage"
                )
            });
            let binding = message.next().expect("commit-message editing shortcut");
            assert_eq!(binding.keystrokes(), default.keystrokes(), "{id:?}");
            assert!(message.next().is_none(), "{id:?} has a duplicate message binding");
            let mut dock_text = matching().filter(|binding| {
                matches!(
                    binding.predicate().as_deref(),
                    Some(KeyBindingContextPredicate::Identifier(name)) if name.as_ref() == "DockText"
                )
            });
            let binding = dock_text.next().expect("dock text editing shortcut");
            assert_eq!(binding.keystrokes(), default.keystrokes(), "{id:?}");
            assert!(dock_text.next().is_none(), "{id:?} has a duplicate dock text binding");
        }
        app.bind_keys(bindings);
        let calls = calls.clone();
        app.on_action::<actions::Copy>(move |_, _| calls.set(calls.get() + 1));
    });
    let window = cx.add_window(|_, _| ShortcutTarget);
    let count = cx.read(|app| app.windows().len());
    // The control shortcut proves this window actually receives bound actions.
    cx.simulate_keystrokes(window.into(), "cmd-c");
    assert_eq!(calls.get(), 1);
    cx.simulate_keystrokes(window.into(), "cmd-n");
    assert_eq!(calls.get(), 1);
    cx.update(|app| {
        assert_eq!(app.windows().len(), count);
        for spec in ACTIONS {
            if !spec.is_built() {
                assert!(
                    !app.is_action_available(actions::action(spec.id).as_ref()),
                    "{:?}",
                    spec.id
                );
            }
        }
        let context = ActionContext {
            has_active_tab: true,
            has_selection: true,
            ..Default::default()
        };
        assert!(actions::enabled(ActionId::Copy, &context, app));
        assert!(!actions::enabled(ActionId::Save, &context, app));
        assert!(!actions::enabled(
            ActionId::Copy,
            &ActionContext {
                dialog_open: true,
                ..context
            },
            app
        ));
    });
}

#[gpui::test]
fn highlighting_level_has_a_unique_default_shortcut(cx: &mut TestAppContext) {
    cx.update(|app| {
        let bindings = actions::key_bindings(app);
        let action = actions::HighlightingLevel;
        let binding = bindings
            .iter()
            .find(|binding| binding.action().partial_eq(&action))
            .expect("highlighting level default");
        let matching: Vec<_> = bindings
            .iter()
            .filter(|other| {
                !gpui::is_no_action(other.action()) && other.keystrokes() == binding.keystrokes()
            })
            .map(|other| other.action().name())
            .collect();
        assert_eq!(
            matching,
            [gpui::Action::name(&action)],
            "default shortcut collision"
        );
        assert_eq!(
            binding.keystrokes(),
            gpui::KeyBinding::new("alt-shift-cmd-h", action, None).keystrokes()
        );
    });
}

#[test]
fn file_menu_keeps_new_file_as_cmd_n() {
    use tempest_ui::state::{
        keymap::Keymap,
        menus::{MENUS, Row},
    };

    let file = MENUS.iter().find(|menu| menu.title == "File").unwrap();
    assert!(
        file.rows
            .iter()
            .any(|row| matches!(row, Row::Action(ActionId::NewFile)))
    );
    assert_eq!(
        Keymap::default()
            .effective_shortcut(ActionId::NewFile)
            .unwrap()
            .keystroke(),
        "cmd-n"
    );
}
