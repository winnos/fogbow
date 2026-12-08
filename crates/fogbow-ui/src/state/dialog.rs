//! Modal content and keyboard decisions shared by every dialog surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ok,
    Save,
    DontSave,
    Cancel,
    Trust,
    DontTrust,
    Reload,
    Overwrite,
    SaveAll,
    TrustRepository,
    DontTrustRepository,
    Rollback,
    MarkResolved,
    DeleteBranch,
    ForceDeleteBranch,
    UpdateProject,
    ResolveConflicts,
    OpenCloned,
    ReplayRefactor,
    ReplayRefactorOthers,
    DropStash,
    DeleteAnyway,
    ViewUsages,
    ToggleTextOccurrences,
}
#[derive(Debug, Clone)]
pub struct Button {
    pub choice: Choice,
    pub title: &'static str,
    pub primary: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Standard,
    TrashPrompt,
    TrashBusy,
    SafeDelete {
        text_occurrences: bool,
        checkbox: bool,
    },
}
#[derive(Debug, Clone)]
pub struct Dialog {
    pub kind: Kind,
    pub busy: bool,
    pub close_after_save: bool,
    pub glyph: &'static str,
    pub title: String,
    pub path: Option<String>,
    pub body: String,
    pub buttons: Vec<Button>,
    pub focused: usize,
    pub document: Option<super::documents::DocumentId>,
}
impl Dialog {
    pub fn trust(path: String) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: false,
            glyph: "icons/shield-check.svg",
            title: "Trust this folder?".into(),
            path: Some(path),
            body: "Trusting this folder lets Fogbow run project tools, including language servers, linters, formatters, scripts, and tests. These tools can execute project code. Git can also use the repository’s configuration and run its hooks when you use Git features.\n\nOnly trust folders whose code you would run yourself. Without trust you can keep editing, and some language tools installed outside this folder can still run.".into(),
            buttons: vec![
                Button { choice: Choice::DontTrust, title: "Don't Trust", primary: false },
                Button { choice: Choice::Trust, title: "Trust", primary: true },
            ],
            focused: 0,
            document: None,
        }
    }
    pub fn trust_repository(path: String) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: false,
            glyph: "icons/shield-check.svg",
            title: "Trust this repository?".into(),
            body: format!(
                "This repository contains the folder you opened. Trusting it lets Git run its hooks and use its configuration. This also trusts {path} as a project folder."
            ),
            path: Some(path),
            buttons: vec![
                Button {
                    choice: Choice::DontTrustRepository,
                    title: "Don't Trust",
                    primary: false,
                },
                Button {
                    choice: Choice::TrustRepository,
                    title: "Trust",
                    primary: true,
                },
            ],
            focused: 0,
            document: None,
        }
    }
    pub fn is_repository_trust(&self) -> bool {
        self.buttons
            .first()
            .is_some_and(|b| b.choice == Choice::DontTrustRepository)
    }
    pub fn is_trust(&self) -> bool {
        self.buttons
            .first()
            .is_some_and(|b| b.choice == Choice::DontTrust)
    }
    pub fn is_branch_delete(&self) -> bool {
        self.buttons.iter().any(|button| {
            matches!(
                button.choice,
                Choice::DeleteBranch | Choice::ForceDeleteBranch
            )
        })
    }
    fn has_sync_action(&self) -> bool {
        self.buttons.iter().any(|button| {
            matches!(
                button.choice,
                Choice::UpdateProject | Choice::ResolveConflicts
            )
        })
    }
    fn is_mark_resolved(&self) -> bool {
        self.buttons
            .iter()
            .any(|button| button.choice == Choice::MarkResolved)
    }
    pub fn notice(title: String, body: String) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: false,
            glyph: "icons/info.svg",
            title,
            path: None,
            body,
            buttons: vec![Button {
                choice: Choice::Ok,
                title: "OK",
                primary: true,
            }],
            focused: 0,
            document: None,
        }
    }
    pub fn about(title: String, body: String) -> Self {
        Self {
            glyph: super::BRAND_MARK_PATH,
            ..Self::notice(title, body)
        }
    }
    pub fn dirty(id: super::documents::DocumentId, name: &str, path: String) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: false,
            glyph: "icons/save.svg",
            title: format!("Save changes to \"{name}\"?"),
            path: Some(path),
            body: "Your changes will be lost if you don't save them.".into(),
            buttons: vec![
                Button {
                    choice: Choice::DontSave,
                    title: "Don't Save",
                    primary: false,
                },
                Button {
                    choice: Choice::Cancel,
                    title: "Cancel",
                    primary: false,
                },
                Button {
                    choice: Choice::Save,
                    title: "Save",
                    primary: true,
                },
            ],
            focused: 2,
            document: Some(id),
        }
    }
    pub fn unsaved(count: usize) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: false,
            glyph: "icons/save.svg",
            title: format!(
                "You have {count} unsaved file{}",
                if count == 1 { "" } else { "s" }
            ),
            path: None,
            body: "Your changes will be lost if you don't save them.".into(),
            buttons: vec![
                Button {
                    choice: Choice::DontSave,
                    title: "Don't Save",
                    primary: false,
                },
                Button {
                    choice: Choice::Cancel,
                    title: "Cancel",
                    primary: false,
                },
                Button {
                    choice: Choice::SaveAll,
                    title: "Save All",
                    primary: true,
                },
            ],
            focused: 2,
            document: None,
        }
    }
    pub fn is_unsaved(&self) -> bool {
        self.buttons
            .last()
            .is_some_and(|b| b.choice == Choice::SaveAll)
    }
    pub fn conflict(
        id: super::documents::DocumentId,
        name: &str,
        path: String,
        close: bool,
    ) -> Self {
        Self {
            kind: Kind::Standard,
            busy: false,
            close_after_save: close,
            glyph: "icons/shield-exclamation-point.svg",
            title: format!("\"{name}\" changed on disk"),
            path: Some(path),
            body: "Reload the disk version, or overwrite it with your changes.".into(),
            buttons: vec![
                Button {
                    choice: Choice::Reload,
                    title: "Reload",
                    primary: false,
                },
                Button {
                    choice: Choice::Overwrite,
                    title: "Overwrite",
                    primary: true,
                },
            ],
            focused: 1,
            document: Some(id),
        }
    }
    pub fn is_conflict(&self) -> bool {
        self.buttons
            .first()
            .is_some_and(|b| b.choice == Choice::Reload)
    }
    pub fn key(&mut self, key: &str, command: bool, shift: bool) -> Option<Choice> {
        if self.busy {
            return None;
        }
        if let Kind::SafeDelete { checkbox, .. } = self.kind {
            return match key {
                "escape" => Some(Choice::Cancel),
                "enter" | "space" if self.focused < self.buttons.len() => {
                    Some(self.buttons[self.focused].choice)
                }
                "enter" | "space" if checkbox && self.focused == self.buttons.len() => {
                    Some(Choice::ToggleTextOccurrences)
                }
                "tab" => {
                    let count = self.buttons.len() + usize::from(checkbox);
                    self.focused = (self.focused + if shift { count - 1 } else { 1 }) % count;
                    None
                }
                _ => None,
            };
        }
        match key {
            "escape" => Some(if self.is_trust() {
                Choice::DontTrust
            } else if self.is_repository_trust() {
                Choice::DontTrustRepository
            } else if self.has_refactor_choice()
                || self.document.is_some()
                || self.is_unsaved()
                || self.is_branch_delete()
                || self.is_stash_drop()
            {
                Choice::Cancel
            } else {
                Choice::Ok
            }),
            "enter" => Some(if self.is_unsaved() {
                Choice::SaveAll
            } else if self.is_conflict() {
                Choice::Overwrite
            } else if self.is_trust()
                || self.is_repository_trust()
                || self.is_branch_delete()
                || self.has_sync_action()
                || self.is_clone_result()
                || self.is_mark_resolved()
                || self.has_refactor_choice()
                || self.is_stash_drop()
            {
                self.buttons[self.focused].choice
            } else if self.document.is_some() {
                Choice::Save
            } else {
                Choice::Ok
            }),
            "space" => Some(self.buttons[self.focused].choice),
            "d" if command
                && (self.document.is_some() || self.is_unsaved())
                && !self.is_conflict()
                && !self.is_mark_resolved() =>
            {
                Some(Choice::DontSave)
            }
            "tab" => {
                self.focused = (self.focused
                    + self.buttons.len()
                    + if shift { self.buttons.len() - 1 } else { 1 })
                    % self.buttons.len();
                None
            }
            _ => None,
        }
    }

    pub fn open_cloned(path: &std::path::Path) -> Self {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let mut dialog = Self::notice(format!("Open {name} now?"), String::new());
        dialog.path = Some(path.display().to_string());
        dialog.buttons = vec![
            Button {
                choice: Choice::Cancel,
                title: "Not Now",
                primary: false,
            },
            Button {
                choice: Choice::OpenCloned,
                title: "Open",
                primary: true,
            },
        ];
        dialog.focused = 1;
        dialog
    }

    pub fn is_clone_result(&self) -> bool {
        self.buttons
            .last()
            .is_some_and(|button| button.choice == Choice::OpenCloned)
    }
}

