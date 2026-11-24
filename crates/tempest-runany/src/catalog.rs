use std::{
    io,
    path::{Path, PathBuf},
};

use tempest_run::{PackageManager, command_line, detect_package_manager, discover_scripts};

#[derive(Debug)]
pub struct Catalog {
    root: PathBuf,
    scripts: Vec<CatalogScript>,
    pub(crate) root_manager: PackageManager,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogScript {
    pub package_dir: PathBuf,
    pub script: String,
    /// `<manager> run <script>`, plus ` (<package>)` for a workspace member.
    pub display: String,
}

impl Catalog {
    /// Discover the root package and its workspace scripts without running a tool.
    pub fn discover(project_root: &Path) -> io::Result<Self> {
        let root = project_root.canonicalize()?;
        let root_manager = detect_package_manager(&root, &root);
        let mut scripts = Vec::new();

        for package in discover_scripts(&root) {
            let (manager, label) = if package.dir == root {
                (root_manager, None)
            } else {
                let label = package.name.unwrap_or_else(|| {
                    package
                        .dir
                        .strip_prefix(&root)
                        .unwrap()
                        .display()
                        .to_string()
                });
                (detect_package_manager(&package.dir, &root), Some(label))
            };

            for script in package.scripts {
                let Some((program, _)) = command_line(manager, &script.name) else {
                    continue;
                };
                let mut display = format!("{program} run {}", script.name);
                if let Some(label) = &label {
                    display.push_str(&format!(" ({label})"));
                }
                scripts.push(CatalogScript {
                    package_dir: package.dir.clone(),
                    script: script.name,
                    display,
                });
            }
        }

        Ok(Self {
            root,
            scripts,
            root_manager,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Scripts in discovery order.
    pub fn scripts(&self) -> &[CatalogScript] {
        &self.scripts
    }
}
