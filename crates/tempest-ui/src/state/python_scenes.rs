#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PythonScene {
    Editor,
}

impl PythonScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::Editor => "src/app/models.py",
        }
    }
}