impl Dialog {
    pub fn refactor_history(
        title: String,
        action: &'static str,
        conflicts: Option<String>,
    ) -> Self {
        match conflicts {
            Some(body) => Self::refactor_choice(title, body, Choice::ReplayRefactorOthers, action),
            None => Self::refactor_choice(title, String::new(), Choice::ReplayRefactor, action),
        }
    }

    fn refactor_choice(title: String, body: String, choice: Choice, button: &'static str) -> Self {
        let mut dialog = Self::notice(title, body);
        dialog.buttons = vec![
            Button {
                choice: Choice::Cancel,
                title: "Cancel",
                primary: false,
            },
            Button {
                choice,
                title: button,
                primary: true,
            },
        ];
        dialog
    }

    pub(crate) fn has_refactor_choice(&self) -> bool {
        self.buttons.last().is_some_and(|button| {
            matches!(
                button.choice,
                Choice::ReplayRefactor | Choice::ReplayRefactorOthers
            )
        })
    }
}
impl Dialog {
    pub fn drop_stash(label: &str) -> Self {
        let mut dialog = Self::notice(
            "Drop this stash?".into(),
            "This removes the stash from the stack.".into(),
        );
        dialog.path = Some(label.into());
        dialog.buttons = vec![
            Button {
                choice: Choice::Cancel,
                title: "Cancel",
                primary: false,
            },
            Button {
                choice: Choice::DropStash,
                title: "Drop Stash",
                primary: true,
            },
        ];
        dialog
    }

