//! Discovery rows retain the raw script identity and present a safe label.
use std::path::Path;

use tempest_run::{Detected, Package, Target};

use super::{label::single_line, runs::Identity};

pub(crate) enum Row {
    Package {
        name: String,
        relative: String,
        manager: &'static str,
    },
    Script {
        label: String,
        target: Target,
    },
}

#[derive(Default)]
pub(crate) struct Scripts {
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
}

impl Scripts {
    pub(crate) fn replace(
        &mut self,
        root: &Path,
        packages: impl IntoIterator<Item = (Package, Detected)>,
    ) {
        let previous = self.selected.and_then(|index| self.identity_for(index));
        self.rows.clear();
        for (package, detected) in packages
            .into_iter()
            .filter(|(package, _)| !package.scripts.is_empty())
        {
            let relative = package.dir.strip_prefix(root).unwrap_or(&package.dir);
            let name = package
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| {
                    package
                        .dir
                        .file_name()
                        .unwrap_or(package.dir.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                });
            self.rows.push(Row::Package {
                name: single_line(&name),
                manager: detected.label(),
                relative: if relative.as_os_str().is_empty() {
                    ".".into()
                } else {
                    single_line(&relative.to_string_lossy())
                },
            });
            self.rows
                .extend(package.scripts.into_iter().map(|script| Row::Script {
                    label: single_line(&script.name),
                    target: Target::Script {
                        package_dir: package.dir.clone(),
                        script: script.name,
                    },
                }));
        }
        self.selected = previous
            .and_then(|identity| {
                (0..self.rows.len())
                    .find(|&index| self.identity_for(index).as_ref() == Some(&identity))
            })
            .or_else(|| {
                self.rows
                    .iter()
                    .position(|row| matches!(row, Row::Script { .. }))
            });
    }

    pub(crate) fn identity_for(&self, index: usize) -> Option<Identity> {
        match self.rows.get(index)? {
            Row::Script { target, .. } => Some(Identity::from(target)),
            Row::Package { .. } => None,
        }
    }

    pub(crate) fn select(&mut self, index: usize) {
        if matches!(self.rows.get(index), Some(Row::Script { .. })) {
            self.selected = Some(index);
        }
    }

    pub(crate) fn step(&mut self, forward: bool) -> Option<usize> {
        let selected = self.selected?;
        let is_script = |&index: &usize| matches!(self.rows[index], Row::Script { .. });
        let next = if forward {
            (selected + 1..self.rows.len()).find(is_script)
        } else {
            (0..selected).rev().find(is_script)
        }?;
        self.selected = Some(next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_run::{PackageManager, Script, YarnFlavor};

    fn fixture() -> Scripts {
        let root = Path::new("/project");
        let mut scripts = Scripts::default();
        scripts.replace(
            root,
            [
                (
                    root.to_owned(),
                    "root",
                    vec!["dev", "build"],
                    Detected {
                        manager: PackageManager::Pnpm,
                        yarn: None,
                    },
                ),
                (
                    root.join("packages/site"),
                    "@app/site",
                    vec!["dev"],
                    Detected {
                        manager: PackageManager::Yarn,
                        yarn: Some(YarnFlavor::Berry),
                    },
                ),
            ]
            .into_iter()
            .map(|(dir, name, scripts, manager)| {
                (
                    Package {
                        dir,
                        name: Some(name.into()),
                        scripts: scripts
                            .into_iter()
                            .map(|name| Script {
                                name: name.into(),
                                command: "exit 0".into(),
                            })
                            .collect(),
                    },
                    manager,
                )
            }),
        );
        scripts
    }

    #[test]
    fn package_rows_carry_the_manager_label() {
        let scripts = fixture();
        assert!(matches!(
            scripts.rows.as_slice(),
            [
                Row::Package { name: root, relative: dot, manager: "pnpm" },
                Row::Script { label: first, .. },
                Row::Script { label: second, .. },
                Row::Package { name: site, relative, manager: "Yarn Berry" },
                Row::Script { label: last, .. },
            ] if root == "root" && dot == "." && first == "dev" && second == "build"
                && site == "@app/site" && relative == "packages/site" && last == "dev"
        ));
        assert_eq!(scripts.selected, Some(1));
    }

    #[test]
    fn arrow_keys_skip_package_headers() {
        let mut scripts = fixture();
        assert_eq!(scripts.step(false), None);
        assert_eq!(scripts.step(true), Some(2));
        assert_eq!(scripts.step(true), Some(4));
        assert_eq!(scripts.step(true), None);
        assert_eq!(scripts.step(false), Some(2));
    }

    #[test]
    fn the_identity_is_package_and_script() {
        let scripts = fixture();
        assert_eq!(scripts.identity_for(0), None);
        assert_ne!(scripts.identity_for(1), scripts.identity_for(4));
        assert_eq!(
            scripts.identity_for(4),
            Some(Identity::Script {
                package_dir: "/project/packages/site".into(),
                script: "dev".into(),
            })
        );
    }
}
