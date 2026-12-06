#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PythonScene {
    Editor,
    InterpreterPicker,
    UvNotSynced,
    ServerMissing,
    RuffDiagnostics,
    Tests,
    Structure,
    DebugHint,
    DebugLive,
    RunDialog,
    Settings,
    TomlStructure,
    YamlStructure,
    MarkdownStructure,
}

impl PythonScene {
    pub fn requires_folder_trust(self) -> bool {
        matches!(
            self,
            Self::InterpreterPicker
                | Self::UvNotSynced
                | Self::ServerMissing
                | Self::Tests
                | Self::DebugHint
                | Self::DebugLive
                | Self::Settings
        )
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Editor => "src/app/models.py",
            Self::InterpreterPicker | Self::UvNotSynced | Self::ServerMissing => "src/app/main.py",
            Self::RuffDiagnostics => "src/app/main.py",
            Self::Tests => "tests/test_models.py",
            Self::Structure => "src/app/models.py",
            Self::DebugHint | Self::DebugLive => "src/app/main.py",
            Self::RunDialog => "src/app/main.py",
            Self::Settings => "src/app/main.py",
            Self::TomlStructure => "pyproject.toml",
            Self::YamlStructure => "config/train.yaml",
            Self::MarkdownStructure => "README.md",
        }
    }

    pub(crate) fn structure_anchor(self) -> Option<&'static str> {
        match self {
            Self::TomlStructure => Some("line-length"),
            Self::YamlStructure => Some("shuffle"),
            Self::MarkdownStructure => Some("Run a training job"),
            _ => None,
        }
    }
}
