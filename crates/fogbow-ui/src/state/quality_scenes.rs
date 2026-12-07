#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityScene {
    File,
    Project,
    Filtered,
    Empty,
    ProjectErrors,
    Untrusted,
    EslintHover,
    EslintProblems,
    Notice,
    WorkerLive,
    PrettierNotice,
    SaveActions(SaveActionsScene),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveActionsScene {
    Running,
    Failed,
    Stopped,
    Report,
}
