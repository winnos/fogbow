#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameworksScene {}

impl FrameworksScene {
    pub fn file(self) -> &'static str {
        match self {}
    }
}
