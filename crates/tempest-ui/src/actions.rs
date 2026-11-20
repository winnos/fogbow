//! Toolkit identities and bindings generated from the shared action table.
//! Behavior handlers are registered only by the item owning that behavior.
use crate::state::actions::{ACTIONS, ActionContext, ActionId, action_table};
use gpui::{Action, App, KeyBinding};

macro_rules! define_actions {
    ($( $id:ident, $identifier:literal, $title:literal, $context_title:expr, $shortcut:expr, $milestone:literal, $rule:expr, $palette_listable:literal; )*) => {
        gpui::actions!(tempest, [$( $id, )*]);
        pub fn action(id: ActionId) -> Box<dyn Action> {
            match id { $(ActionId::$id => Box::new($id),)* }
        }
    }
}
action_table!(define_actions);

pub fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    let mut bindings: Vec<_> = ACTIONS
        .iter()
        .filter_map(|spec| {
            spec.shortcut.map(|shortcut| {
                KeyBinding::load(
                    &shortcut.keystroke(),
                    action(spec.id),
                    None,
                    false,
                    None,
                    cx,
                )
                .expect("fixed action shortcut must be valid")
            })
        })
        .collect();
    // Root's default focus-navigation bindings must not consume our editor or
    // modal keys before Foundation's key-down handler receives them.
    bindings.extend([
        KeyBinding::new("tab", gpui::NoAction, Some("Tempest")),
        KeyBinding::new("shift-tab", gpui::NoAction, Some("Tempest")),
    ]);
    bindings
}

pub fn enabled(id: ActionId, context: &ActionContext, cx: &mut App) -> bool {
    id.spec()
        .enabled(context, cx.is_action_available(action(id).as_ref()))
}
