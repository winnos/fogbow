use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunConfiguration {
    pub name: String,
    pub target: Target,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Script {
        package_dir: PathBuf,
        script: String,
    },
    Command {
        line: String,
        cwd: PathBuf,
    },
}
