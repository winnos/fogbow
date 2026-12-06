use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
};

use tempest_run::{
    Browser, BrowserDebug, DEFAULT_DEBUG_PORT, DebugRequest, Package, PythonEntry, PythonLauncher,
    PythonRun, RunConfiguration, Script, Target, configuration_relative_path,
};

use super::run_configs::{Invalid, unused_name, validity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Name,
    Command,
    WorkingDirectory,
    Url,
    Port,
    PythonEntry,
    PythonArguments,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    Type,
    Package,
    Script,
    Browser,
    Request,
    BeforeLaunch,
    PythonEntryKind,
    PythonLauncher,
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
    Python,
}

#[derive(Clone)]
enum DraftTarget {
    Script { package: PathBuf, script: String },
    Command { line: String, directory: String },
    JavaScriptDebug(BrowserDraft),
    Python(PythonDraft),
}

#[derive(Clone)]
pub struct BrowserDraft {
    pub browser: Browser,
    pub attach: bool,
    pub url: String,
    pub port: String,
    pub web_root: PathBuf,
    pub before_launch: Option<String>,
    before_launch_id: Option<usize>,
}

impl BrowserDraft {
    fn new(browser: &BrowserDebug) -> Self {
        let (attach, port) = match browser.request {
            DebugRequest::Attach { port } => (true, port),
            DebugRequest::Launch => (false, DEFAULT_DEBUG_PORT),
        };
        Self {
            browser: browser.browser,
            attach,
            url: browser.url.clone().unwrap_or_default(),
            port: port.to_string(),
            web_root: browser.web_root.clone(),
            before_launch: browser.before_launch.clone(),
            before_launch_id: None,
        }
    }

    fn configuration(&self) -> Result<BrowserDebug, Invalid> {
        let request = if self.attach {
            let port = self
                .port
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .filter(|_| self.port.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or(Invalid::Port)?;
            DebugRequest::Attach { port }
        } else {
            DebugRequest::Launch
        };
        Ok(BrowserDebug {
            browser: self.browser,
            request,
            url: (!self.url.is_empty()).then(|| self.url.clone()),
            web_root: self.web_root.clone(),
            before_launch: self.before_launch.clone(),
        })
    }
}

#[derive(Clone)]
pub struct Draft {
    id: usize,
    pub name: String,
    target: DraftTarget,
}

#[derive(Clone)]
pub struct PythonDraft {
    pub module: bool,
    entry: String,
    arguments: String,
    directory: String,
    pub launcher: PythonLauncher,
}

impl PythonDraft {
    fn new(run: &PythonRun, root: &Path) -> Self {
        let relative = |path: &Path| {
            let path = tempest_python::detect::project_relative(root, path);
            if path.as_os_str().is_empty() {
                ".".into()
            } else {
                path.to_string_lossy().into_owned()
            }
        };
        let (module, entry) = match &run.entry {
            PythonEntry::Script(path) => (false, relative(path)),
            PythonEntry::Module(module) => (true, module.clone()),
        };
        Self {
            module,
            entry,
            arguments: shlex::try_join(run.args.iter().map(String::as_str))
                .expect("saved arguments are NUL-free"),
            directory: relative(&run.cwd),
            launcher: run.launcher,
        }
    }

    fn configuration(&self, root: &Path) -> Result<PythonRun, Invalid> {
        let entry = if self.module {
            PythonEntry::Module(self.entry.clone())
        } else {
            PythonEntry::Script(
                root.join(configuration_relative_path(&self.entry).ok_or(Invalid::PythonScript)?),
            )
        };
        let cwd = root
            .join(configuration_relative_path(&self.directory).ok_or(Invalid::WorkingDirectory)?);
        let args = shlex::split(&self.arguments).ok_or(Invalid::PythonArguments)?;
        Ok(PythonRun {
            entry,
            args,
            cwd,
            launcher: self.launcher,
            interpreter: None,
        })
    }
}

impl Draft {
    fn new(id: usize, entry: &RunConfiguration, root: &Path) -> Self {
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
            Target::JavaScriptDebug(debug) => {
                DraftTarget::JavaScriptDebug(BrowserDraft::new(debug))
            }
            Target::Python(run) => DraftTarget::Python(PythonDraft::new(run, root)),
        };
        Self {
            id,
            name: entry.name.clone(),
            target,
        }
    }

