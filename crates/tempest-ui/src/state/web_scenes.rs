#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebScene {
    CssHighlight,
    ScssHighlight,
    LessHighlight,
    HtmlHighlight,
}

impl WebScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::CssHighlight => "styles/app.css",
            Self::ScssHighlight => "styles/theme.scss",
            Self::LessHighlight => "styles/legacy.less",
            Self::HtmlHighlight => "index.html",
        }
    }
}