    pub fn is_stash_drop(&self) -> bool {
        self.buttons
            .last()
            .is_some_and(|button| button.choice == Choice::DropStash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsaved_title_uses_singular_for_one_file() {
        assert_eq!(Dialog::unsaved(1).title, "You have 1 unsaved file");
        assert_eq!(Dialog::unsaved(2).title, "You have 2 unsaved files");
    }
    #[test]
    fn quit_dialog_return_escape_and_cmd_d() {
        let mut dialog = Dialog::unsaved(2);
        assert_eq!(dialog.buttons[dialog.focused].choice, Choice::SaveAll);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::SaveAll));
        assert_eq!(dialog.key("escape", false, false), Some(Choice::Cancel));
        assert_eq!(dialog.key("d", true, false), Some(Choice::DontSave));
        dialog.key("tab", false, false);
        assert_eq!(dialog.key("space", false, false), Some(Choice::DontSave));
        assert_eq!(dialog.key("enter", false, false), Some(Choice::SaveAll));
        dialog.busy = true;
        assert_eq!(dialog.key("d", true, false), None);
    }
    #[test]
    fn conflict_keys_cannot_discard_or_bypass_a_busy_operation() {
        let mut dialog = Dialog::conflict(7, "a.ts", "src/a.ts".into(), true);
        assert_eq!(dialog.key("d", true, false), None);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Overwrite));
        dialog.key("tab", false, false);
        assert_eq!(dialog.key("space", false, false), Some(Choice::Reload));
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Overwrite));
        assert_eq!(dialog.key("escape", false, false), Some(Choice::Cancel));
        dialog.busy = true;
        assert_eq!(dialog.key("enter", false, false), None);
        assert_eq!(dialog.key("escape", false, false), None);
    }
    #[test]
    fn mark_resolved_prompt_keys_never_discard() {
        let mut dialog = Dialog::notice("Mark resolved?".into(), String::new());
        dialog.document = Some(7);
        dialog.buttons = vec![
            Button {
                choice: Choice::Cancel,
                title: "Cancel",
                primary: false,
            },
            Button {
                choice: Choice::MarkResolved,
                title: "Mark Resolved",
                primary: true,
            },
        ];
        assert_eq!(dialog.key("d", true, false), None);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Cancel));
        dialog.key("tab", false, false);
        assert_eq!(
            dialog.key("enter", false, false),
            Some(Choice::MarkResolved)
        );
        assert_eq!(dialog.key("escape", false, false), Some(Choice::Cancel));
    }
    #[test]
    fn trust_dialog_initial_focus_is_dont_trust() {
        let dialog = Dialog::trust("/Dự án thử".into());
        assert_eq!(dialog.buttons[dialog.focused].choice, Choice::DontTrust);
        assert_eq!(
            dialog
                .buttons
                .iter()
                .filter(|button| button.primary)
                .count(),
            1
        );
        assert_eq!(dialog.glyph, "icons/shield-check.svg");
    }
    #[test]
    fn return_on_trust_dialog_activates_only_the_focused_button() {
        let mut dialog = Dialog::trust("/project".into());
        assert_eq!(dialog.key("enter", false, false), Some(Choice::DontTrust));
        dialog.key("tab", false, false);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Trust));
        dialog.key("tab", false, true);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::DontTrust));
    }
    #[test]
    fn escape_on_trust_dialog_answers_dont_trust() {
        let mut dialog = Dialog::trust("/project".into());
        dialog.key("tab", false, false);
        assert_eq!(dialog.key("escape", false, false), Some(Choice::DontTrust));
    }
    #[test]
    fn dirty_close_dialog_focus_return_escape_and_cmd_d() {
        let mut dialog = Dialog::dirty(7, "a.ts", "src/a.ts".into());
        assert_eq!(dialog.focused, 2);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Save));
        assert_eq!(dialog.key("escape", false, false), Some(Choice::Cancel));
        assert_eq!(dialog.key("d", true, false), Some(Choice::DontSave));
        dialog.key("tab", false, false);
        assert_eq!(dialog.key("enter", false, false), Some(Choice::Save));
        assert_eq!(dialog.key("space", false, false), Some(Choice::DontSave));
        dialog.busy = true;
        assert_eq!(dialog.key("escape", false, false), None);
    }

    #[test]
    fn the_trust_body_mentions_git_hooks() {
        let dialog = Dialog::trust("/project".into());
        assert!(dialog.body.split("\n\n").next().unwrap().contains(
            "Git can also use the repository’s configuration and run its hooks when you use Git features."
        ));
    }

    #[test]
    fn the_trust_body_does_not_name_typescript() {
        let dialog = Dialog::trust("/project".into());
        assert!(!dialog.body.contains("TypeScript"));
    }

    #[test]
    fn the_trust_body_is_the_two_approved_language_neutral_paragraphs() {
        let dialog = Dialog::trust("/project".into());
        assert_eq!(dialog.title, "Trust this folder?");
        assert_eq!(
            dialog.body.split("\n\n").collect::<Vec<_>>(),
            [
                "Trusting this folder lets Fogbow run project tools, including language servers, linters, formatters, scripts, and tests. These tools can execute project code. Git can also use the repository’s configuration and run its hooks when you use Git features.",
                "Only trust folders whose code you would run yourself. Without trust you can keep editing, and some language tools installed outside this folder can still run.",
            ]
        );
        assert_eq!(
            dialog
                .buttons
                .iter()
                .map(|button| (button.choice, button.title, button.primary))
                .collect::<Vec<_>>(),
            [
                (Choice::DontTrust, "Don't Trust", false),
                (Choice::Trust, "Trust", true),
            ]
        );
    }

    #[test]
    fn the_repository_prompt_is_not_the_folder_trust_dialog() {
        let mut dialog = Dialog::trust_repository("/repo".into());
        assert!(dialog.is_repository_trust());
        assert!(!dialog.is_trust());
        assert_eq!(dialog.path.as_deref(), Some("/repo"));
        assert!(
            dialog
                .body
                .contains("This also trusts /repo as a project folder")
        );
        assert_eq!(
            dialog.key("enter", false, false),
            Some(Choice::DontTrustRepository)
        );
        dialog.key("tab", false, false);
        assert_eq!(
            dialog.key("enter", false, false),
            Some(Choice::TrustRepository)
        );
        assert_eq!(
            dialog.key("escape", false, false),
            Some(Choice::DontTrustRepository)
        );
    }

    #[test]
    fn about_dialog_has_the_brand_mark_and_one_primary_ok_button() {
        let dialog = Dialog::about("About Fogbow".into(), "Fogbow 0.1.0".into());
        assert_eq!(dialog.glyph, crate::state::BRAND_MARK_PATH);
        assert_eq!(dialog.title, "About Fogbow");
        assert_eq!(dialog.body, "Fogbow 0.1.0");
        let [button] = dialog.buttons.as_slice() else {
            panic!("About must have exactly one button");
        };
        assert_eq!(button.choice, Choice::Ok);
        assert_eq!(button.title, "OK");
        assert!(button.primary);
    }
}

impl Dialog {
    pub(crate) fn usages_detected(path: String, body: String, symbol_usages: bool) -> Self {
        let mut dialog = Self::notice("Usages detected".into(), body);
        dialog.kind = Kind::SafeDelete {
            text_occurrences: false,
            checkbox: symbol_usages,
        };
        dialog.path = Some(path);
        dialog.buttons = vec![Button {
            choice: Choice::DeleteAnyway,
            title: "Delete Anyway",
            primary: false,
        }];
        if symbol_usages {
            dialog.buttons.push(Button {
                choice: Choice::ViewUsages,
                title: "View Usages",
                primary: false,
            });
        }
        dialog.focused = dialog.buttons.len();
        dialog.buttons.push(Button {
            choice: Choice::Cancel,
            title: "Cancel",
            primary: true,
        });
        dialog
    }
}
