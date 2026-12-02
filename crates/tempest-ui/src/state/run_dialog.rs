use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
};

use tempest_run::{Browser, BrowserDebug, DebugRequest, Package, RunConfiguration, Script, Target};

use super::run_configs::{Invalid, unused_name, validity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Name,
    Command,
    WorkingDirectory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    Type,
    Package,
    Script,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Button {
    Cancel,
    Apply,
    Ok,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    Text(Field),
    Choice(Choice),
    Button(Button),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Script,
    Command,
    JavaScriptDebug,
}

#[derive(Clone)]
enum DraftTarget {
    Script { package: PathBuf, script: String },
    Command { line: String, directory: String },
    JavaScriptDebug(Box<BrowserDebug>),
}

#[derive(Clone)]
pub struct Draft {
    pub name: String,
    target: DraftTarget,
}

impl Draft {
    fn new(entry: &RunConfiguration, root: &Path) -> Self {
        let target = match &entry.target {
            Target::Script {
                package_dir,
                script,
            } => DraftTarget::Script {
                package: package_dir.clone(),
                script: script.clone(),
            },
            Target::Command { line, cwd } => {
                let relative = cwd.strip_prefix(root).unwrap_or(cwd);
                DraftTarget::Command {
                    line: line.clone(),
                    directory: if relative.as_os_str().is_empty() {
                        ".".into()
                    } else {
                        relative.to_string_lossy().into_owned()
                    },
                }
            }
            Target::JavaScriptDebug(debug) => DraftTarget::JavaScriptDebug(debug.clone()),
        };
        Self {
            name: entry.name.clone(),
            target,
        }
    }

    pub fn kind(&self) -> Kind {
        match self.target {
            DraftTarget::Script { .. } => Kind::Script,
            DraftTarget::Command { .. } => Kind::Command,
            DraftTarget::JavaScriptDebug(_) => Kind::JavaScriptDebug,
        }
    }

    pub fn text(&self, field: Field) -> &str {
        match (&self.target, field) {
            (_, Field::Name) => &self.name,
            (DraftTarget::Command { line, .. }, Field::Command) => line,
            (DraftTarget::Command { directory, .. }, Field::WorkingDirectory) => directory,
            _ => "",
        }
    }

    pub fn package(&self) -> Option<&Path> {
        match &self.target {
            DraftTarget::Script { package, .. } => Some(package),
            _ => None,
        }
    }

    pub fn script(&self) -> Option<&str> {
        match &self.target {
            DraftTarget::Script { script, .. } => Some(script),
            _ => None,
        }
    }

    fn configuration(&self, root: &Path) -> Result<RunConfiguration, Invalid> {
        let target = match &self.target {
            DraftTarget::Script { package, script } => Target::Script {
                package_dir: package.clone(),
                script: script.clone(),
            },
            DraftTarget::Command { line, directory } => {
                let path = Path::new(directory);
                if directory.is_empty()
                    || directory.contains(['\\', '\0', '\r', '\n'])
                    || directory.as_bytes().get(1) == Some(&b':')
                    || path
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
                {
                    return Err(Invalid::WorkingDirectory);
                }
                Target::Command {
                    line: line.clone(),
                    cwd: root.join(path),
                }
            }
            DraftTarget::JavaScriptDebug(debug) => Target::JavaScriptDebug(debug.clone()),
        };
        Ok(RunConfiguration {
            name: self.name.clone(),
            target,
        })
    }
}

#[derive(Clone)]
pub struct Dialog {
    pub entries: Vec<Draft>,
    pub selected: Option<usize>,
    pub focus: Focus,
    pub dirty: bool,
}

impl Dialog {
    pub fn new(saved: &[RunConfiguration], selected: Option<usize>, root: &Path) -> Self {
        let entries: Vec<_> = saved.iter().map(|entry| Draft::new(entry, root)).collect();
        let selected = selected
            .filter(|index| *index < entries.len())
            .or_else(|| (!entries.is_empty()).then_some(0));
        let focus = if selected.is_some() {
            Focus::Text(Field::Name)
        } else {
            Focus::Button(Button::Cancel)
        };
        Self {
            entries,
            selected,
            focus,
            dirty: false,
        }
    }

    pub fn current(&self) -> Option<&Draft> {
        self.entries.get(self.selected?)
    }

    fn current_mut(&mut self) -> Option<&mut Draft> {
        self.entries.get_mut(self.selected?)
    }

    pub fn select(&mut self, index: usize) {
        if self.entries.get(index).is_some() {
            self.selected = Some(index);
            self.focus = Focus::Text(Field::Name);
        }
    }

    pub fn add(&mut self, packages: &[Package], root: &Path) {
        let name = unused_name("New configuration", |name| {
            self.entries.iter().any(|entry| entry.name == name)
        });
        self.entries.push(Draft {
            name,
            target: default_script(packages, root),
        });
        self.select(self.entries.len() - 1);
        self.dirty = true;
    }

    pub fn remove(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        self.entries.remove(index);
        self.selected = None;
        if self.entries.is_empty() {
            self.focus = Focus::Button(Button::Cancel);
        } else {
            self.select(index.min(self.entries.len() - 1));
        }
        self.dirty = true;
    }

    pub fn set_text(&mut self, field: Field, text: String) {
        let Some(entry) = self.current_mut() else {
            return;
        };
        let target = match (&mut entry.target, field) {
            (_, Field::Name) => &mut entry.name,
            (DraftTarget::Command { line, .. }, Field::Command) => line,
            (DraftTarget::Command { directory, .. }, Field::WorkingDirectory) => directory,
            _ => return,
        };
        if *target != text {
            *target = text;
            self.dirty = true;
        }
    }

    pub fn set_kind(&mut self, kind: Kind, packages: &[Package], root: &Path) {
        let Some(entry) = self.current_mut().filter(|entry| entry.kind() != kind) else {
            return;
        };
        entry.target = match kind {
            Kind::Script => default_script(packages, root),
            Kind::Command => DraftTarget::Command {
                line: String::new(),
                directory: ".".into(),
            },
            Kind::JavaScriptDebug => DraftTarget::JavaScriptDebug(Box::new(BrowserDebug {
                browser: Browser::Chrome,
                request: DebugRequest::Launch,
                url: None,
                web_root: root.to_owned(),
                before_launch: None,
            })),
        };
        self.dirty = true;
    }

    pub fn scripts<'a>(&self, packages: &'a [Package]) -> &'a [Script] {
        self.current()
            .and_then(Draft::package)
            .and_then(|path| packages.iter().find(|package| package.dir == path))
            .map_or(&[], |package| &package.scripts)
    }

    pub fn set_package(&mut self, package: &Package) {
        if let Some(entry) = self.current_mut()
            && entry.package().is_some_and(|dir| dir != package.dir)
        {
            entry.target = package_target(package);
            self.dirty = true;
        }
    }

    pub fn set_script(&mut self, index: usize, packages: &[Package]) {
        let Some(choice) = self.scripts(packages).get(index) else {
            return;
        };
        if let Some(Draft {
            target: DraftTarget::Script { script, .. },
            ..
        }) = self.current_mut()
            && *script != choice.name
        {
            script.clone_from(&choice.name);
            self.dirty = true;
        }
    }

    pub fn tab(&mut self, backward: bool) {
        let mut order = Vec::new();
        if let Some(entry) = self.current() {
            order.extend([Focus::Text(Field::Name), Focus::Choice(Choice::Type)]);
            match entry.kind() {
                Kind::Script => order.extend([
                    Focus::Choice(Choice::Package),
                    Focus::Choice(Choice::Script),
                ]),
                Kind::Command => order.extend([
                    Focus::Text(Field::Command),
                    Focus::Text(Field::WorkingDirectory),
                ]),
                Kind::JavaScriptDebug => {}
            }
        }
        order.extend([
            Focus::Button(Button::Cancel),
            Focus::Button(Button::Apply),
            Focus::Button(Button::Ok),
        ]);
        let index = order
            .iter()
            .position(|focus| *focus == self.focus)
            .unwrap_or(0);
        let step = if backward { order.len() - 1 } else { 1 };
        self.focus = order[(index + step) % order.len()];
    }

    pub fn validate(
        &self,
        packages: &[Package],
        root: &Path,
    ) -> Vec<Result<RunConfiguration, Invalid>> {
        let mut names = HashMap::new();
        for entry in &self.entries {
            *names.entry(entry.name.as_str()).or_insert(0) += 1;
        }
        self.entries
            .iter()
            .map(|entry| {
                if names[entry.name.as_str()] > 1 {
                    return Err(Invalid::DuplicateName);
                }
                let configuration = entry.configuration(root)?;
                validity(&configuration, packages, root)?;
                Ok(configuration)
            })
            .collect()
    }

    pub fn apply(&self, packages: &[Package], root: &Path) -> Option<Vec<RunConfiguration>> {
        self.validate(packages, root)
            .into_iter()
            .collect::<Result<_, _>>()
            .ok()
    }
}

