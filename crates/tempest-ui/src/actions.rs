//! Toolkit identities and bindings generated from the shared action table.
//! Behavior handlers are registered only by the item owning that behavior.
use crate::state::actions::{ActionContext, ActionId, action_table};
use crate::state::keymap::Keymap;
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction};
use std::rc::Rc;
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
gpui::actions!(system, [Minimize, Zoom]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WindowOperation {
    TitlebarDoubleClick,
    Minimize,
    Zoom,
}

#[cfg(test)]
pub(crate) struct ObserveWindowOperation(pub Box<dyn Fn(WindowOperation, gpui::AnyWindowHandle)>);

#[cfg(test)]
impl gpui::Global for ObserveWindowOperation {}

impl WindowOperation {
    pub(crate) fn defer(self, window: &gpui::Window, cx: &mut App) {
        window.defer(cx, move |window, _cx| {
            #[cfg(test)]
            if let Some(observe) = _cx.try_global::<ObserveWindowOperation>() {
                (observe.0)(self, window.window_handle());
                return;
            }

            match self {
                Self::TitlebarDoubleClick => {
                    #[cfg(target_os = "macos")]
                    handle_titlebar_double_click(window);
                }
                Self::Minimize => window.minimize_window(),
                Self::Zoom => window.zoom_window(),
            }
        });
    }
}

#[cfg(target_os = "macos")]
fn handle_titlebar_double_click(window: &gpui::Window) {
    use crate::state::titlebar::DoubleClick;

    match macos_titlebar_double_click() {
        DoubleClick::Delegate => window.titlebar_double_click(),
        DoubleClick::Minimize => window.minimize_window(),
    }
}

#[cfg(target_os = "macos")]
fn macos_titlebar_double_click() -> crate::state::titlebar::DoubleClick {
    use crate::state::titlebar::{legacy_string_is_true, resolve};
    use objc2_foundation::{NSNumber, NSString, NSUserDefaults};

    let defaults = NSUserDefaults::standardUserDefaults();
    let Some(settings) = defaults.persistentDomainForName(&NSString::from_str("NSGlobalDomain"))
    else {
        return resolve(None, None);
    };
    let action = settings
        .objectForKey(&NSString::from_str("AppleActionOnDoubleClick"))
        .and_then(|value| value.downcast::<NSString>().ok())
        .map(|value| value.to_string());
    let legacy_minimize = settings
        .objectForKey(&NSString::from_str("AppleMiniaturizeOnDoubleClick"))
        .and_then(|value| match value.downcast::<NSNumber>() {
            Ok(number) => Some(number.doubleValue() != 0.0),
            Err(value) => value
                .downcast::<NSString>()
                .ok()
                .map(|string| legacy_string_is_true(&string.to_string())),
        });
    resolve(action.as_deref(), legacy_minimize)
}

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
    let mut dock_bindings = Vec::new();
    let dock_context = Rc::new(KeyBindingContextPredicate::Identifier("Dock".into()));
    let outside_terminal = Rc::new(KeyBindingContextPredicate::Not(Box::new(
        KeyBindingContextPredicate::Identifier("Terminal".into()),
    )));
    for binding in &keymap.bindings {
        let keystroke = binding.keystroke();
        let load = |action, context| {
            KeyBinding::load(&keystroke, action, context, false, None, cx).map_err(|error| {
                ConfigError {
                    file: "keymap.json".into(),
                    line: binding.line,
                    column: binding.column,
                    message: error.to_string(),
                }
            })
        };
        // A complete NoAction cannot erase a pending prefix in GPUI's keymap.
        let context = (binding.keystrokes.len() > 1 && binding.terminal_passthrough().is_some())
            .then(|| outside_terminal.clone());
        bindings.push(load(action(binding.action), context)?);
        if matches!(
            binding.action,
            ActionId::Undo
                | ActionId::Redo
                | ActionId::Cut
                | ActionId::Copy
                | ActionId::Paste
                | ActionId::SelectAll
        ) {
            dock_bindings.push(load(Box::new(NoAction), Some(dock_context.clone()))?);
        }
    }
    bindings.extend(dock_bindings);
    for stroke in keymap.terminal_passthrough() {
        bindings.push(context_binding(
            stroke.keystroke(),
            Box::new(NoAction),
            "Terminal",
            cx,
        )?);
    }
    for (id, stroke, context) in keymap.context_defaults() {
        if matches!(
            id,
            ActionId::NewTerminalSession | ActionId::CloseTerminalSession
        ) {
            // If a session action is unavailable, keep the terminal key reserved.
            bindings.push(context_binding(
                stroke.keystroke(),
                Box::new(NoAction),
                context,
                cx,
            )?);
        }
        bindings.push(context_binding(
            stroke.keystroke(),
            action(id),
            context,
            cx,
        )?);
    }
    for context in ["CommitMessage", "FindField", "DockText"] {
        for binding in &keymap.bindings {
            if crate::state::keymap::COMMIT_MESSAGE_ACTIONS.contains(&binding.action) {
                bindings.push(context_binding(
                    binding.keystroke(),
                    action(binding.action),
                    context,
                    cx,
                )?);
            }
        }
    }
    Ok(bindings)
}

fn context_binding(
    key: String,
    action: Box<dyn Action>,
    context: &str,
    cx: &App,
) -> Result<KeyBinding, ConfigError> {
    let invalid = |message| ConfigError {
        file: "keymap.json".into(),
        line: 1,
        column: 1,
        message,
    };
    let predicate =
        KeyBindingContextPredicate::parse(context).map_err(|error| invalid(error.to_string()))?;
    KeyBinding::load(&key, action, Some(Rc::new(predicate)), false, None, cx)
        .map_err(|error| invalid(error.to_string()))
}

pub(crate) fn dock_blocks_keystroke(keystroke: &Keystroke, cx: &App) -> bool {
    blocks_keystroke(keystroke, "Dock", cx)
}

pub(crate) fn terminal_blocks_keystroke(keystroke: &Keystroke, cx: &App) -> bool {
    blocks_keystroke(keystroke, "Terminal", cx)
}

fn blocks_keystroke(keystroke: &Keystroke, context: &str, cx: &App) -> bool {
    cx.key_bindings().borrow().bindings().rev().any(|binding| {
        gpui::is_no_action(binding.action())
            && matches!(
                binding.predicate().as_deref(),
                Some(KeyBindingContextPredicate::Identifier(name)) if name.as_ref() == context
            )
            && binding.match_keystrokes(std::slice::from_ref(keystroke)) == Some(false)
    })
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
