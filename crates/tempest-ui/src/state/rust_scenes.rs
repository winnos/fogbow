#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustScene {
    Highlight,
    ServerLive,
}

impl RustScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::Highlight => "src/lib.rs",
            Self::ServerLive => "src/lib.rs",
        }
    }
}
