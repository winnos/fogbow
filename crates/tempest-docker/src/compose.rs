use std::collections::BTreeMap;

use crate::{Container, Docker, DockerError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposeProject {
    pub name: String,
    pub working_dir: Option<String>,
    pub config_files: Vec<String>,
    pub containers: Vec<Container>,
}

/// Groups containers by the `com.docker.compose.project` label, sorted by project name.
pub fn compose_projects(containers: &[Container]) -> Vec<ComposeProject> {
    let mut projects = BTreeMap::new();
    for container in containers {
        let Some(name) = container
            .labels
            .get("com.docker.compose.project")
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let project = projects.entry(name).or_insert_with(|| ComposeProject {
            name: name.clone(),
            working_dir: None,
            config_files: Vec::new(),
            containers: Vec::new(),
        });
        if project.working_dir.is_none() {
            project.working_dir = container
                .labels
                .get("com.docker.compose.project.working_dir")
                .filter(|path| !path.is_empty())
                .cloned();
        }
        if project.config_files.is_empty()
            && let Some(paths) = container
                .labels
                .get("com.docker.compose.project.config_files")
        {
            project.config_files = paths
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect();
        }
        project.containers.push(container.clone());
    }
    projects.into_values().collect()
}

impl Docker {
    pub fn compose_projects(&self) -> Result<Vec<ComposeProject>, DockerError> {
        self.containers()
            .map(|containers| compose_projects(&containers))
    }
}
