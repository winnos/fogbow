#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PythonScene {
    Editor,
    InterpreterPicker,
    UvNotSynced,
}

impl PythonScene {
    pub fn requires_folder_trust(self) -> bool {
        matches!(self, Self::InterpreterPicker)
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Editor => "src/app/models.py",
            Self::InterpreterPicker | Self::UvNotSynced => "src/app/main.py",
        }
    }
}
