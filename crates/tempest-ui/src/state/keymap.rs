//! Pure keymap resolution. Toolkit loading remains the caller's final validation step.
use super::actions::{ACTIONS, ALT, ActionId, CMD, CTRL, FN, SHIFT, Shortcut};
use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    pub keystrokes: Vec<Shortcut>,
    pub action: ActionId,
    /// Source position for a later toolkit-validation error (defaults use line 1).
    pub line: usize,
    pub column: usize,
}

impl Binding {
    pub fn terminal_passthrough(&self) -> Option<&Shortcut> {
        self.keystrokes.first().filter(|stroke| {
            stroke.modifiers & CMD == 0
                && !matches!(self.action, ActionId::Terminal | ActionId::HideToolWindow)
        })
    }

    pub fn keystroke(&self) -> String {
        self.keystrokes
            .iter()
            .map(Shortcut::keystroke)
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut previous_bare = false;
        for stroke in &self.keystrokes {
            let bare = stroke.modifiers == 0
                && matches!(
                    stroke.key.as_str(),
                    "shift" | "control" | "alt" | "platform" | "function"
                );
            if !text.is_empty() && !(previous_bare && bare) {
                text.push(' ');
            }
            text.push_str(&stroke.text());
            previous_bare = bare;
        }
        text
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Keymap {
    pub bindings: Vec<Binding>,
    find_replace_all_default: bool,
}

pub const EXTRA_DEFAULTS: &[(ActionId, Shortcut<&str>)] = &[
    (
        ActionId::MoveToLineStart,
        Shortcut {
            key: "home",
            modifiers: 0,
        },
    ),
    (
        ActionId::MoveToLineEnd,
        Shortcut {
            key: "end",
            modifiers: 0,
        },
    ),
    (
        ActionId::SelectToLineStart,
        Shortcut {
            key: "home",
            modifiers: SHIFT,
        },
    ),
    (
        ActionId::SelectToLineEnd,
        Shortcut {
            key: "end",
            modifiers: SHIFT,
        },
    ),
    (
        ActionId::DeleteLeft,
        Shortcut {
            key: "backspace",
            modifiers: SHIFT,
        },
    ),
    (
        ActionId::DeleteRight,
        Shortcut {
            key: "delete",
            modifiers: SHIFT,
        },
    ),
    (
        ActionId::DeleteWordLeft,
        Shortcut {
            key: "backspace",
            modifiers: ALT | SHIFT,
        },
    ),
    (
        ActionId::InsertNewline,
        Shortcut {
            key: "enter",
            modifiers: SHIFT,
        },
    ),
    (
        ActionId::QuickDefinition,
        Shortcut {
            key: "y",
            modifiers: CMD,
        },
    ),
    (
        ActionId::MoveToMatchingBracket,
        Shortcut {
            key: "m",
            modifiers: SHIFT | CMD,
        },
    ),
];

const FIND_REPLACE_ALL: (ActionId, Shortcut<&str>, &str) =
    contextual_with(ActionId::ReplaceAll, "enter", ALT | CMD, "Find");

pub const CONTEXT_DEFAULTS: &[(ActionId, Shortcut<&str>, &str)] = &[
    contextual(ActionId::NextDockTab, "}", "Dock"),
    contextual(ActionId::PreviousDockTab, "{", "Dock"),
    contextual(ActionId::TerminalCopy, "c", "Terminal"),
    contextual(ActionId::TerminalPaste, "v", "Terminal"),
    contextual(ActionId::TerminalSelectAll, "a", "Terminal"),
    contextual(ActionId::ClearTerminal, "k", "Terminal"),
    contextual(ActionId::NewTerminalSession, "t", "Terminal"),
    contextual(ActionId::CloseTerminalSession, "w", "Terminal"),
    contextual(ActionId::ExpandAllResults, "=", "FindResults"),
    contextual(ActionId::CollapseAllResults, "-", "FindResults"),
    (
        ActionId::NextOccurrence,
        Shortcut {
            key: "down",
            modifiers: ALT | CMD,
        },
        "FindResults",
    ),
    (
        ActionId::PreviousOccurrence,
        Shortcut {
            key: "up",
            modifiers: ALT | CMD,
        },
        "FindResults",
    ),
    contextual(ActionId::RerunFind, "r", "FindResults"),
    contextual(ActionId::CloseFindTab, "w", "FindResults"),
    (
        ActionId::NextFindTab,
        Shortcut {
            key: "right",
            modifiers: ALT | CMD,
        },
        "FindResults",
    ),
    (
        ActionId::PreviousFindTab,
        Shortcut {
            key: "left",
            modifiers: ALT | CMD,
        },
        "FindResults",
    ),
    contextual_with(ActionId::DebugStepOver, "f8", 0, "Debugging && !Terminal"),
    contextual_with(ActionId::DebugStepInto, "f7", 0, "Debugging && !Terminal"),
    contextual_with(
        ActionId::DebugStepOut,
        "f8",
        SHIFT,
        "Debugging && !Terminal",
    ),
    contextual_with(ActionId::DebugResume, "f9", 0, "Debugging && !Terminal"),
    contextual_with(
        ActionId::ResizeToolWindowLeft,
        "left",
        CTRL | ALT,
        "(Dock && !Terminal) || ProjectTree",
    ),
    contextual_with(
        ActionId::ResizeToolWindowRight,
        "right",
        CTRL | ALT,
        "(Dock && !Terminal) || ProjectTree",
    ),
    contextual_with(
        ActionId::ResizeToolWindowUp,
        "up",
        CTRL | ALT,
        "(Dock && !Terminal) || ProjectTree",
    ),
    contextual_with(
        ActionId::ResizeToolWindowDown,
        "down",
        CTRL | ALT,
        "(Dock && !Terminal) || ProjectTree",
    ),
    contextual_with(ActionId::SelectAllMatches, "enter", ALT, "Find"),
    contextual_with(ActionId::ToggleFindCaseSensitive, "c", ALT | CMD, "Find"),
    contextual_with(ActionId::MoveFile, "f6", 0, "ProjectTree"),
    contextual_with(ActionId::CopyFile, "f5", 0, "ProjectTree"),
    contextual_with(ActionId::Rename, "f6", SHIFT, "ProjectTree"),
    contextual_with(ActionId::ToggleFindInSelection, "l", ALT | CMD, "Find"),
    FIND_REPLACE_ALL,
    contextual_with(ActionId::OpenInOtherSplit, "enter", SHIFT, "ProjectTree"),
    contextual(ActionId::Generate, "n", "Tempest"),
    contextual_with(ActionId::SafeDelete, "delete", CMD, "ProjectTree"),
    contextual_with(ActionId::ToggleBookmark, "f3", 0, "ProjectTree"),
];

pub const COMMIT_MESSAGE_ACTIONS: &[ActionId] = &[
    ActionId::Paste,
    ActionId::Copy,
    ActionId::SelectAll,
    ActionId::Undo,
    ActionId::Redo,
    ActionId::Cut,
];

const fn contextual(
    id: ActionId,
    key: &'static str,
    context: &'static str,
) -> (ActionId, Shortcut<&'static str>, &'static str) {
    (
        id,
        Shortcut {
            key,
            modifiers: CMD,
        },
        context,
    )
}

const fn contextual_with(
    id: ActionId,
    key: &'static str,
    modifiers: u8,
    context: &'static str,
) -> (ActionId, Shortcut<&'static str>, &'static str) {
    (id, Shortcut { key, modifiers }, context)
}

impl Default for Keymap {
    fn default() -> Self {
        let shortcut = |id: ActionId| {
            id.spec()
                .shortcut
                .as_ref()
                .map(|shortcut| (id, std::slice::from_ref(shortcut)))
        };
        Self {
            bindings: EXTRA_DEFAULTS
                .iter()
                .map(|(action, shortcut)| (*action, std::slice::from_ref(shortcut)))
                .chain(
                    ACTIONS
                        .iter()
                        .map(|spec| spec.id)
                        .filter(|id| !AGENT_CHAT_ACTIONS.contains(id))
                        .filter_map(shortcut),
                )
                .chain(CHORD_DEFAULTS.iter().copied())
                .chain(AGENT_CHAT_ACTIONS.iter().copied().filter_map(shortcut))
                .map(|(action, strokes)| Binding {
                    keystrokes: strokes
                        .iter()
                        .map(|stroke| Shortcut {
                            key: stroke.key.to_owned(),
                            modifiers: stroke.modifiers,
                        })
                        .collect(),
                    action,
                    line: 1,
                    column: 1,
                })
                .collect(),
            find_replace_all_default: true,
        }
    }
}

impl Keymap {
    pub(crate) fn context_defaults(
        &self,
    ) -> impl Iterator<Item = (ActionId, Shortcut<&'static str>, &'static str)> + '_ {
        CONTEXT_DEFAULTS
            .iter()
            .copied()
            .filter(|entry| *entry != FIND_REPLACE_ALL || self.find_replace_all_default)
    }

    pub fn terminal_passthrough(&self) -> Vec<Shortcut> {
        let mut strokes = Vec::new();
        for stroke in self
            .bindings
            .iter()
            .filter_map(Binding::terminal_passthrough)
        {
            if !strokes.contains(stroke) {
                strokes.push(stroke.clone());
            }
        }
        strokes
    }

    pub fn effective_shortcut(&self, action: ActionId) -> Option<&Binding> {
        self.bindings
            .iter()
            .rev()
            .find(|binding| binding.action == action)
    }
}

#[cfg(test)]
#[test]
fn terminal_passthrough_covers_every_binding_without_command_except_the_exits() {
    let map = load(
        &Keymap::default(),
        Some(
            r#"
        [{"key":"ctrl-k ctrl-s", "action":"RecentFiles"},
         {"key":"cmd-j ctrl-k", "action":"GoToLine"}]
    "#,
        ),
    )
    .unwrap();
    let strokes = map.terminal_passthrough();
    for binding in &map.bindings {
        let first = &binding.keystrokes[0];
        let allowed = first.modifiers & CMD == 0
            && !matches!(
                binding.action,
                ActionId::Terminal | ActionId::HideToolWindow
            );
        assert_eq!(strokes.contains(first), allowed, "{binding:?}");
    }
    assert!(strokes.contains(&parse_stroke("ctrl-k").unwrap()));
    assert!(!strokes.contains(&parse_stroke("ctrl-s").unwrap()));
}

fn modifier(component: &str) -> Option<u8> {
    match component.to_ascii_lowercase().as_str() {
        "ctrl" => Some(CTRL),
        "alt" => Some(ALT),
        "shift" => Some(SHIFT),
        "cmd" | "super" | "win" | "secondary" => Some(CMD),
        "fn" => Some(FN),
        _ => None,
    }
}

// GPUI's parser accepts arbitrary names; restrict them to its emitted physical
// keys and single printable characters here, keeping state toolkit-independent.
fn known_key(key: &str) -> bool {
    key.chars().count() == 1
        || matches!(
            key,
            "space"
                | "tab"
                | "enter"
                | "backspace"
                | "delete"
                | "escape"
                | "left"
                | "right"
                | "up"
                | "down"
                | "pageup"
                | "pagedown"
                | "home"
                | "end"
                | "insert"
                | "back"
                | "forward"
                | "shift"
                | "control"
                | "alt"
                | "platform"
                | "function"
        )
        || key.strip_prefix('f').is_some_and(|number| {
            number
                .parse::<u8>()
                .is_ok_and(|n| (1..=35).contains(&n) && number == n.to_string())
        })
}

fn parse_stroke(source: &str) -> Option<Shortcut> {
    if source.is_empty() || source.chars().any(char::is_control) {
        return None;
    }
    let mut modifiers = 0;
    let mut key = source;
    loop {
        let (component, rest) = key
            .split_once('-')
            .map_or((key, None), |(a, b)| (a, Some(b)));
        let Some(flag) = modifier(component) else {
            break;
        };
        modifiers |= flag;
        if let Some(rest) = rest {
            if rest.is_empty() {
                return None;
            }
            key = rest;
        } else {
            // Modifier-only keys follow the toolkit's physical-key naming and priority.
            let (flag, name) = [
                (SHIFT, "shift"),
                (CTRL, "control"),
                (ALT, "alt"),
                (CMD, "platform"),
                (FN, "function"),
            ]
            .into_iter()
            .find(|(flag, _)| modifiers & flag != 0)?;
            return Some(Shortcut {
                key: name.to_owned(),
                modifiers: modifiers & !flag,
            });
        }
    }
    if key.is_empty() || key != "-" && key.contains('-') {
        return None;
    }
    if key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase() {
        modifiers |= SHIFT;
    }
    let key = key.to_ascii_lowercase();
    known_key(&key).then_some(Shortcut { key, modifiers })
}

fn parse_keys(source: &str) -> Option<Vec<Shortcut>> {
    let strokes = source
        .split_whitespace()
        .map(parse_stroke)
        .collect::<Option<Vec<_>>>()?;
    (!strokes.is_empty()).then_some(strokes)
}

/// Resolve each saved file over table defaults, publishing only a fully valid result.
/// A missing/deleted file restores defaults; an error never modifies `previous`.
pub fn load(_previous: &Keymap, source: Option<&str>) -> Result<Keymap, ConfigError> {
    let mut keymap = Keymap::default();
    let Some(source) = source else {
        return Ok(keymap);
    };
    let value = jsonc::parse("keymap.json", source)?;
    let error = |offset, message: String| ConfigError::at("keymap.json", source, offset, message);
    let array = value
        .as_array()
        .ok_or_else(|| error(value.start(), "Expected a keymap array".into()))?;
    for entry in &array.elements {
        let object = entry
            .as_object()
            .ok_or_else(|| error(entry.start(), "Expected a keymap entry object".into()))?;
        let (mut key, mut action) = (None, None);
        for property in &object.properties {
            let target = match property.name.as_str() {
                "key" => &mut key,
                "action" => &mut action,
                name => {
                    return Err(error(
                        property.start(),
                        format!("Unknown keymap field: {name}"),
                    ));
                }
            };
            if target.replace(&property.value).is_some() {
                return Err(error(
                    property.start(),
                    format!("Duplicate keymap field: {}", property.name.as_str()),
                ));
            }
        }
        let key = key.ok_or_else(|| error(entry.start(), "Missing keymap field: key".into()))?;
        let action =
            action.ok_or_else(|| error(entry.start(), "Missing keymap field: action".into()))?;
        let spelling = key
            .as_string_lit()
            .ok_or_else(|| error(key.start(), "key must be a keystroke string".into()))?;
        let keystrokes = parse_keys(&spelling.value).ok_or_else(|| {
            error(
                key.start(),
                format!("Unparsable keystroke: {}", spelling.value),
            )
        })?;
        let action = match action {
            Value::NullKeyword(_) => None,
            Value::StringLit(name) => {
                Some(ActionId::from_identifier(&name.value).ok_or_else(|| {
                    error(
                        action.start(),
                        format!("Unknown action identifier: {}", name.value),
                    )
                })?)
            }
            _ => {
                return Err(error(
                    action.start(),
                    "action must be an identifier string or null".into(),
                ));
            }
        };
        let shortcut = FIND_REPLACE_ALL.1;
        if action == Some(ActionId::ReplaceAll)
            || matches!(keystrokes.as_slice(), [stroke]
                if stroke.key == shortcut.key && stroke.modifiers == shortcut.modifiers)
        {
            keymap.find_replace_all_default = false;
        }
        keymap
            .bindings
            .retain(|binding| binding.keystrokes != keystrokes);
        if let Some(action) = action {
            let position = error(key.start(), String::new());
            keymap.bindings.push(Binding {
                keystrokes,
                action,
                line: position.line,
                column: position.column,
            });
        }
    }
    Ok(keymap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn resolve(source: &str) -> Keymap {
        load(&Keymap::default(), Some(source)).unwrap()
    }

    #[test]
    fn user_entry_adds_a_binding_and_keeps_the_default() {
        let defaults = Keymap::default();
        let custom = resolve(r#"[{"key":"cmd-j","action":"GoToFile"}]"#);
        assert_eq!(custom.bindings.len(), defaults.bindings.len() + 1);
        assert_eq!(
            &custom.bindings[..defaults.bindings.len()],
            defaults.bindings
        );
        let binding = custom.bindings.last().unwrap();
        assert_eq!(binding.action, ActionId::GoToFile);
        assert_eq!(binding.keystroke(), "cmd-j");
    }

    #[test]
    fn null_action_removes_the_default_binding_for_that_key() {
        let keymap = resolve(r#"[{"key":"cmd-p","action":null}]"#);
        assert!(
            Keymap::default()
                .bindings
                .iter()
                .any(|b| b.keystroke() == "cmd-p")
        );
        assert!(keymap.bindings.iter().all(|b| b.keystroke() != "cmd-p"));
        assert!(keymap.effective_shortcut(ActionId::GoToFile).is_none());
        let keymap =
            resolve(r#"[{"key":"cmd-p","action":"Save"},{"key":"super-p","action":null}]"#);
        assert!(keymap.bindings.iter().all(|b| b.keystroke() != "cmd-p"));
    }

    #[test]
    fn chord_keys_parse() {
        let keymap = resolve("[\n // chord\n {\"key\":\"cmd-k cmd-s\",\"action\":\"Save\",},\n]");
        let binding = keymap.effective_shortcut(ActionId::Save).unwrap();
        assert_eq!(binding.keystrokes.len(), 2);
        assert_eq!(binding.keystroke(), "cmd-k cmd-s");
        assert_eq!(binding.text(), "⌘K ⌘S");
        assert_eq!((binding.line, binding.column), (3, 9));
    }

    #[test]
    fn unknown_action_or_unparsable_key_rejects_the_file_with_its_line() {
        let previous = resolve(r#"[{"key":"cmd-j","action":"GoToFile"}]"#);
        let before = previous.clone();
        for (key, action, message) in [
            ("cmd-j", "Unknown", "Unknown action"),
            ("cmd-j", "Go to File…", "Unknown action"),
            ("cmd-foo-bar", "GoToFile", "Unparsable keystroke"),
            ("", "GoToFile", "Unparsable keystroke"),
            ("cmd-", "GoToFile", "Unparsable keystroke"),
            ("cmd-k bad-key", "GoToFile", "Unparsable keystroke"),
        ] {
            let source = format!(
                "[\n {{\"key\":\"cmd-p\",\"action\":null}},\n /* earlier entry must not apply */\n {{\"key\":\"{key}\",\"action\":\"{action}\"}}\n]"
            );
            let error = load(&previous, Some(&source)).unwrap_err();
            assert_eq!(error.file, "keymap.json");
            assert_eq!(error.line, 4);
            assert!(error.message.contains(message), "{error}");
            assert_eq!(previous, before);
        }
    }

    #[test]
    fn entry_with_a_context_field_rejects_the_file() {
        let error = load(
            &Keymap::default(),
            Some("[\n {\"key\":\"cmd-j\",\"action\":\"GoToFile\",\n \"context\":\"Editor\"}\n]"),
        )
        .unwrap_err();
        assert_eq!((error.line, error.column), (3, 2));
        assert!(error.message.contains("Unknown keymap field: context"));
    }

    #[test]
    fn effective_shortcut_of_an_action_is_its_last_binding() {
        let keymap =
            resolve(r#"[{"key":"cmd-j","action":"GoToFile"},{"key":"alt-j","action":"GoToFile"}]"#);
        assert_eq!(
            keymap
                .effective_shortcut(ActionId::GoToFile)
                .unwrap()
                .keystroke(),
            "alt-j"
        );
        assert_eq!(
            keymap
                .effective_shortcut(ActionId::GoToFile)
                .unwrap()
                .text(),
            "⌥J"
        );
        let keymap =
            resolve(r#"[{"key":"cmd-j","action":"GoToFile"},{"key":"cmd-j","action":"Save"}]"#);
        assert_eq!(
            keymap
                .effective_shortcut(ActionId::GoToFile)
                .unwrap()
                .keystroke(),
            "cmd-p"
        );
        assert_eq!(
            keymap
                .effective_shortcut(ActionId::Save)
                .unwrap()
                .keystroke(),
            "cmd-j"
        );
    }

    #[test]
    fn every_action_identifier_resolves_to_its_table_row() {
        let mut identifiers = HashSet::new();
        for spec in ACTIONS {
            assert!(identifiers.insert(spec.identifier));
            assert_eq!(ActionId::from_identifier(spec.identifier), Some(spec.id));
            assert!(std::ptr::eq(
                ActionId::from_identifier(spec.identifier).unwrap().spec(),
                spec
            ));
            let keymap = resolve(&format!(
                r#"[{{"key":"cmd-j","action":"{}"}}]"#,
                spec.identifier
            ));
            assert_eq!(keymap.bindings.last().unwrap().action, spec.id);
        }
        assert_eq!(
            ActionId::from_identifier("GoToFile"),
            Some(ActionId::GoToFile)
        );
        for unknown in [
            "Go to File…",
            "tempest::GoToFile",
            "gotoFile",
            "",
            "Unknown",
        ] {
            assert_eq!(ActionId::from_identifier(unknown), None);
        }
    }

    #[test]
    fn shipped_bindings_are_unique_within_each_context() {
        let keymap = Keymap::default();
        let mut keys = HashSet::new();
        for binding in &keymap.bindings {
            let key = binding.keystroke();
            assert!(keys.insert(key.clone()), "{:?}: {key}", binding.action);
        }
        let mut contextual = HashSet::new();
        for (action, shortcut, context) in CONTEXT_DEFAULTS {
            assert!(
                contextual.insert((shortcut, context)),
                "{action:?}: {shortcut:?} in {context}"
            );
        }
    }

    #[test]
    fn malformed_entries_reject_the_whole_file() {
        for source in [
            "",
            "{}",
            "[null]",
            "[3]",
            r#"[{}]"#,
            r#"[{"key":"cmd-j"}]"#,
            r#"[{"action":"Save"}]"#,
            r#"[{"key":null,"action":"Save"}]"#,
            r#"[{"key":"cmd-j","action":false}]"#,
            r#"[{"key":"cmd-j","action":"Save","extra":1}]"#,
            r#"[{"key":"cmd-j","key":"cmd-k","action":"Save"}]"#,
            r#"[{"key":"cmd-j","action":null,"action":"Save"}]"#,
        ] {
            assert!(load(&Keymap::default(), Some(source)).is_err(), "{source}");
        }
        let previous = resolve(r#"[{"key":"cmd-p","action":null}]"#);
        assert_eq!(load(&previous, None).unwrap(), Keymap::default());
        assert_eq!(resolve("[]"), Keymap::default());
    }

    #[test]
    fn normalized_keys_share_one_binding_and_owned_storage() {
        let source = String::from(
            r#"[{"key":"SUPER-Shift-P","action":null},{"key":"cmd-P","action":"Save"}]"#,
        );
        let keymap = resolve(&source);
        drop(source);
        assert_eq!(
            keymap
                .bindings
                .iter()
                .filter(|b| b.keystroke() == "shift-cmd-p")
                .count(),
            1
        );
        let binding = keymap.effective_shortcut(ActionId::Save).unwrap();
        assert_eq!(binding.keystroke(), "shift-cmd-p");
        assert_eq!(binding.text(), "⇧⌘P");
        for (source, expected) in [
            ("cmd--", "cmd--"),
            ("ctrl-shift-tab", "ctrl-shift-tab"),
            ("secondary-j", "cmd-j"),
            ("fn-left", "fn-left"),
            ("ctrl", "control"),
        ] {
            let strokes = parse_keys(source).unwrap();
            assert_eq!(strokes[0].keystroke(), expected);
        }
    }

    #[test]
    fn unbinding_a_default_then_rebinding_the_same_key_keeps_one_binding() {
        let keymap =
            resolve(r#"[{"key":"cmd-p","action":null},{"key":"cmd-p","action":"CommandPalette"}]"#);
        let on_key: Vec<_> = keymap
            .bindings
            .iter()
            .filter(|b| b.keystroke() == "cmd-p")
            .collect();
        assert_eq!(on_key.len(), 1);
        assert_eq!(on_key[0].action, ActionId::CommandPalette);
        assert!(keymap.effective_shortcut(ActionId::GoToFile).is_none());
        // The reverse order ends unbound: the last entry for a key wins.
        let keymap =
            resolve(r#"[{"key":"cmd-p","action":"CommandPalette"},{"key":"cmd-p","action":null}]"#);
        assert!(keymap.bindings.iter().all(|b| b.keystroke() != "cmd-p"));
    }

    #[test]
    fn rebinding_a_default_key_takes_it_from_its_default_action() {
        let keymap = resolve(r#"[{"key":"cmd-s","action":"CommandPalette"}]"#);
        assert!(keymap.effective_shortcut(ActionId::Save).is_none());
        assert_eq!(
            keymap
                .effective_shortcut(ActionId::CommandPalette)
                .unwrap()
                .keystroke(),
            "cmd-s"
        );
    }

    #[test]
    fn unknown_key_names_reject_the_whole_file() {
        let previous = resolve(r#"[{"key":"cmd-j","action":"Save"}]"#);
        let before = previous.clone();
        for key in [
            "cmd+j",
            "cmd-notakey",
            "cmd-f36",
            "cmd-unknown",
            "cmd-k cmd-notakey",
        ] {
            let source =
                format!(r#"[{{"key":"cmd-j","action":null}},{{"key":"{key}","action":"Save"}}]"#);
            assert!(load(&previous, Some(&source)).is_err(), "{key}");
            assert_eq!(previous, before);
        }
        for key in [
            "cmd-+",
            "cmd-é",
            "cmd-f1",
            "cmd-f35",
            "ctrl-shift-tab",
            "cmd-enter",
            "alt-pageup",
            "cmd--",
        ] {
            let source = format!(r#"[{{"key":"{key}","action":"Save"}}]"#);
            assert!(load(&previous, Some(&source)).is_ok(), "{key}");
        }
    }

    #[test]
    fn misspelled_modifiers_and_stray_separators_are_unparsable() {
        for key in ["cmd-shfit-p", "cmd--p", "-p", "cmd- p", "cmd-\tp", " "] {
            let source = format!(r#"[{{"key":"{key}","action":"Save"}}]"#);
            assert!(load(&Keymap::default(), Some(&source)).is_err(), "{key}");
        }
    }

    #[test]
    fn bom_keymap_applies_and_keeps_validation_positions() {
        let source = "\u{feff}[{\"key\":\"cmd-j\",\"action\":\"Save\"}]";
        assert_eq!(
            resolve(source)
                .effective_shortcut(ActionId::Save)
                .unwrap()
                .keystroke(),
            "cmd-j"
        );
        let error = load(
            &Keymap::default(),
            Some("\u{feff}[\r\n {\"key\":\"cmd-notakey\",\"action\":\"Save\"}]"),
        )
        .unwrap_err();
        assert_eq!((error.line, error.column), (2, 9));
        assert!(error.message.contains("Unparsable keystroke"));
    }

    #[test]
    fn byte_order_mark_and_crlf_keymap_file() {
        let error = load(
            &Keymap::default(),
            Some("[\r\n // c\r\n {\"key\":\"cmd-j\",\"action\":\"Nope\"},\r\n]"),
        )
        .unwrap_err();
        assert_eq!(error.line, 3);
    }
}

#[cfg(test)]
#[test]
fn effective_shortcut_of_an_action_with_an_extra_is_its_table_default() {
    let keymap = Keymap::default();
    for (id, _) in EXTRA_DEFAULTS {
        assert_eq!(
            keymap.effective_shortcut(*id).unwrap().keystroke(),
            id.spec().shortcut.unwrap().keystroke()
        );
    }
}

#[cfg(test)]
#[test]
fn find_results_defaults_carry_their_own_modifiers() {
    for (id, key, modifiers) in [
        (ActionId::ExpandAllResults, "=", CMD),
        (ActionId::CollapseAllResults, "-", CMD),
        (ActionId::NextOccurrence, "down", ALT | CMD),
        (ActionId::PreviousOccurrence, "up", ALT | CMD),
        (ActionId::RerunFind, "r", CMD),
        (ActionId::CloseFindTab, "w", CMD),
        (ActionId::NextFindTab, "right", ALT | CMD),
        (ActionId::PreviousFindTab, "left", ALT | CMD),
    ] {
        assert_eq!(
            CONTEXT_DEFAULTS.iter().find(|(action, _, _)| *action == id),
            Some(&(id, Shortcut { key, modifiers }, "FindResults"))
        );
    }
}

#[cfg(test)]
#[test]
fn find_tab_shortcuts_do_not_overlap_other_defaults() {
    let keymap = Keymap::default();
    for (action, shortcut, _) in CONTEXT_DEFAULTS.iter().filter(|(action, _, _)| {
        matches!(action, ActionId::NextFindTab | ActionId::PreviousFindTab)
    }) {
        let key = shortcut.keystroke();
        assert!(
            !keymap
                .bindings
                .iter()
                .any(|binding| binding.keystrokes[0].keystroke() == key)
        );
        assert!(
            !CONTEXT_DEFAULTS
                .iter()
                .any(|(other, stroke, _)| { other != action && stroke.keystroke() == key })
        );
    }
}

#[cfg(test)]
#[test]
fn the_default_keymap_binds_shift_shift_to_search_everywhere() {
    let keymap = Keymap::default();
    let binding = keymap
        .effective_shortcut(ActionId::SearchEverywhere)
        .unwrap();
    assert_eq!(binding.keystroke(), "shift shift");
    assert_eq!(binding.keystrokes, parse_keys("shift shift").unwrap());
}

#[cfg(test)]
#[test]
fn the_search_everywhere_chord_label_is_two_shift_glyphs() {
    assert_eq!(
        Keymap::default()
            .effective_shortcut(ActionId::SearchEverywhere)
            .unwrap()
            .text(),
        "⇧⇧"
    );
}

#[cfg(test)]
#[test]
fn a_user_entry_can_remove_or_rebind_the_search_everywhere_chord() {
    let defaults = Keymap::default();
    let removed = load(&defaults, Some(r#"[{"key":"shift shift","action":null}]"#)).unwrap();
    assert!(
        removed
            .effective_shortcut(ActionId::SearchEverywhere)
            .is_none()
    );
    let rebound = load(
        &defaults,
        Some(r#"[{"key":"shift shift","action":null},{"key":"cmd-k cmd-e","action":"SearchEverywhere"}]"#),
    ).unwrap();
    let binding = rebound
        .effective_shortcut(ActionId::SearchEverywhere)
        .unwrap();
    assert_eq!(binding.keystroke(), "cmd-k cmd-e");
    assert_eq!(binding.text(), "⌘K ⌘E");
}

pub const CHORD_DEFAULTS: &[(ActionId, &[Shortcut<&str>])] = &[(
    ActionId::SearchEverywhere,
    &[Shortcut {
        key: "shift",
        modifiers: 0,
    }; 2],
)];

const AGENT_CHAT_ACTIONS: &[ActionId] =
    &[ActionId::AskAgentAboutSelection, ActionId::AgentsSettings];

#[cfg(test)]
#[test]
fn debugging_defaults_carry_their_own_modifiers() {
    let debugging = CONTEXT_DEFAULTS
        .iter()
        .filter(|(_, _, context)| context.contains("Debugging"))
        .map(|(id, shortcut, context)| (*id, shortcut.keystroke(), *context))
        .collect::<Vec<_>>();
    assert_eq!(
        debugging,
        [
            (
                ActionId::DebugStepOver,
                "f8".into(),
                "Debugging && !Terminal"
            ),
            (
                ActionId::DebugStepInto,
                "f7".into(),
                "Debugging && !Terminal"
            ),
            (
                ActionId::DebugStepOut,
                "shift-f8".into(),
                "Debugging && !Terminal"
            ),
            (ActionId::DebugResume, "f9".into(), "Debugging && !Terminal"),
        ]
    );
}

#[test]
fn dock_actions_can_be_bound_and_arrows_have_dock_contexts() {
    let map = load(
        &Keymap::default(),
        Some(
            r#"[{"key":"cmd-ctrl-h","action":"HideAllToolWindows"},
                {"key":"cmd-ctrl-j","action":"JumpToLastToolWindow"}]"#,
        ),
    )
    .unwrap();
    for (id, key) in [
        (ActionId::HideAllToolWindows, "ctrl-cmd-h"),
        (ActionId::JumpToLastToolWindow, "ctrl-cmd-j"),
    ] {
        assert!(Keymap::default().effective_shortcut(id).is_none());
        assert_eq!(map.effective_shortcut(id).unwrap().keystroke(), key);
    }
    for (id, key, project_tree) in [
        (ActionId::ResizeToolWindowLeft, "left", true),
        (ActionId::ResizeToolWindowRight, "right", true),
        (ActionId::ResizeToolWindowUp, "up", true),
        (ActionId::ResizeToolWindowDown, "down", true),
    ] {
        assert!(CONTEXT_DEFAULTS.iter().any(|(action, shortcut, context)| {
            *action == id
                && shortcut.key == key
                && shortcut.modifiers == CTRL | ALT
                && context.contains("!Terminal")
                && context.contains("ProjectTree") == project_tree
        }));
    }
}

#[cfg(test)]
#[test]
fn find_context_owns_alt_enter_and_case_while_ctrl_cmd_g_is_global() {
    let scoped: Vec<_> = CONTEXT_DEFAULTS
        .iter()
        .filter(|(_, _, context)| *context == "Find")
        .map(|(id, stroke, _)| (*id, stroke.keystroke()))
        .collect();
    assert_eq!(
        scoped,
        [
            (ActionId::SelectAllMatches, "alt-enter".into()),
            (ActionId::ToggleFindCaseSensitive, "alt-cmd-c".into()),
            (ActionId::ToggleFindInSelection, "alt-cmd-l".into()),
            (ActionId::ReplaceAll, "alt-cmd-enter".into()),
        ]
    );
    let defaults = Keymap::default();
    assert_eq!(
        defaults
            .effective_shortcut(ActionId::SelectAllMatches)
            .unwrap()
            .keystroke(),
        "ctrl-cmd-g"
    );
    assert_eq!(
        defaults
            .effective_shortcut(ActionId::ShowContextActions)
            .unwrap()
            .keystroke(),
        "alt-enter"
    );
    assert!(
        defaults
            .effective_shortcut(ActionId::ToggleFindCaseSensitive)
            .is_none()
    );
}

#[cfg(test)]
#[test]
fn alt_tab_is_passed_through_in_the_terminal() {
    let strokes = Keymap::default().terminal_passthrough();
    assert!(strokes.iter().any(|stroke| stroke.keystroke() == "alt-tab"));
    assert!(
        strokes
            .iter()
            .any(|stroke| stroke.keystroke() == "alt-shift-tab")
    );
}

#[cfg(test)]
#[test]
fn ctrl_v_opens_vcs_operations_and_passes_through_in_the_terminal() {
    let keymap = Keymap::default();
    let binding = keymap.effective_shortcut(ActionId::VcsOperations).unwrap();
    assert_eq!(binding.keystroke(), "ctrl-v");
    assert!(
        keymap
            .terminal_passthrough()
            .iter()
            .any(|stroke| { stroke.keystroke() == binding.keystroke() })
    );
}

#[cfg(test)]
#[test]
fn bookmark_keymap_binds_picker_list_and_digit_jumps() {
    let map = Keymap::default();
    for (id, key) in [
        (ActionId::ToggleBookmarkWithMnemonic, "alt-f3"),
        (ActionId::ShowBookmarks, "cmd-f3"),
    ] {
        assert_eq!(map.effective_shortcut(id).unwrap().keystroke(), key);
    }
    let passthrough = map.terminal_passthrough();
    for digit in '0'..='9' {
        let id = ActionId::from_identifier(&format!("JumpToBookmark{digit}")).unwrap();
        let key = format!("ctrl-{digit}");
        assert_eq!(map.effective_shortcut(id).unwrap().keystroke(), key);
        assert!(passthrough.iter().any(|stroke| stroke.keystroke() == key));
    }
}

#[cfg(test)]
#[test]
fn navigation_bar_keymap_allows_the_document_start_shortcut_to_be_rebound() {
    let defaults = Keymap::default();
    let jump = ActionId::JumpToNavigationBar;
    let start = ActionId::MoveToDocumentStart;
    assert_eq!(
        defaults.effective_shortcut(jump).unwrap().keystroke(),
        "alt-home"
    );
    assert_eq!(
        defaults.effective_shortcut(start).unwrap().keystroke(),
        "cmd-up"
    );

    let custom = load(
        &defaults,
        Some(r#"[{"key":"cmd-up","action":"JumpToNavigationBar"}]"#),
    )
    .unwrap();
    assert_eq!(
        custom.effective_shortcut(jump).unwrap().keystroke(),
        "cmd-up"
    );
    assert!(custom.effective_shortcut(start).is_none());
}
