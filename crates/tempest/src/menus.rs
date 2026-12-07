//! The native adapter; AppKit owns the presentation and validates actions
//! against the current dispatch tree whenever a menu opens.
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use std::path::PathBuf;
use tempest_ui::{
    actions,
    project_switch::{OpenRecentProject, recent_projects},
    state::{
        actions::{ActionContext, ActionId, ActionSpec},
        keymap::Keymap,
        menus::{Heading, MENUS, Row, SystemItem},
        recent_projects::{label, menu_paths},
    },
};

gpui::actions!(system, [Hide, HideOthers, ShowAll, Minimize, Zoom]);

pub fn install(cx: &mut App) {
    cx.on_action::<Hide>(|_, cx| cx.hide());
    cx.on_action::<HideOthers>(|_, cx| cx.hide_other_apps());
    cx.on_action::<ShowAll>(|_, cx| cx.unhide_other_apps());
    cx.on_action::<Minimize>(|_, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, w, _| w.minimize_window());
        }
    });
    cx.on_action::<Zoom>(|_, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, w, _| w.zoom_window());
        }
    });
    #[cfg(target_os = "macos")]
    install_titlebar_double_click(cx, actions::handle_titlebar_double_click);
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    tempest_ui::analysis::observe_menu_checkmarks(cx, refresh);
    refresh(cx);
}

#[cfg(target_os = "macos")]
fn install_titlebar_double_click(cx: &mut App, operate: impl Fn(&gpui::Window) + Clone + 'static) {
    cx.on_action::<actions::TitlebarDoubleClick>(move |_, cx| {
        if let Some(window) = cx.active_window() {
            // Window action dispatch holds the window until the effect completes.
            let operate = operate.clone();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| operate(window));
            });
        }
    });
}

pub fn refresh(cx: &mut App) {
    with_native_menu_bindings(cx, |cx| {
        let keymap = actions::effective_keymap(cx);
        let recent = recent_projects(cx);
        let checked = tempest_ui::analysis::checked_actions(cx);
        cx.set_menus(
            MENUS.iter().map(|menu| {
                Menu::new(menu.title).items(rows(menu.rows, &keymap, recent, &checked))
            }),
        );
    });
}

// AppKit selects the earliest binding. Supply display order only while building
// its menu, then restore the dispatch keymap (including chord precedence/version).
fn with_native_menu_bindings(cx: &App, set_menus: impl FnOnce(&App)) {
    let keys = cx.key_bindings();
    let menu_keys = gpui::Keymap::new(keys.borrow().bindings().rev().cloned().collect());
    let dispatch_keys = keys.replace(menu_keys);
    set_menus(cx);
    keys.replace(dispatch_keys);
}

fn rows(model: &[Row], keymap: &Keymap, recent: &[PathBuf], checked: &[ActionId]) -> Vec<MenuItem> {
    // AppKit appends its automatic groups with their own leading separator.
    // Keep the specification's system rows, but do not hand AppKit a trailing
    // separator after those rows have been omitted from the native model.
    let end = model
        .iter()
        .rposition(|row| {
            !matches!(row, Row::Separator) && !matches!(row, Row::System(item) if item.automatic())
        })
        .map_or(0, |index| index + 1);
    // AppKit does not add a separator before its Full Screen item.
    let end = if matches!(model.last(), Some(Row::System(SystemItem::FullScreen))) {
        end + usize::from(matches!(model.get(end), Some(Row::Separator)))
    } else {
        end
    };
    model[..end]
        .iter()
        .filter(|row| !matches!(row, Row::System(item) if item.automatic()))
        .map(|row| match row {
            Row::Separator => MenuItem::separator(),
            Row::Action(id) => action_row(id.spec(), keymap, checked),
            Row::Submenu {
                title: Heading::Action(ActionId::OpenRecent),
                ..
            } => MenuItem::submenu(
                Menu::new(ActionId::OpenRecent.spec().title)
                    .items(menu_paths(recent).iter().map(|path| {
                        MenuItem::action(label(path), OpenRecentProject { path: path.clone() })
                    }))
                    .disabled(recent.is_empty()),
            ),
            Row::Submenu {
                title,
                rows: children,
            } => MenuItem::submenu(
                Menu::new(title.title())
                    .items(rows(children, keymap, recent, checked))
                    .disabled(!title.enabled(&ActionContext::default())),
            ),
            Row::System(item) => match item {
                SystemItem::Services => {
                    MenuItem::os_submenu(item.title(), SystemMenuType::Services)
                }
                SystemItem::Hide => MenuItem::action(item.title(), Hide),
                SystemItem::HideOthers => MenuItem::action(item.title(), HideOthers),
                SystemItem::ShowAll => MenuItem::action(item.title(), ShowAll),
                SystemItem::AutoFill
                | SystemItem::Dictation
                | SystemItem::Emoji
                | SystemItem::FullScreen => unreachable!("automatic system row"),
                SystemItem::Minimize => MenuItem::action(item.title(), Minimize),
                SystemItem::Zoom => MenuItem::action(item.title(), Zoom),
            },
        })
        .collect()
}

