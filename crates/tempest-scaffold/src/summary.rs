use std::{
    fs,
    path::{Path, PathBuf},
};

use tempest_run::{
    PackageManager, RunConfiguration, Target, detect_package_manager, discover_scripts,
};

use crate::{ScaffoldError, Template, TemplateInfo};

#[derive(Debug)]
pub struct DebugLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

#[derive(Debug)]
pub struct Summary {
    pub project_dir: PathBuf,
    pub template: Template,
    pub files: Vec<PathBuf>,
    pub package_manager: PackageManager,
    pub dev: Option<RunConfiguration>,
    pub debug: Option<DebugLaunch>,
    pub next_steps: Vec<String>,
}

impl Summary {
    pub(crate) fn read(project_dir: PathBuf, info: &TemplateInfo) -> Result<Self, ScaffoldError> {
        let files = project_files(&project_dir)?;
        let package_manager = detect_package_manager(&project_dir, &project_dir);
        let dev = info.dev_script.and_then(|name| {
            // discover_scripts always returns the root package first.
            let root = discover_scripts(&project_dir).into_iter().next()?;
            root.scripts
                .iter()
                .any(|script| script.name == name)
                .then(|| RunConfiguration {
                    name: name.into(),
                    target: Target::Script {
                        package_dir: root.dir,
                        script: name.into(),
                    },
                })
        });
        let debug = if info.template == Template::SvelteKit {
            let program = project_dir.join("node_modules/vite/bin/vite.js");
            program.is_file().then(|| DebugLaunch {
                program,
                args: vec!["dev".into()],
                cwd: project_dir.clone(),
            })
        } else {
            None
        };
        let next_steps = if info.template == Template::Playwright {
            vec!["npx playwright install".into()]
        } else {
            Vec::new()
        };
        Ok(Self {
            project_dir,
            template: info.template,
            files,
            package_manager,
            dev,
            debug,
            next_steps,
        })
    }
}

fn project_files(target: &Path) -> Result<Vec<PathBuf>, ScaffoldError> {
    const ENTRY_LIMIT: usize = 10_000;
    if fs::symlink_metadata(target)?.is_symlink() {
        return Err(ScaffoldError::TargetIsSymlink);
    }
    let mut dirs = vec![PathBuf::new()];
    let mut files = Vec::new();
    let mut remaining = ENTRY_LIMIT;
    while remaining > 0 {
        let Some(dir) = dirs.pop() else { break };
        for entry in fs::read_dir(target.join(&dir))?.take(remaining) {
            remaining -= 1;
            let entry = entry?;
            let name = entry.file_name();
            if name == "node_modules" || name == ".git" {
                continue;
            }
            let relative = dir.join(name);
            if entry.file_type()?.is_dir() {
                dirs.push(relative);
            } else {
                files.push(relative);
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}
