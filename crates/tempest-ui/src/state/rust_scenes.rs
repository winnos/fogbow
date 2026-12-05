#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustScene {
    Highlight,
    ServerLive,
    StatusNotInstalled,
}

impl RustScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::Highlight => "src/lib.rs",
            Self::ServerLive => "src/lib.rs",
            Self::StatusNotInstalled => "src/lib.rs",
        }
    }
}