fn default_script(packages: &[Package], root: &Path) -> DraftTarget {
    packages
        .iter()
        .find(|package| !package.scripts.is_empty())
        .or_else(|| packages.first())
        .map_or_else(
            || DraftTarget::Script {
                package: root.to_owned(),
                script: String::new(),
            },
            package_target,
        )
}

fn package_target(package: &Package) -> DraftTarget {
    DraftTarget::Script {
        package: package.dir.clone(),
        script: package
            .scripts
            .first()
            .map_or_else(String::new, |script| script.name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Dialog, Vec<Package>, PathBuf) {
        let root = PathBuf::from("/project");
        let packages = vec![Package {
            dir: root.clone(),
            name: Some("sample".into()),
            scripts: vec![Script {
                name: "dev".into(),
                command: "vite".into(),
            }],
        }];
        (Dialog::new(&[], None, &root), packages, root)
    }

    #[test]
    fn tab_moves_through_the_fields_of_the_current_type() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.tab(false);
        assert_eq!(form.focus, Focus::Choice(Choice::Type));
        form.tab(false);
        assert_eq!(form.focus, Focus::Choice(Choice::Package));
        form.set_kind(Kind::Command, &packages, &root);
        form.focus = Focus::Choice(Choice::Type);
        form.tab(false);
        assert_eq!(form.focus, Focus::Text(Field::Command));
        form.tab(false);
        assert_eq!(form.focus, Focus::Text(Field::WorkingDirectory));
        form.tab(false);
        assert_eq!(form.focus, Focus::Button(Button::Cancel));
        form.tab(true);
        assert_eq!(form.focus, Focus::Text(Field::WorkingDirectory));
    }

    #[test]
    fn plus_adds_a_named_entry_and_selects_it() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.add(&packages, &root);
        assert_eq!(form.selected, Some(1));
        assert_eq!(form.current().unwrap().name, "New configuration 2");
        assert!(form.dirty);
    }

    #[test]
    fn minus_removes_the_selected_entry() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.add(&packages, &root);
        form.remove();
        assert_eq!(form.entries.len(), 1);
        assert_eq!(form.selected, Some(0));
        form.remove();
        assert_eq!(form.selected, None);
    }

    #[test]
    fn changing_the_type_keeps_the_name() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.set_text(Field::Name, "chạy".into());
        form.set_kind(Kind::Command, &packages, &root);
        assert_eq!(form.current().unwrap().name, "chạy");
        assert_eq!(form.current().unwrap().kind(), Kind::Command);
    }

    #[test]
    fn apply_returns_only_valid_shapes() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.set_kind(Kind::Command, &packages, &root);
        assert!(form.apply(&packages, &root).is_none());
        form.set_text(Field::Command, "npm run lint".into());
        form.set_text(Field::WorkingDirectory, "../web".into());
        assert!(form.apply(&packages, &root).is_none());
        form.set_text(Field::WorkingDirectory, "packages/web".into());
        let saved = form.apply(&packages, &root).unwrap();
        assert_eq!(
            saved[0].target,
            Target::Command {
                line: "npm run lint".into(),
                cwd: root.join("packages/web"),
            }
        );
    }

    #[test]
    fn cancel_discards_edits() {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        let saved = form.apply(&packages, &root).unwrap();
        {
            let mut edit = Dialog::new(&saved, None, &root);
            edit.remove();
            assert!(edit.entries.is_empty());
        }
        assert_eq!(
            Dialog::new(&saved, None, &root).current().unwrap().name,
            "New configuration"
        );
    }
}
