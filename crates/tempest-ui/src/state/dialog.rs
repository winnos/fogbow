//! Modal content and keyboard decisions shared by every dialog surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ok,
    Save,
    DontSave,
    Cancel,
}
#[derive(Debug, Clone)]
pub struct Button {
    pub choice: Choice,
    pub title: &'static str,
    pub primary: bool,
}
#[derive(Debug, Clone)]
pub struct Dialog {
    pub busy: bool,
    pub glyph: &'static str,
    pub title: String,
    pub path: Option<String>,
    pub body: String,
    pub buttons: Vec<Button>,
    pub focused: usize,
    pub document: Option<super::documents::DocumentId>,
}
impl Dialog {
    pub fn notice(title: String, body: String) -> Self {
        Self {
            busy: false,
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
    pub fn dirty(id: super::documents::DocumentId, name: &str, path: String) -> Self {
        Self {
            busy: false,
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
    pub fn key(&mut self, key: &str, command: bool, shift: bool) -> Option<Choice> {
        if self.busy {
            return None;
        }
        match key {
            "escape" => Some(if self.document.is_some() {
                Choice::Cancel
            } else {
                Choice::Ok
            }),
            "enter" => Some(if self.document.is_some() {
                Choice::Save
            } else {
                Choice::Ok
            }),
            "space" => Some(self.buttons[self.focused].choice),
            "d" if command && self.document.is_some() => Some(Choice::DontSave),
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
}
#[cfg(test)]
mod tests {
    use super::*;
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
}
