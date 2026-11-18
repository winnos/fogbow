//! The native adapter; AppKit owns the presentation and validates actions
//! against the current dispatch tree whenever a menu opens.
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use tempest_ui::{
    actions,
    state::{
        actions::{ActionContext, ActionId},
        menus::{MENUS, Row, SystemItem},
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
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.set_menus(
        MENUS
            .iter()
            .map(|menu| Menu::new(menu.title).items(rows(menu.rows))),
    );
}

fn rows(model: &[Row]) -> Vec<MenuItem> {
    model
        .iter()
        .filter(|row| !matches!(row, Row::System(item) if item.automatic()))
        .map(|row| match row {
            Row::Separator => MenuItem::separator(),
            Row::Action(id) => MenuItem::Action {
                name: id.spec().title.into(),
                action: actions::action(*id),
                os_action: match id {
                    ActionId::Undo => Some(OsAction::Undo),
                    ActionId::Redo => Some(OsAction::Redo),
                    ActionId::Cut => Some(OsAction::Cut),
                    ActionId::Copy => Some(OsAction::Copy),
                    ActionId::Paste => Some(OsAction::Paste),
                    ActionId::SelectAll => Some(OsAction::SelectAll),
                    _ => None,
                },
                checked: false,
                // Unavailable current actions are validated by gpui, never frozen at startup.
                disabled: id.spec().milestone > 1,
            },
            Row::Submenu {
                title,
                rows: children,
            } => MenuItem::submenu(
                Menu::new(title.title())
                    .items(rows(children))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_adapter_preserves_actions_shortcuts_and_dynamic_validation() {
        fn check(model: &[Row], native: &[MenuItem]) {
            let model: Vec<_> = model
                .iter()
                .filter(|row| !matches!(row, Row::System(item) if item.automatic()))
                .collect();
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
                        assert_eq!(name.as_ref(), id.spec().title);
                        assert!(action.partial_eq(actions::action(*id).as_ref()));
                        assert_eq!(*disabled, id.spec().milestone > 1);
                    }
                    (Row::Submenu { title, rows }, MenuItem::Submenu(menu)) => {
                        assert_eq!(menu.name.as_ref(), title.title());
                        assert_eq!(menu.disabled, !title.enabled(&ActionContext::default()));
                        check(rows, &menu.items);
                    }
                    (Row::Separator, MenuItem::Separator) => (),
                    (Row::System(SystemItem::Services), MenuItem::SystemMenu(_)) => (),
                    (Row::System(_), MenuItem::Action { disabled, .. }) => assert!(!disabled),
                    _ => panic!("native adapter changed a menu row"),
                }
            }
        }
        for menu in MENUS {
            check(menu.rows, &rows(menu.rows));
        }
    }
}
