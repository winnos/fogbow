#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefactorGenScene {
    SurroundPopupTs,
    SurroundPopupTsx,
    SurroundJsxLinked,
    PostfixPopup,
    PostfixChooser,
    SettingsPostfix,
    GeneratePopup,
    GenerateChecklist,
    GenerateEmpty,
    IntroduceFieldOptions,
    IntroduceFieldRename,
    ChangeSignatureDialog,
    ChangeSignatureTelex,
    ChangeSignaturePreview,
    SafeDeleteSymbol,
    SafeDeleteFile,
    ExtractComponentDialog,
    ExtractComponentTelex,
    ReactConvertPreview,
    ReactConvertRefused,
}

impl RefactorGenScene {
    pub fn react_source(self) -> Option<&'static str> {
        match self {
            Self::ExtractComponentDialog | Self::ExtractComponentTelex => {
                Some("src/profile-card.tsx")
            }
            Self::ReactConvertPreview => Some("src/counter.tsx"),
            Self::ReactConvertRefused => Some("src/legacy-timer.tsx"),
            _ => None,
        }
    }
}