fn action_row(spec: &ActionSpec, keymap: &Keymap, checked: &[ActionId]) -> MenuItem {
    // AppKit can register only one stroke. Keep the complete chord in the title
    // while its multi-stroke binding supplies an empty native key equivalent.
    let name = keymap
        .effective_shortcut(spec.id)
        .filter(|binding| binding.keystrokes.len() > 1)
        .map_or_else(
            || spec.title.into(),
            |binding| format!("{}    {}", spec.title, binding.text()).into(),
        );
    MenuItem::Action {
        name,
        action: actions::action(spec.id),
        os_action: match spec.id {
            ActionId::Undo => Some(OsAction::Undo),
            ActionId::Redo => Some(OsAction::Redo),
            ActionId::Cut => Some(OsAction::Cut),
            ActionId::Copy => Some(OsAction::Copy),
            ActionId::Paste => Some(OsAction::Paste),
            ActionId::SelectAll => Some(OsAction::SelectAll),
            _ => None,
        },
        checked: checked.contains(&spec.id),
        // Unavailable current actions are validated by gpui, never frozen at startup.
        disabled: !spec.is_built(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn view_keeps_separator_before_automatic_full_screen() {
        assert!(matches!(
            rows(MENUS[3].rows, &Keymap::default(), &[], &[]).last(),
            Some(MenuItem::Separator)
        ));
    }

    #[test]
    fn view_mode_menu_checks_only_the_selected_mode() {
        use ActionId::{ToggleDistractionFree, TogglePresentation, ToggleZen};
        let modes = [ToggleDistractionFree, ToggleZen, TogglePresentation];
        for active in modes {
            let native = rows(MENUS[3].rows, &Keymap::default(), &[], &[active]);
            for mode in modes {
                assert!(native.iter().any(|item| matches!(
                    item,
                    MenuItem::Action { action, checked, disabled: false, .. }
                        if action.partial_eq(actions::action(mode).as_ref())
                            && *checked == (mode == active)
                )));
            }
        }
    }
    #[test]
    fn automatic_system_menu_groups_supply_their_own_separator() {
        for menu in MENUS {
            let native = rows(menu.rows, &Keymap::default(), &[], &[]);
            assert!(
                menu.title == "View" || !matches!(native.last(), Some(MenuItem::Separator)),
                "{} must not leave a separator before AppKit's automatic items",
                menu.title
            );
            assert!(
                !native
                    .windows(2)
                    .any(|pair| matches!(pair, [MenuItem::Separator, MenuItem::Separator]))
            );
        }
    }
    #[test]
    fn native_menu_row_for_a_built_action_is_not_disabled_whatever_its_milestone() {
        for milestone in 1..=5 {
            let spec = ActionSpec {
                milestone,
                ..*ActionId::Save.spec()
            };
            let MenuItem::Action {
                disabled, action, ..
            } = action_row(&spec, &Keymap::default(), &[])
            else {
                panic!("expected a native action row");
            };
            assert!(!disabled);
            assert!(action.partial_eq(actions::action(ActionId::Save).as_ref()));
            let unbuilt = ActionSpec {
                enabled_rule: None,
                ..spec
            };
            assert!(matches!(
                action_row(&unbuilt, &Keymap::default(), &[]),
                MenuItem::Action { disabled: true, .. }
            ));
        }
    }
    #[test]
    fn native_adapter_preserves_actions_shortcuts_and_dynamic_validation() {
        fn check(model: &[Row], native: &[MenuItem], keymap: &Keymap) {
            let mut model: Vec<_> = model
                .iter()
                .filter(|row| !matches!(row, Row::System(item) if item.automatic()))
                .collect();
            while !matches!(native.last(), Some(MenuItem::Separator))
                && matches!(model.last(), Some(Row::Separator))
            {
                model.pop();
            }
            assert_eq!(model.len(), native.len());
            for (model, native) in model.into_iter().zip(native) {
                match (model, native) {
                    (
                        Row::Action(id),
                        MenuItem::Action {
                            name,
                            action,
                            disabled,
                            ..
                        },
                    ) => {
                        let title = id.spec().title;
                        match keymap.effective_shortcut(*id) {
                            Some(binding) if binding.keystrokes.len() > 1 => {
                                assert_eq!(name.as_ref(), format!("{title}    {}", binding.text()));
                            }
                            _ => assert_eq!(name.as_ref(), title),
                        }
                        assert!(action.partial_eq(actions::action(*id).as_ref()));
                        assert_eq!(*disabled, !id.spec().is_built());
                    }
                    (Row::Submenu { title, rows }, MenuItem::Submenu(menu)) => {
                        assert_eq!(menu.name.as_ref(), title.title());
                        let empty_recent = matches!(title, Heading::Action(ActionId::OpenRecent));
                        assert_eq!(
                            menu.disabled,
                            empty_recent || !title.enabled(&ActionContext::default())
                        );
                        check(rows, &menu.items, keymap);
                    }
                    (Row::Separator, MenuItem::Separator) => (),
                    (Row::System(SystemItem::Services), MenuItem::SystemMenu(_)) => (),
                    (Row::System(_), MenuItem::Action { disabled, .. }) => assert!(!disabled),
                    _ => panic!("native adapter changed a menu row"),
                }
            }
        }
        let keymap = Keymap::default();
        for menu in MENUS {
            check(menu.rows, &rows(menu.rows, &keymap, &[], &[]), &keymap);
        }
    }

    #[test]
    fn open_recent_lists_the_stored_folders_as_payload_actions() {
        let recent = [
            PathBuf::from("/opt/code/new"),
            PathBuf::from("/opt/code/old"),
        ];
        let file = rows(MENUS[1].rows, &Keymap::default(), &recent, &[]);
        let MenuItem::Submenu(menu) = &file[3] else {
            panic!("expected Open Recent submenu");
        };
        assert_eq!(menu.name.as_ref(), "Open Recent");
        assert!(!menu.disabled);
        assert_eq!(menu.items.len(), recent.len());
        for ((row, path), expected_label) in menu
            .items
            .iter()
            .zip(recent)
            .zip(["new — /opt/code", "old — /opt/code"])
        {
            let MenuItem::Action {
                name,
                action,
                disabled,
                ..
            } = row
            else {
                panic!("expected a recent project action");
            };
            assert_eq!(name.as_ref(), expected_label);
            assert!(!disabled);
            assert_eq!(
                action
                    .as_any()
                    .downcast_ref::<OpenRecentProject>()
                    .unwrap()
                    .path,
                path
            );
        }
    }

    #[test]
    fn open_recent_lists_at_most_ten_projects() {
        let recent: Vec<_> = (0..15)
            .rev()
            .map(|i| PathBuf::from(format!("/opt/code/project-{i}")))
            .collect();
        let file = rows(MENUS[1].rows, &Keymap::default(), &recent, &[]);
        let MenuItem::Submenu(menu) = &file[3] else {
            panic!("expected Open Recent submenu");
        };
        let paths = menu.items.iter().map(|row| {
            let MenuItem::Action { action, .. } = row else {
                panic!("expected recent project action");
            };
            &action
                .as_any()
                .downcast_ref::<OpenRecentProject>()
                .unwrap()
                .path
        });
        assert_eq!(menu.items.len(), 10);
        assert!(paths.eq(&recent[..10]));
    }

    #[test]
    fn open_recent_is_disabled_when_the_list_is_empty() {
        let file = rows(MENUS[1].rows, &Keymap::default(), &[], &[]);
        let MenuItem::Submenu(menu) = &file[3] else {
            panic!("expected Open Recent submenu");
        };
        assert_eq!(menu.name.as_ref(), "Open Recent");
        assert!(menu.items.is_empty());
        assert!(menu.disabled);
    }

    #[test]
    fn navigation_bar_follows_soft_wrap_and_reflects_its_checkmark() {
        let view = MENUS.iter().find(|menu| menu.title == "View").unwrap();
        let keymap = Keymap::default();
        for checked in [&[][..], &[ActionId::ToggleNavigationBar][..]] {
            let rows = rows(view.rows, &keymap, &[], checked);
            let pair = rows.windows(2).find(|pair| {
                matches!(&pair[0], MenuItem::Action { action, .. } if action.partial_eq(&actions::ToggleSoftWrap))
            }).unwrap();
            let MenuItem::Action {
                action,
                checked: mark,
                ..
            } = &pair[1]
            else {
                panic!("expected Navigation Bar after Soft Wrap");
            };
            assert!(action.partial_eq(&actions::ToggleNavigationBar));
            assert_eq!(*mark, !checked.is_empty());
        }
    }
}

#[cfg(test)]
mod keymap_tests {
    use super::*;
    use gpui::{Action, AsKeystroke, TestAppContext};

    #[gpui::test]
    fn power_save_is_checked_in_the_file_menu_while_it_is_on(cx: &mut TestAppContext) {
        use gpui::OwnedMenuItem;
        use tempest_ui::{foundation::Foundation, theme_adapter::ThemeAdapter};

        let project = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(
                tempest_ui::state::theme::Appearance::Dark,
            ));
            install(app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(project.path().to_owned(), cx);
            view
        });
        let view = window.root(cx).unwrap();
        let checked = |cx: &TestAppContext| {
            cx.read(|app| {
                let menus = app.get_menus().unwrap();
                let file = menus
                    .iter()
                    .find(|menu| menu.name.as_ref() == "File")
                    .unwrap();
                let Some(OwnedMenuItem::Action {
                    checked, action, ..
                }) = file.items.last()
                else {
                    panic!("expected Power Save Mode at the end of the File menu");
                };
                assert!(action.partial_eq(&actions::TogglePowerSave));
                *checked
            })
        };
        assert!(!checked(cx));
        view.update(cx, |view, cx| view.set_power_save(true, cx));
        assert!(checked(cx));

        let root = project.path().canonicalize().unwrap();
        tempest_ui::state::analysis_store::Writer::load(support.path(), &root)
            .0
            .write(
                1,
                &tempest_ui::state::analysis_store::Stored {
                    power_save: true,
                    levels: vec![],
                },
            )
            .unwrap();
        view.update(cx, |view, cx| view.set_power_save(false, cx));
        assert!(!checked(cx));
        let reopened = cx.add_window(|window, cx| {
            let mut view = Foundation::with_settings(
                window,
                cx,
                support.path().to_owned(),
                Ok(Default::default()),
            );
            view.open_project(project.path().to_owned(), cx);
            view
        });
        assert!(
            reopened
                .root(cx)
                .unwrap()
                .read_with(cx, |view, _| view.power_save())
        );
        assert!(checked(cx));
    }

    fn binding_list(cx: &App) -> Vec<(String, Vec<String>, Option<String>)> {
        cx.key_bindings()
            .borrow()
            .bindings()
            .map(|binding| {
                (
                    binding.action().name().to_owned(),
                    binding
                        .keystrokes()
                        .iter()
                        .map(|key| key.as_keystroke().unparse(gpui::OperatingSystem::Mac))
                        .collect(),
                    binding.predicate().map(|predicate| predicate.to_string()),
                )
            })
            .collect()
    }

    #[gpui::test]
    fn chord_shortcut_is_in_native_menu_title_without_a_prefix_accelerator(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
            actions::install_keymap(Ok(Default::default()), refresh, cx);
            let keymap = tempest_ui::state::keymap::load(
                &Default::default(),
                Some(r#"[{"key":"cmd-k cmd-s","action":"Save"}]"#),
            )
            .unwrap();
            actions::reload_keymap(Ok(keymap), cx).unwrap();
            let native = rows(
                &[Row::Action(ActionId::Save)],
                &actions::effective_keymap(cx),
                &[],
                &[],
            );
            let MenuItem::Action {
                name,
                action,
                disabled,
                ..
            } = &native[0]
            else {
                panic!("expected native Save row");
            };
            assert_eq!(name.as_ref(), "Save    ⌘K ⌘S");
            assert!(!disabled);
            assert!(action.partial_eq(&actions::Save));
            let before = binding_list(cx);
            with_native_menu_bindings(cx, |cx| {
                let keys = cx.key_bindings();
                let keys = keys.borrow();
                let selected = keys.bindings_for_action(&actions::Save).next().unwrap();
                // The native adapter supplies an accelerator only for one stroke.
                assert_eq!(selected.keystrokes().len(), 2);
                assert!(!keys.bindings_for_action(&actions::Save).any(|binding| {
                    binding.keystrokes().len() == 1
                        && binding.keystrokes()[0]
                            .as_keystroke()
                            .unparse(gpui::OperatingSystem::Mac)
                            == "cmd-k"
                }));
            });
            assert_eq!(binding_list(cx), before);
            let single = tempest_ui::state::keymap::load(
                &Default::default(),
                Some(r#"[{"key":"cmd-j","action":"Save"}]"#),
            )
            .unwrap();
            actions::reload_keymap(Ok(single), cx).unwrap();
            let native = rows(
                &[Row::Action(ActionId::Save)],
                &actions::effective_keymap(cx),
                &[],
                &[],
            );
            assert!(matches!(&native[0], MenuItem::Action { name, .. } if name.as_ref() == "Save"));
        });
    }

    #[gpui::test]
    fn native_menu_binding_order_matches_the_drawn_effective_shortcut(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
            actions::install_keymap(Ok(Default::default()), refresh, cx);
            for source in [
                r#"[{"key":"cmd-j","action":"GoToFile"}]"#,
                r#"[{"key":"cmd-j","action":"GoToFile"},{"key":"alt-j","action":"GoToFile"}]"#,
                r#"[{"key":"cmd-p","action":null}]"#,
                "[]",
            ] {
                let keymap =
                    tempest_ui::state::keymap::load(&Default::default(), Some(source)).unwrap();
                actions::reload_keymap(Ok(keymap), cx).unwrap();
                let drawn = actions::effective_keymap(cx)
                    .effective_shortcut(ActionId::GoToFile)
                    .map(|binding| binding.keystroke());
                // The macOS adapter selects the earliest unconditional binding from
                // the same keymap passed by App::set_menus.
                let before = binding_list(cx);
                with_native_menu_bindings(cx, |cx| {
                    let keys = cx.key_bindings();
                    let keys = keys.borrow();
                    let native = keys
                        .bindings_for_action(&actions::GoToFile)
                        .find(|binding| binding.predicate().is_none())
                        .map(|binding| {
                            binding
                                .keystrokes()
                                .iter()
                                .map(|key| key.as_keystroke().unparse(gpui::OperatingSystem::Mac))
                                .collect::<Vec<_>>()
                                .join(" ")
                        });
                    assert_eq!(native, drawn, "{source}");
                });
                assert_eq!(binding_list(cx), before);
            }
        });
    }

    #[gpui::test]
    fn no_op_reload_leaves_the_binding_list_unchanged(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
            actions::install_keymap(Ok(Default::default()), refresh, cx);
            let before = binding_list(cx);
            assert!(
                before
                    .iter()
                    .any(|(action, keys, _)| action == Hide.name() && keys == &["cmd-h"])
            );
            assert!(
                before
                    .iter()
                    .any(|(action, keys, _)| action == Minimize.name() && keys == &["cmd-m"])
            );
            assert!(before.iter().any(|(_, _, context)| {
                context
                    .as_deref()
                    .is_some_and(|context| context.contains("Input"))
            }));
            gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
            actions::reload_keymap(Ok(Default::default()), cx).unwrap();
            assert_eq!(before, binding_list(cx));
            assert_eq!(
                gpui_component::Theme::global(cx).mode,
                gpui_component::ThemeMode::Dark
            );
        });
    }
}

