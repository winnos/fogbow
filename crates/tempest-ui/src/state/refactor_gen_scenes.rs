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
}
