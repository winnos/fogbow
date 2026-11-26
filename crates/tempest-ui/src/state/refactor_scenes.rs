#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefactorScene {
    Conflicts,
    UndoConflict,
    Preview,
    PreviewConflicts,
    PreviewStale,
    Intentions,
    IntentionsTelex,
    IntentionsMultiFile,
    IntentionsUnavailable,
    IntentionBulb,
    IntentionBulbError,
    IntentionBulbClamped,
}
