#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PythonScene {
    Editor,
    InterpreterPicker,
    UvNotSynced,
    ServerMissing,
    RuffDiagnostics,
}

impl PythonScene {
    pub fn requires_folder_trust(self) -> bool {
        matches!(
            self,
            Self::InterpreterPicker | Self::UvNotSynced | Self::ServerMissing
        )
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Editor => "src/app/models.py",
            Self::InterpreterPicker | Self::UvNotSynced | Self::ServerMissing => "src/app/main.py",
            Self::RuffDiagnostics => "src/app/main.py",
        }
    }
}
