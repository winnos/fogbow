//! Toolkit identities and bindings generated from the shared action table.
//! Behavior handlers are registered only by the item owning that behavior.
use crate::state::actions::{ActionContext, ActionId, action_table};
use crate::state::keymap::Keymap;
use gpui::{Action, App, KeyBinding};
use tempest_project::jsonc::ConfigError;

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
    loaded_bindings(&Keymap::default(), cx).expect("fixed default keymap")
}

pub fn enabled(id: ActionId, context: &ActionContext, cx: &mut App) -> bool {
    id.spec()
        .enabled(context, cx.is_action_available(action(id).as_ref()))
}

struct RuntimeKeymap {
    base: Vec<KeyBinding>,
    effective: Keymap,
    error: Option<ConfigError>,
    refresh_menus: fn(&mut App),
}
impl gpui::Global for RuntimeKeymap {}

/// Call once, after component and system bindings, before binding any Tempest keys.
pub fn install_keymap(
    keymap: Result<Keymap, ConfigError>,
    refresh_menus: fn(&mut App),
    cx: &mut App,
) {
    let base = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.set_global(RuntimeKeymap {
        base,
        effective: Keymap::default(),
        error: None,
        refresh_menus,
    });
    // Defaults are the previous configuration when startup validation fails.
    if reload_keymap(keymap, cx).is_err() {
        cx.bind_keys(key_bindings(cx));
        refresh_menus(cx);
    }
}

pub fn effective_keymap(cx: &App) -> std::borrow::Cow<'_, Keymap> {
    cx.try_global::<RuntimeKeymap>().map_or_else(
        || std::borrow::Cow::Owned(Keymap::default()),
        |runtime| std::borrow::Cow::Borrowed(&runtime.effective),
    )
}

pub fn keymap_error(cx: &App) -> Option<ConfigError> {
    cx.try_global::<RuntimeKeymap>()
        .and_then(|runtime| runtime.error.clone())
}

fn loaded_bindings(keymap: &Keymap, cx: &App) -> Result<Vec<KeyBinding>, ConfigError> {
    // Later bindings at equal depth win. Keep these before the keymap so Tab
    // can run Indent while NoAction still suppresses Root focus cycling.
    let mut bindings = vec![
        KeyBinding::new("tab", gpui::NoAction, Some("Tempest")),
        KeyBinding::new("shift-tab", gpui::NoAction, Some("Tempest")),
    ];
    bindings.extend(
        keymap
            .bindings
            .iter()
            .map(|binding| {
                KeyBinding::load(
                    &binding.keystroke(),
                    action(binding.action),
                    None,
                    false,
                    None,
                    cx,
                )
                .map_err(|error| ConfigError {
                    file: "keymap.json".into(),
                    line: binding.line,
                    column: binding.column,
                    message: error.to_string(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
    );
    Ok(bindings)
}

pub fn reload_keymap(result: Result<Keymap, ConfigError>, cx: &mut App) -> Result<(), ConfigError> {
    let result = result.and_then(|keymap| loaded_bindings(&keymap, cx).map(|keys| (keymap, keys)));
    match result {
        Ok((keymap, bindings)) => {
            // The snapshot restores component and OS bindings; init must never run again.
            if let Some(runtime) = cx.try_global::<RuntimeKeymap>() {
                let base = runtime.base.clone();
                let refresh = runtime.refresh_menus;
                cx.clear_key_bindings();
                cx.bind_keys(base);
                cx.bind_keys(bindings);
                let runtime = cx.global_mut::<RuntimeKeymap>();
                runtime.effective = keymap;
                runtime.error = None;
                refresh(cx);
            }
            Ok(())
        }
        Err(error) => {
            if cx.has_global::<RuntimeKeymap>() {
                cx.global_mut::<RuntimeKeymap>().error = Some(error.clone());
            }
            Err(error)
        }
    }
}
