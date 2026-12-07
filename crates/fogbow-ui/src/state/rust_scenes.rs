#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustScene {
    Highlight,
    ServerLive,
    StatusNotInstalled,
    Completion,
    Diagnostics,
    Settings,
    RunGutter,
    TestsWindow,
}

impl RustScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::Highlight => "src/lib.rs",
            Self::ServerLive => "src/lib.rs",
            Self::StatusNotInstalled => "src/lib.rs",
            Self::Completion => "src/lib.rs",
            Self::Diagnostics => "src/lib.rs",
            Self::Settings => "src/lib.rs",
            Self::RunGutter => "src/main.rs",
            Self::TestsWindow => "src/main.rs",
        }
    }
}