    pub fn kind(&self) -> Kind {
        match self.target {
            DraftTarget::Script { .. } => Kind::Script,
            DraftTarget::Command { .. } => Kind::Command,
            DraftTarget::JavaScriptDebug(_) => Kind::JavaScriptDebug,
            DraftTarget::Python(_) => Kind::Python,
        }
    }

    pub fn text(&self, field: Field) -> &str {
        match (&self.target, field) {
            (_, Field::Name) => &self.name,
            (DraftTarget::Command { line, .. }, Field::Command) => line,
            (DraftTarget::Command { directory, .. }, Field::WorkingDirectory) => directory,
            (DraftTarget::JavaScriptDebug(debug), Field::Url) => &debug.url,
            (DraftTarget::JavaScriptDebug(debug), Field::Port) => &debug.port,
            (DraftTarget::Python(run), Field::PythonEntry) => &run.entry,
            (DraftTarget::Python(run), Field::PythonArguments) => &run.arguments,
            (DraftTarget::Python(run), Field::WorkingDirectory) => &run.directory,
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

    pub fn browser_debug(&self) -> Option<&BrowserDraft> {
        match &self.target {
            DraftTarget::JavaScriptDebug(debug) => Some(debug),
            _ => None,
        }
    }

    pub fn python_run(&self) -> Option<&PythonDraft> {
        match &self.target {
            DraftTarget::Python(run) => Some(run),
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
            DraftTarget::JavaScriptDebug(debug) => {
                Target::JavaScriptDebug(Box::new(debug.configuration()?))
            }
            DraftTarget::Python(run) => Target::Python(Box::new(run.configuration(root)?)),
        };
        Ok(RunConfiguration {
            name: self.name.clone(),
            target,
        })
    }
}

#[derive(Clone)]
pub struct Dialog {
    next_id: usize,
    pub entries: Vec<Draft>,
    pub selected: Option<usize>,
    pub focus: Focus,
    pub dirty: bool,
}

impl Dialog {
    pub fn new(saved: &[RunConfiguration], selected: Option<usize>, root: &Path) -> Self {
        let entries: Vec<_> = saved
            .iter()
            .enumerate()
            .map(|(id, entry)| Draft::new(id, entry, root))
            .collect();
        let selected = selected
            .filter(|index| *index < entries.len())
            .or_else(|| (!entries.is_empty()).then_some(0));
        let focus = if selected.is_some() {
            Focus::Text(Field::Name)
        } else {
            Focus::Button(Button::Cancel)
        };
        let mut dialog = Self {
            next_id: entries.len(),
            entries,
            selected,
            focus,
            dirty: false,
        };
        dialog.bind_before_launch();
        dialog
    }

    pub(crate) fn bind_before_launch(&mut self) {
        let ids: HashMap<_, _> = self
            .entries
            .iter()
            .filter(|entry| entry.kind() != Kind::JavaScriptDebug)
            .map(|entry| (entry.name.clone(), entry.id))
            .collect();
        for draft in &mut self.entries {
            if let DraftTarget::JavaScriptDebug(debug) = &mut draft.target {
                debug.before_launch_id = debug
                    .before_launch
                    .as_ref()
                    .and_then(|name| ids.get(name).copied());
            }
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
            id: self.next_id,
            name,
            target: default_script(packages, root),
        });
        self.next_id += 1;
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
        let rename_dependency =
            (field == Field::Name && entry.kind() != Kind::JavaScriptDebug).then_some(entry.id);
        let target = match (&mut entry.target, field) {
            (_, Field::Name) => &mut entry.name,
            (DraftTarget::Command { line, .. }, Field::Command) => line,
            (DraftTarget::Command { directory, .. }, Field::WorkingDirectory) => directory,
            (DraftTarget::JavaScriptDebug(debug), Field::Url) => &mut debug.url,
            (DraftTarget::JavaScriptDebug(debug), Field::Port) => &mut debug.port,
            (DraftTarget::Python(run), Field::PythonEntry) => &mut run.entry,
            (DraftTarget::Python(run), Field::PythonArguments) => &mut run.arguments,
            (DraftTarget::Python(run), Field::WorkingDirectory) => &mut run.directory,
            _ => return,
        };
        if *target != text {
            *target = text;
            if let Some(id) = rename_dependency {
                let name = target.clone();
                for draft in &mut self.entries {
                    if let DraftTarget::JavaScriptDebug(debug) = &mut draft.target
                        && debug.before_launch_id == Some(id)
                    {
                        debug.before_launch = Some(name.clone());
                    }
                }
            }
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
            Kind::JavaScriptDebug => {
                DraftTarget::JavaScriptDebug(BrowserDraft::new(&BrowserDebug {
                    browser: Browser::Chrome,
                    request: DebugRequest::Launch,
                    url: None,
                    web_root: root.to_owned(),
                    before_launch: None,
                }))
            }
            Kind::Python => DraftTarget::Python(PythonDraft {
                module: false,
                entry: String::new(),
                arguments: String::new(),
                directory: ".".into(),
                launcher: PythonLauncher::Interpreter,
            }),
        };
        self.dirty = true;
    }

    pub fn before_launch_options(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|entry| entry.kind() != Kind::JavaScriptDebug)
            .map(|entry| entry.name.as_str())
    }

