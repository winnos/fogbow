#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebScene {
    CssHighlight,
    ScssHighlight,
    LessHighlight,
    HtmlHighlight,
    CssDiagnostics,
    CssStatusReady,
    StatusNotInstalled,
    SettingsLanguages,
    CssStructure,
    HtmlStructure,
    CssDefinitionChooser,
}

impl WebScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::CssHighlight => "styles/app.css",
            Self::ScssHighlight => "styles/theme.scss",
            Self::LessHighlight => "styles/legacy.less",
            Self::HtmlHighlight => "index.html",
            Self::CssDiagnostics
            | Self::CssStatusReady
            | Self::StatusNotInstalled
            | Self::SettingsLanguages => "styles/app.css",
            Self::CssStructure => "styles/theme.scss",
            Self::HtmlStructure => "index.html",
            Self::CssDefinitionChooser => "styles/app.css",
        }
    }
}
