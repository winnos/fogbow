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
}