#[cfg(all(test, target_os = "macos"))]
mod titlebar_tests {
    use super::*;
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext,
    };
    use std::{cell::Cell, rc::Rc};
    use tempest_ui::{
        foundation::Foundation,
        state::theme::Appearance,
        theme_adapter::{ThemeAdapter, length},
    };

    #[gpui::test]
    fn titlebar_double_click_reaches_the_window_operation(cx: &mut TestAppContext) {
        let operated_on = Rc::new(Cell::new(None));
        let active_at_dispatch = Rc::new(Cell::new(None));
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            let operated_on = operated_on.clone();
            install_titlebar_double_click(app, move |window| {
                operated_on.set(Some(window.window_handle().window_id()));
            });
            let active_at_dispatch = active_at_dispatch.clone();
            app.on_action::<actions::TitlebarDoubleClick>(move |_, app| {
                active_at_dispatch.set(app.active_window().map(|window| window.window_id()));
                app.propagate();
            });
        });

        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let document = root.join("notes.txt");
        std::fs::write(&document, "notes").unwrap();
        let window = cx.open_window(gpui::size(length(1200.), length(620.)), |window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(root, cx);
            view.open_document(document, cx);
            view
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        let window_id = gpui::AnyWindowHandle::from(window).window_id();

        let project = visual.debug_bounds("toolbar-project").unwrap();
        let title = visual.debug_bounds("toolbar-title").unwrap();
        assert!(project.right() < title.left());
        let position = gpui::point((project.right() + title.left()) / 2., title.center().y);
        for click_count in [1, 2] {
            visual.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
                first_mouse: false,
            });
            visual.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
            });
        }
        visual.run_until_parked();

        assert_eq!(
            active_at_dispatch.get(),
            Some(window_id),
            "the gap should dispatch the action with the test window active"
        );
        assert_eq!(
            operated_on.get(),
            Some(window_id),
            "the title-bar action should reach the active window operation"
        );
    }
}
