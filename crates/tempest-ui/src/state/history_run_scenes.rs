#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryRunScene {
    File,
    Empty,
    Folder,
    Selection,
    PutLabel,
    RecentChanges,
    RecentChangesFiltered,
    Filter,
    RunTsNode,
    RunTsTsx,
    CompileTsProblems,
    TsconfigChooser,
    TsconfigChooserTelex,
    InstallNotice,
    InstallNoticeRightDock,
}
