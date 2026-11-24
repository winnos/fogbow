pub mod cli;
pub mod engine;

use std::ffi::OsStr;
use std::path::Path;

use tempest_docker::DockerEnv;
use tempest_project::TrustStore;

pub fn env<'a>(root: &'a Path, trust: &'a TrustStore) -> DockerEnv<'a> {
    DockerEnv {
        project_root: root,
        trust,
        path_env: OsStr::new(""),
        config_dir: root,
    }
}
