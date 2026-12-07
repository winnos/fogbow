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
    CssCompletion,
    HtmlCompletion,
    CssHover,
    CssCompletionLive,
    ColorSwatchesCss,
    ColorSwatchesTs,
    ColorPicker,
    ColorPickerAlpha,
    ColorPickerTelex,
    TailwindCompletion,
    TailwindHover,
    TailwindApplyDiagnostic,
    TailwindUnknownClass,
    StylelintProblems,
    StylelintActions,
    StylelintLive,
    HtmlAutoClose,
    HtmlTagRename,
    EmmetHtmlBefore,
    EmmetHtml,
    EmmetJsxBefore,
    EmmetJsx,
    EmmetCss,
    EmmetError,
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
            Self::CssCompletion | Self::CssHover | Self::CssCompletionLive => "styles/app.css",
            Self::HtmlCompletion => "index.html",
            Self::ColorSwatchesCss => "styles/palette.css",
            Self::ColorSwatchesTs => "src/palette.ts",
            Self::ColorPicker | Self::ColorPickerAlpha | Self::ColorPickerTelex => {
                "styles/palette.css"
            }
            Self::TailwindCompletion | Self::TailwindHover => "src/index.html",
            Self::TailwindApplyDiagnostic => "src/app.css",
            Self::TailwindUnknownClass => "src/card.tsx",
            Self::StylelintProblems | Self::StylelintActions | Self::StylelintLive => {
                "styles/app.css"
            }
            Self::HtmlAutoClose | Self::HtmlTagRename => "index.html",
            Self::EmmetHtmlBefore | Self::EmmetHtml | Self::EmmetError => "index.html",
            Self::EmmetJsxBefore | Self::EmmetJsx => "src/card.tsx",
            Self::EmmetCss => "styles/app.css",
        }
    }

    pub(crate) fn picker_property(self) -> Option<&'static str> {
        match self {
            Self::ColorPicker | Self::ColorPickerTelex => Some("--full:"),
            Self::ColorPickerAlpha => Some("--rgba:"),
            _ => None,
        }
    }
}