    pub fn set_python_choice(&mut self, choice: Choice, index: usize) {
        let Some(DraftTarget::Python(run)) = self.current_mut().map(|draft| &mut draft.target)
        else {
            return;
        };
        match (choice, index) {
            (Choice::PythonEntryKind, 0) => run.module = false,
            (Choice::PythonEntryKind, 1) => run.module = true,
            (Choice::PythonLauncher, 0) => run.launcher = PythonLauncher::Interpreter,
            (Choice::PythonLauncher, 1) => run.launcher = PythonLauncher::Uv,
            _ => return,
        }
        self.dirty = true;
    }

    pub fn set_browser_choice(&mut self, choice: Choice, index: usize) {
        let dependency = if choice == Choice::BeforeLaunch && index > 0 {
            let Some(entry) = self
                .entries
                .iter()
                .filter(|entry| entry.kind() != Kind::JavaScriptDebug)
                .nth(index - 1)
            else {
                return;
            };
            Some((entry.id, entry.name.clone()))
        } else {
            None
        };
        let Some(Draft {
            target: DraftTarget::JavaScriptDebug(debug),
            ..
        }) = self.current_mut()
        else {
            return;
        };
        match (choice, index) {
            (Choice::Browser, 0) => debug.browser = Browser::Chrome,
            (Choice::Browser, 1) => debug.browser = Browser::Edge,
            (Choice::Request, 0) => debug.attach = false,
            (Choice::Request, 1) => debug.attach = true,
            (Choice::BeforeLaunch, _) => {
                debug.before_launch_id = dependency.as_ref().map(|(id, _)| *id);
                debug.before_launch = dependency.map(|(_, name)| name);
            }
            _ => return,
        }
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
                Kind::JavaScriptDebug => {
                    order.extend([
                        Focus::Text(Field::Url),
                        Focus::Choice(Choice::Browser),
                        Focus::Choice(Choice::Request),
                    ]);
                    if entry.browser_debug().is_some_and(|debug| debug.attach) {
                        order.push(Focus::Text(Field::Port));
                    }
                    order.push(Focus::Choice(Choice::BeforeLaunch));
                }
                Kind::Python => order.extend([
                    Focus::Choice(Choice::PythonEntryKind),
                    Focus::Choice(Choice::PythonLauncher),
                    Focus::Text(Field::PythonEntry),
                    Focus::Text(Field::PythonArguments),
                    Focus::Text(Field::WorkingDirectory),
                ]),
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
                validity(&configuration, packages, root, |name| {
                    self.before_launch_options().any(|option| option == name)
                })?;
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

    fn browser_form() -> (Dialog, Vec<Package>, PathBuf) {
        let (mut form, packages, root) = fixture();
        form.add(&packages, &root);
        form.set_text(Field::Name, "dev".into());
        form.add(&packages, &root);
        form.set_kind(Kind::JavaScriptDebug, &packages, &root);
        (form, packages, root)
    }

    #[test]
    fn tab_moves_through_the_javascript_debug_fields() {
        let (mut form, _, _) = browser_form();
        assert_eq!(form.focus, Focus::Text(Field::Name));
        for focus in [
            Focus::Choice(Choice::Type),
            Focus::Text(Field::Url),
            Focus::Choice(Choice::Browser),
            Focus::Choice(Choice::Request),
            Focus::Choice(Choice::BeforeLaunch),
            Focus::Button(Button::Cancel),
            Focus::Button(Button::Apply),
            Focus::Button(Button::Ok),
            Focus::Text(Field::Name),
        ] {
            form.tab(false);
            assert_eq!(form.focus, focus);
        }
    }

    #[test]
    fn the_port_field_joins_the_tab_order_only_for_attach() {
        let (mut form, _, _) = browser_form();
        form.focus = Focus::Choice(Choice::Request);
        form.set_browser_choice(Choice::Request, 1);
        form.tab(false);
        assert_eq!(form.focus, Focus::Text(Field::Port));
        form.tab(false);
        assert_eq!(form.focus, Focus::Choice(Choice::BeforeLaunch));
        form.set_browser_choice(Choice::Request, 0);
        form.tab(true);
        assert_eq!(form.focus, Focus::Choice(Choice::Request));
    }

    #[test]
    fn apply_requires_a_url_unless_before_launch_is_set() {
        let (mut form, packages, root) = browser_form();
        assert_eq!(form.validate(&packages, &root)[1], Err(Invalid::Url));
        form.set_browser_choice(Choice::BeforeLaunch, 1);
        assert!(form.apply(&packages, &root).is_some());
    }

    #[test]
    fn renaming_a_referenced_configuration_updates_before_launch() {
        let (mut form, packages, root) = browser_form();
        form.set_browser_choice(Choice::BeforeLaunch, 1);
        form.select(0);
        form.set_text(Field::Name, "server".into());
        let configs = form.apply(&packages, &root).unwrap();
        let Target::JavaScriptDebug(debug) = &configs[1].target else {
            panic!("expected browser");
        };
        assert_eq!(debug.before_launch.as_deref(), Some("server"));
    }

    #[test]
    fn a_transient_duplicate_name_does_not_retarget_before_launch() {
        let (mut form, packages, root) = browser_form();
        form.set_text(Field::Name, "Web".into());
        form.set_browser_choice(Choice::BeforeLaunch, 1);
        form.add(&packages, &root);
        form.set_text(Field::Name, "build".into());
        let saved = form.apply(&packages, &root).unwrap();
        let mut form = Dialog::new(&saved, Some(2), &root);

        form.set_text(Field::Name, "dev".into());
        form.set_text(Field::Name, "dev-staging".into());
        let configs = form.apply(&packages, &root).unwrap();
        let Target::JavaScriptDebug(debug) = &configs[1].target else {
            panic!("expected browser");
        };
        assert_eq!(debug.before_launch.as_deref(), Some("dev"));
    }

    #[test]
    fn removing_a_referenced_configuration_marks_before_launch_invalid() {
        let (mut form, packages, root) = browser_form();
        form.set_browser_choice(Choice::BeforeLaunch, 1);
        form.select(0);
        form.remove();
        let debug = form.current().unwrap().browser_debug().unwrap();
        assert_eq!(debug.before_launch.as_deref(), Some("dev"));
        assert_eq!(
            form.validate(&packages, &root)[0],
            Err(Invalid::BeforeLaunch)
        );
    }

    #[test]
    fn web_root_survives_a_dialog_round_trip() {
        let (mut form, packages, root) = browser_form();
        form.set_text(Field::Url, "http://localhost:5173".into());
        let mut configs = form.apply(&packages, &root).unwrap();
        let Target::JavaScriptDebug(debug) = &mut configs[1].target else {
            panic!("expected browser");
        };
        debug.web_root = root.join("packages/web");
        let mut form = Dialog::new(&configs, Some(1), &root);
        form.set_browser_choice(Choice::Browser, 1);
        let saved = form.apply(&packages, &root).unwrap();
        let Target::JavaScriptDebug(debug) = &saved[1].target else {
            panic!("expected browser");
        };
        assert_eq!(debug.browser, Browser::Edge);
        assert_eq!(debug.web_root, root.join("packages/web"));
    }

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
