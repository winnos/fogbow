//! Cargo command selection and stable test event streaming.

use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoTarget {
    pub package: String,
    pub kind: CargoTargetKind,
    pub name: String,
    pub src_path: PathBuf,
    pub manifest_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CargoTargetKind {
    Lib,
    Bin,
    Test,
    Example,
    Bench,
}

impl CargoTargetKind {
    pub fn from_metadata(kinds: &[String]) -> Option<Self> {
        kinds.iter().find_map(|kind| match kind.as_str() {
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro" => Some(Self::Lib),
            "bin" => Some(Self::Bin),
            "test" => Some(Self::Test),
            "example" => Some(Self::Example),
            "bench" => Some(Self::Bench),
            _ => None,
        })
    }
}

#[cfg(unix)]
mod local {
    use std::{
        collections::{BTreeMap, HashMap, HashSet},
        ffi::OsString,
        fs, io,
        path::{Path, PathBuf},
        sync::{Mutex, mpsc::Sender},
    };

    use serde::Deserialize;
    use tempest_process::{Event, ExitStatus, Spec, find_executable_in, spawn_merged};
    use tempest_project::{read_bounded, resolve_path};

    use super::{CargoTarget, CargoTargetKind};
    use crate::{
        Failure, FileReport, Report, RunnerKind, RunnerOptions, Scope, Status, TestError,
        TestEvent, TestNode, TestReport, TestRequest, TestRun, libtest,
        run::{RunState, require_trust, scoped_paths},
    };

    const MANIFEST: &str = "Cargo.toml";
    const SOURCE_LIMIT: u64 = 4 * 1024 * 1024;

    pub(crate) fn run(
        request: &TestRequest<'_>,
        root: PathBuf,
        trust: PathBuf,
    ) -> Result<TestRun, TestError> {
        if request.coverage {
            return Err(TestError::CoverageUnavailable(RunnerKind::Cargo));
        }
        let package = project_path(&root, request.package_dir).ok_or(TestError::OutsideProject)?;
        if !project_path(&root, &package.join(MANIFEST)).is_some_and(|path| path.is_file()) {
            return Err(TestError::NoRunner);
        }
        let scope = scoped_paths(request.scope.clone(), &package, &root, RunnerKind::Cargo)?;
        if matches!(scope, Scope::PlaywrightFailed(_)) {
            return Err(TestError::PlaywrightFailedSelectionUnavailable);
        }
        let program = find_executable_in("cargo".as_ref(), request.path_env, &package)
            .ok_or(TestError::RunnerNotInstalled(RunnerKind::Cargo))?;
        let spec = Spec {
            program,
            cwd: package,
            args: Vec::new(),
            env: vec![
                ("PATH".into(), request.path_env.to_owned()),
                ("RUSTUP_AUTO_INSTALL".into(), "0".into()),
            ],
            env_remove: Vec::new(),
        };
        let options = request.options.clone();
        let invocation_events = request.invocation_events;
        Ok(TestRun::start_cargo(move |sender, state| {
            let mut run = CargoRun {
                spec,
                root,
                trust,
                sender,
                state: &state,
                invocation_events,
            };
            let completed = match run.execute(scope, options) {
                Ok(event) => event,
                Err(error) => {
                    run.output(format!("{error}\n").into_bytes(), true);
                    TestEvent::Completed {
                        report: None,
                        code: None,
                        signal: None,
                    }
                }
            };
            *state.lock().unwrap() = RunState::Finished;
            let _ = run.sender.send(completed);
        }))
    }

    struct CargoRun<'a> {
        spec: Spec,
        root: PathBuf,
        trust: PathBuf,
        sender: Sender<TestEvent>,
        state: &'a Mutex<RunState>,
        invocation_events: bool,
    }

    impl CargoRun<'_> {
        fn execute(
            &mut self,
            scope: Scope,
            mut options: RunnerOptions,
        ) -> Result<TestEvent, TestError> {
            let package = self.spec.cwd.clone();
            let manifest = read_manifest(&package.join(MANIFEST)).unwrap_or_default();
            let workspace = if let Some(workspace) = options.cargo_workspace_root.take() {
                project_path(&self.root, &workspace).ok_or(TestError::OutsideProject)?
            } else if package
                .ancestors()
                .skip(1)
                .any(|dir| dir.join(MANIFEST).is_file())
                || manifest
                    .package
                    .as_ref()
                    .is_some_and(|p| p.workspace.is_some())
            {
                let mut manifest = None;
                self.spec.args = ["locate-project", "--workspace", "--message-format", "plain"]
                    .map(Into::into)
                    .to_vec();
                let result = self.process(false, |line| {
                    let path = Path::new(line);
                    if path.is_absolute() && path.file_name().is_some_and(|name| name == MANIFEST) {
                        manifest = path.canonicalize().ok();
                    }
                })?;
                if result != Some(ExitStatus::Code(0)) {
                    return Ok(completed(result, None));
                }
                let workspace = manifest
                    .and_then(|path| path.parent().map(Path::to_owned))
                    .ok_or(TestError::CargoWorkspaceUnavailable)?;
                if !workspace.starts_with(&self.root) {
                    return Err(TestError::OutsideProject);
                }
                workspace
            } else {
                package.clone()
            };
            let targets: Vec<_> = options
                .cargo_targets
                .into_iter()
                .filter_map(|mut target| {
                    target.manifest_dir = project_path(&self.root, &target.manifest_dir)?;
                    target.src_path = project_path(&self.root, &target.src_path)?;
                    Some(target)
                })
                .collect();
            let all = scope == Scope::All;
            let mut partial = matches!(scope, Scope::Test { .. } | Scope::Failed(_));
            let jobs = if all {
                self.spec.cwd.clone_from(&workspace);
                vec![Job {
                    selectors: vec!["--workspace".into()],
                    ..Job::default()
                }]
            } else {
                jobs_for(scope, &self.root, &workspace, &targets)?
            };
            let mut artifacts = HashMap::new();
            let workspace_manifest = if workspace == package {
                manifest
            } else {
                read_manifest(&workspace.join(MANIFEST)).unwrap_or_default()
            };
            // Workspace membership can change independently of the cached metadata.
            let preflight = all
                && (workspace_manifest.workspace.is_some()
                    || workspace_manifest.package.is_none()
                    || targets
                        .iter()
                        .any(|target| target.manifest_dir != workspace));
            if preflight {
                self.spec.args = cargo_args(&jobs[0], &options.cargo_features);
                self.spec
                    .args
                    .extend(["--no-run".into(), "--message-format=json".into()]);
                let cwd = &self.spec.cwd;
                let result = self.process(false, |line| {
                    if let Ok(artifact) = serde_json::from_str::<Artifact>(line)
                        && artifact.reason == "compiler-artifact"
                        && let Some(executable) = artifact.executable
                        && let Ok(key) = resolve_path(&cwd.join(executable))
                    {
                        artifacts.insert(key, artifact.manifest_path);
                    }
                })?;
                if matches!(result, None | Some(ExitStatus::Signal(_))) {
                    return Ok(completed(result, None));
                }
            }
            let mut files = BTreeMap::new();
            let mut exit = Some(ExitStatus::Code(0));
            let mut trustworthy = true;
            for job in &jobs {
                self.spec.cwd = job
                    .target
                    .as_ref()
                    .map_or_else(|| workspace.clone(), |target| target.manifest_dir.clone());
                let mut args = cargo_args(job, &options.cargo_features);
                args.extend(["--".into(), "--color".into(), "never".into()]);
                if job.exact {
                    args.push("--exact".into());
                }
                args.extend(job.filters.iter().map(OsString::from));
                self.spec.args = args;
                let mut results = Results {
                    root: &self.root,
                    workspace: &workspace,
                    cwd: &self.spec.cwd,
                    artifacts: &artifacts,
                    needs_artifacts: preflight,
                    targets: &targets,
                    job,
                    sender: &self.sender,
                    files: &mut files,
                    active: None,
                    trustworthy: true,
                    reconcile_incomplete: true,
                    state: self.state,
                    cross_file_fallback: false,
                };
                let mut parser = libtest::Parser::default();
                if self.invocation_events {
                    let mut files: Vec<_> = job.files.iter().cloned().collect();
                    files.sort();
                    let _ = self.sender.send(TestEvent::InvocationStarted { files });
                }
                let status = self.process(true, |line| {
                    for event in parser.push_line(line) {
                        results.apply(event);
                    }
                })?;
                results.reconcile_incomplete = matches!(status, Some(ExitStatus::Code(_)));
                for event in parser.finish() {
                    results.apply(event);
                }
                if self.invocation_events {
                    let _ = self.sender.send(TestEvent::InvocationEnded);
                }
                trustworthy &= results.trustworthy;
                partial |= results.cross_file_fallback;
                match status {
                    Some(ExitStatus::Code(0)) => {}
                    Some(ExitStatus::Code(_)) if exit == Some(ExitStatus::Code(0)) => exit = status,
                    Some(ExitStatus::Code(_)) => {}
                    _ => return Ok(completed(status, None)),
                }
                if matches!(*self.state.lock().unwrap(), RunState::Cancelled) {
                    return Ok(completed(status, None));
                }
            }
            let report = (trustworthy && (exit == Some(ExitStatus::Code(0)) || !files.is_empty()))
                .then(|| Report {
                    files: files.into_values().collect(),
                    partial,
                    // This run covers one Cargo workspace in a potentially mixed project.
                    all_files: false,
                });
            Ok(completed(exit, report))
        }

        fn process(
            &self,
            stream: bool,
            mut line: impl FnMut(&str),
        ) -> Result<Option<ExitStatus>, TestError> {
            let running = {
                let mut state = self.state.lock().unwrap();
                if matches!(*state, RunState::Cancelled) {
                    return Ok(None);
                }
                require_trust(&self.trust, &self.root)?;
                let running = spawn_merged(&self.spec).map_err(TestError::Process)?;
                *state = RunState::Running(running.killer().into());
                running
            };
            let mut pending = Vec::new();
            let feed = |bytes: &[u8], line: &mut dyn FnMut(&str)| {
                line(String::from_utf8_lossy(bytes).trim_end_matches('\r'));
            };
            while let Ok(event) = running.events().recv() {
                match event {
                    Event::Stdout(bytes) | Event::Stderr(bytes) => {
                        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
                            if let Some(text) = part.strip_suffix(b"\n") {
                                pending.extend_from_slice(text);
                                feed(&pending, &mut line);
                                pending.clear();
                            } else {
                                pending.extend_from_slice(part);
                            }
                        }
                        if stream {
                            self.output(bytes, false);
                        }
                    }
                    Event::Exited(status) => {
                        if !pending.is_empty() {
                            feed(&pending, &mut line);
                        }
                        return Ok(Some(status));
                    }
                }
            }
            Err(TestError::Io(io::Error::other(
                "Cargo ended before reporting its exit status",
            )))
        }

        fn output(&self, bytes: Vec<u8>, stderr: bool) {
            let _ = self.sender.send(TestEvent::Output { stderr, bytes });
        }
    }

    fn completed(exit: Option<ExitStatus>, report: Option<Report>) -> TestEvent {
        let (code, signal) = match exit {
            Some(ExitStatus::Code(code)) => (Some(code), None),
            Some(ExitStatus::Signal(signal)) => (None, Some(signal)),
            None => (None, None),
        };
        TestEvent::Completed {
            report,
            code,
            signal,
        }
    }

    #[derive(Deserialize)]
    struct Artifact {
        reason: String,
        executable: Option<PathBuf>,
        manifest_path: PathBuf,
    }

    #[derive(Default, Deserialize)]
    struct Manifest {
        package: Option<Package>,
        workspace: Option<toml::Table>,
    }

    #[derive(Deserialize)]
    struct Package {
        name: String,
        workspace: Option<PathBuf>,
    }

    fn read_manifest(path: &Path) -> Option<Manifest> {
        let bytes = read_bounded(path, SOURCE_LIMIT).ok()?;
        toml::from_slice(&bytes).ok()
    }

    fn project_path(root: &Path, path: &Path) -> Option<PathBuf> {
        let path = root.join(path).canonicalize().ok()?;
        path.starts_with(root).then_some(path)
    }

    #[derive(Default)]
    struct Job {
        target: Option<CargoTarget>,
        selectors: Vec<OsString>,
        filters: Vec<String>,
        files: HashSet<PathBuf>,
        exact: bool,
        doc: bool,
    }

    fn cargo_args(job: &Job, features: &[String]) -> Vec<OsString> {
        let mut args = ["test", "--no-fail-fast", "--color", "never"]
            .map(Into::into)
            .to_vec();
        args.extend(job.selectors.iter().cloned());
        match features {
            [all] if all == "all" => args.push("--all-features".into()),
            [] => {}
            _ => args.extend(["--features".into(), features.join(",").into()]),
        }
        args
    }

    fn jobs_for(
        scope: Scope,
        root: &Path,
        workspace: &Path,
        targets: &[CargoTarget],
    ) -> Result<Vec<Job>, TestError> {
        let failed = matches!(scope, Scope::Failed(_));
        let selections = match scope {
            Scope::File(file) => vec![(file, Vec::new())],
            Scope::Test { file, names } => vec![(file, names)],
            Scope::Failed(tests) => tests,
            _ => unreachable!("validated Cargo scope"),
        };
        let mut jobs: Vec<Job> = Vec::new();
        let mut modules = HashMap::new();
        for (file, names) in selections {
            let doc = matches!(names.as_slice(), [label] if label.ends_with(')') && label.contains(" (line "));
            let fallback;
            let candidates = if targets.is_empty() {
                fallback = conventional_targets(root, &file);
                fallback.as_slice()
            } else {
                targets
            };
            let mut matched = false;
            for target in candidates {
                if doc && target.kind != CargoTargetKind::Lib {
                    continue;
                }
                let source = modules
                    .entry(target.src_path.clone())
                    .or_insert_with(|| Modules::new(root, &target.src_path));
                for (prefix, _) in source.files.iter().filter(|(_, path)| **path == file) {
                    matched = true;
                    let filter = if doc {
                        let path = file.strip_prefix(workspace).unwrap_or(&file);
                        format!("{} - {}", path.display(), names[0])
                    } else {
                        prefix
                            .iter()
                            .chain(&names)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("::")
                    };
                    let suite = !doc
                        && !filter.is_empty()
                        && (names.is_empty() || (!failed && is_module(&file, &names)));
                    let exact = !suite && !filter.is_empty();
                    let index = jobs.iter().position(|job| {
                        job.target.as_ref() == Some(target) && job.doc == doc && job.exact == exact
                    });
                    let job = if let Some(index) = index {
                        &mut jobs[index]
                    } else {
                        jobs.push(Job {
                            target: Some(target.clone()),
                            selectors: selectors(target, doc),
                            exact,
                            doc,
                            ..Job::default()
                        });
                        jobs.last_mut().expect("just inserted")
                    };
                    job.files.insert(file.clone());
                    let filter = if suite { format!("{filter}::") } else { filter };
                    if !filter.is_empty() && !job.filters.contains(&filter) {
                        job.filters.push(filter);
                    }
                }
            }
            if !matched {
                return Err(TestError::CargoUnselectablePath(
                    file.strip_prefix(root).unwrap_or(&file).to_owned(),
                ));
            }
        }
        Ok(jobs)
    }

    fn selectors(target: &CargoTarget, doc: bool) -> Vec<OsString> {
        use CargoTargetKind::*;
        let mut args = vec!["-p".into(), (&target.package).into()];
        let flag = match (target.kind, doc) {
            (_, true) => "--doc",
            (Lib, _) => "--lib",
            (Bin, _) => "--bin",
            (Test, _) => "--test",
            (Example, _) => "--example",
            (Bench, _) => "--bench",
        };
        args.push(flag.into());
        if !doc && target.kind != Lib {
            args.push((&target.name).into());
        }
        args
    }

    fn conventional_targets(root: &Path, file: &Path) -> Vec<CargoTarget> {
        let Some((dir, package)) = file
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .find_map(|dir| {
                let manifest = project_path(root, &dir.join(MANIFEST))?;
                Some((dir, read_manifest(&manifest)?.package?.name))
            })
        else {
            return Vec::new();
        };
        let target = |path: &Path, kind, name: String| {
            Some(CargoTarget {
                package: package.clone(),
                kind,
                name,
                src_path: project_path(root, &dir.join(path))?,
                manifest_dir: dir.to_owned(),
            })
        };
        let units = [
            target(
                Path::new("src/lib.rs"),
                CargoTargetKind::Lib,
                package.replace('-', "_"),
            ),
            target(
                Path::new("src/main.rs"),
                CargoTargetKind::Bin,
                package.clone(),
            ),
        ];
        let integrations = fs::read_dir(dir.join("tests"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let mut path = entry.path();
                let name = if path.is_dir() {
                    let name = path.file_name()?.to_str()?.to_owned();
                    path.push("main.rs");
                    name
                } else {
                    path.file_stem()?.to_str()?.to_owned()
                };
                if path.extension().is_some_and(|ext| ext == "rs") && path.is_file() {
                    target(&path, CargoTargetKind::Test, name)
                } else {
                    None
                }
            });
        units.into_iter().flatten().chain(integrations).collect()
    }

    fn rust_source(path: &Path) -> Option<String> {
        String::from_utf8(read_bounded(path, SOURCE_LIMIT).ok()?).ok()
    }

    fn is_module(file: &Path, names: &[String]) -> bool {
        let Some(source) = rust_source(file) else {
            return false;
        };
        let nodes = crate::list_tests_for(RunnerKind::Cargo, file, &source);
        listed_node(&nodes, names, crate::NodeKind::Suite).is_some()
    }

    fn listed_node<'a>(
        nodes: &'a [TestNode],
        names: &[String],
        kind: crate::NodeKind,
    ) -> Option<&'a TestNode> {
        let (name, rest) = names.split_first()?;
        if rest.is_empty() {
            return nodes
                .iter()
                .find(|node| node.name.as_ref() == Some(name) && node.kind == kind);
        }
        let suite = nodes
            .iter()
            .find(|node| node.name.as_ref() == Some(name) && node.kind == crate::NodeKind::Suite)?;
        listed_node(&suite.children, rest, kind)
    }

    /// An external module contributes a prefix to libtest names from its file.
    struct Modules {
        files: Vec<(Vec<String>, PathBuf)>,
    }

    struct ModuleWalk<'a> {
        root: &'a Path,
        parser: tree_sitter::Parser,
        files: &'a mut Vec<(Vec<String>, PathBuf)>,
        names: Vec<String>,
        ancestors: Vec<PathBuf>,
    }

    impl Modules {
        fn new(root: &Path, entry: &Path) -> Self {
            let mut modules = Self {
                files: vec![(Vec::new(), entry.to_owned())],
            };
            if let Some(grammar) = tempest_syntax::language_for_path(entry)
                && let Some(dir) = entry.parent()
            {
                let mut parser = tree_sitter::Parser::new();
                if parser.set_language(&grammar.grammar).is_ok() {
                    ModuleWalk {
                        root,
                        parser,
                        files: &mut modules.files,
                        names: Vec::new(),
                        ancestors: Vec::new(),
                    }
                    .read_file(entry, dir);
                }
            }
            modules
        }
    }

    impl ModuleWalk<'_> {
        fn read_file(&mut self, file: &Path, dir: &Path) {
            if self.ancestors.iter().any(|ancestor| ancestor == file) {
                return;
            }
            if let Some(source) = rust_source(file)
                && let Some(tree) = self.parser.parse(&source, None)
            {
                self.ancestors.push(file.to_owned());
                self.read_modules(tree.root_node(), &source, dir);
                self.ancestors.pop();
            }
        }

        fn read_modules(&mut self, owner: tree_sitter::Node<'_>, source: &str, dir: &Path) {
            if self.names.len() >= 128 {
                return;
            }
            let mut cursor = owner.walk();
            for item in owner
                .named_children(&mut cursor)
                .filter(|node| node.kind() == "mod_item")
            {
                let Some(name) = item
                    .child_by_field_name("name")
                    .and_then(|node| source.get(node.byte_range()))
                else {
                    continue;
                };
                let conventional_dir = dir.join(name.strip_prefix("r#").unwrap_or(name));
                let custom_path = module_path(item, source).map(|path| {
                    if owner.kind() == "source_file" {
                        self.ancestors
                            .last()
                            .and_then(|file| file.parent())
                            .unwrap_or(dir)
                            .join(path)
                    } else {
                        dir.join(path)
                    }
                });
                self.names.push(name.to_owned());
                if let Some(body) = item.child_by_field_name("body") {
                    self.read_modules(
                        body,
                        source,
                        custom_path.as_deref().unwrap_or(&conventional_dir),
                    );
                } else {
                    let conventional = [
                        conventional_dir.with_extension("rs"),
                        conventional_dir.join("mod.rs"),
                    ];
                    let candidates = custom_path.as_slice();
                    let candidates = if candidates.is_empty() {
                        &conventional[..]
                    } else {
                        candidates
                    };
                    if let Some(path) = candidates
                        .iter()
                        .find_map(|candidate| project_path(self.root, candidate))
                    {
                        self.files.push((self.names.clone(), path.clone()));
                        let children = custom_path
                            .as_ref()
                            .and_then(|path| path.parent())
                            .unwrap_or(&conventional_dir);
                        self.read_file(&path, children);
                    }
                }
                self.names.pop();
            }
        }
    }

    fn module_path(item: tree_sitter::Node<'_>, source: &str) -> Option<String> {
        let mut previous = item.prev_named_sibling();
        while let Some(sibling) = previous {
            match sibling.kind() {
                "attribute_item" => {
                    let attribute = sibling.named_child(0)?;
                    if attribute
                        .named_child(0)
                        .and_then(|key| source.get(key.byte_range()))
                        == Some("path")
                    {
                        let value = attribute.child_by_field_name("value")?;
                        let literal = source.get(value.byte_range())?;
                        return if value.kind() == "raw_string_literal" {
                            let (_, text) = literal.split_once('"')?;
                            Some(text.rsplit_once('"')?.0.to_owned())
                        } else {
                            serde_json::from_str(literal).ok()
                        };
                    }
                }
                "line_comment" | "block_comment" => {}
                _ => break,
            }
            previous = sibling.prev_named_sibling();
        }
        None
    }

    struct ActiveTarget {
        header: libtest::Target,
        modules: Option<Modules>,
        tests: HashMap<String, (PathBuf, Vec<String>)>,
        files: BTreeMap<PathBuf, bool>,
        label: Option<String>,
        listings: HashMap<PathBuf, Vec<TestNode>>,
    }

    struct Results<'a> {
        root: &'a Path,
        workspace: &'a Path,
        cwd: &'a Path,
        artifacts: &'a HashMap<PathBuf, PathBuf>,
        needs_artifacts: bool,
        targets: &'a [CargoTarget],
        job: &'a Job,
        sender: &'a Sender<TestEvent>,
        files: &'a mut BTreeMap<PathBuf, FileReport>,
        active: Option<ActiveTarget>,
        trustworthy: bool,
        reconcile_incomplete: bool,
        state: &'a Mutex<RunState>,
        cross_file_fallback: bool,
    }

    impl Results<'_> {
        fn target_label(&self, source: &Path) -> Option<String> {
            let matches = |target: &&CargoTarget| target.src_path == source;
            let conventional;
            let target = if let Some(target) = self.job.target.as_ref().filter(matches) {
                target
            } else if let Some(target) = self.targets.iter().find(matches) {
                target
            } else {
                conventional = conventional_targets(self.root, source);
                conventional.iter().find(matches)?
            };
            let kind = match target.kind {
                CargoTargetKind::Lib => "lib",
                CargoTargetKind::Bin => "bin",
                CargoTargetKind::Test => "test",
                CargoTargetKind::Example => "example",
                CargoTargetKind::Bench => "bench",
            };
            Some(format!("{} · {kind} {}", target.package, target.name))
        }

        fn target_file(&self, header: &libtest::Target) -> Option<PathBuf> {
            match header {
                libtest::Target::Executable { source, executable } => {
                    let manifest = resolve_path(&self.cwd.join(executable))
                        .ok()
                        .and_then(|key| self.artifacts.get(&key));
                    let package = manifest.and_then(|path| path.parent());
                    if let Some(package) = package {
                        let package = project_path(self.root, package)?;
                        project_path(self.root, &package.join(source))
                    } else if source.is_absolute() || !self.needs_artifacts {
                        project_path(self.root, &self.cwd.join(source))
                    } else {
                        None
                    }
                }
                libtest::Target::DocTests { crate_name } => {
                    if let Some(target) = &self.job.target {
                        return Some(target.src_path.clone());
                    }
                    let mut candidates = self.targets.iter().filter(|target| {
                        target.kind == CargoTargetKind::Lib && target.name == *crate_name
                    });
                    let first = candidates.next();
                    if candidates.next().is_none()
                        && let Some(target) = first
                    {
                        return Some(target.src_path.clone());
                    }
                    (!self.needs_artifacts)
                        .then(|| project_path(self.root, &self.cwd.join("src/lib.rs")))
                        .flatten()
                }
            }
        }

        fn apply(&mut self, event: libtest::Event) {
            match event {
                libtest::Event::TargetStarted(header) => {
                    let source = self.target_file(&header);
                    let label = source.as_deref().and_then(|file| self.target_label(file));
                    if source.is_none() && matches!(header, libtest::Target::Executable { .. }) {
                        self.trustworthy = false;
                        let _ = self.sender.send(TestEvent::Output {
                            stderr: true,
                            bytes: b"Could not attribute a Cargo test target to its source file\n"
                                .to_vec(),
                        });
                    }
                    let files: Vec<_> = if self.job.files.is_empty() {
                        source.iter().cloned().collect()
                    } else {
                        self.job.files.iter().cloned().collect()
                    };
                    for file in files {
                        if let Some(source) = &source {
                            let _ = self.sender.send(TestEvent::CargoTarget {
                                file: file.clone(),
                                source: source.clone(),
                                label: label.clone(),
                            });
                        }
                        let _ = self.sender.send(TestEvent::FileStarted { file });
                    }
                    self.active = Some(ActiveTarget {
                        header,
                        modules: source.map(|file| Modules::new(self.root, &file)),
                        tests: HashMap::new(),
                        files: BTreeMap::new(),
                        label,
                        listings: HashMap::new(),
                    });
                }
                libtest::Event::TestFinished {
                    name,
                    status,
                    ignore_reason,
                } => {
                    self.finish_test(name, status, ignore_reason);
                }
                libtest::Event::FailureOutput {
                    name,
                    text,
                    mut location,
                } => {
                    let Some((file, names)) = self
                        .active
                        .as_ref()
                        .and_then(|active| active.tests.get(&name))
                    else {
                        return;
                    };
                    location = location.and_then(|mut location| {
                        location.file =
                            project_path(self.root, &self.workspace.join(location.file))?;
                        Some(location)
                    });
                    if let Some(test) = self
                        .files
                        .get_mut(file)
                        .and_then(|entry| entry.tests.iter_mut().find(|test| test.names == *names))
                    {
                        test.failures.push(Failure {
                            message: text.clone(),
                            location,
                            stack: Vec::new(),
                        });
                    }
                    let _ = self.sender.send(TestEvent::TestOutput {
                        file: file.clone(),
                        names: names.clone(),
                        stderr: false,
                        text,
                    });
                }
                libtest::Event::TargetFinished(outcome) => self.finish_target(outcome),
                libtest::Event::RunFailed(_) => {} // Already published in the merged output.
            }
        }

        fn finish_test(&mut self, name: String, status: Status, ignore_reason: Option<String>) {
            let Some(active) = &mut self.active else {
                return;
            };
            let target_file = active
                .modules
                .as_ref()
                .map_or(Path::new(""), |modules| modules.files[0].1.as_path());
            if target_file == Path::new("")
                && matches!(active.header, libtest::Target::Executable { .. })
            {
                return;
            }
            let mut test =
                libtest::resolve_test(&active.header, &name, self.workspace, target_file, &[]);
            let mut unmatched_module = None;
            if let Some(modules) = &active.modules
                && matches!(active.header, libtest::Target::Executable { .. })
                && let Some((prefix, file)) = modules
                    .files
                    .iter()
                    .filter(|(prefix, _)| {
                        !prefix.is_empty()
                            && prefix.len() < test.names.len()
                            && test.names.starts_with(prefix)
                    })
                    .max_by_key(|(prefix, _)| prefix.len())
            {
                let discovered = active.listings.entry(file.clone()).or_insert_with(|| {
                    rust_source(file).map_or_else(Vec::new, |source| {
                        crate::list_tests_for(RunnerKind::Cargo, file, &source)
                    })
                });
                if listed_node(
                    discovered,
                    &test.names[prefix.len()..],
                    crate::NodeKind::Test,
                )
                .is_some()
                {
                    test.file.clone_from(file);
                    test.names.drain(..prefix.len());
                } else {
                    // Keep the full libtest name at the target root when static
                    // discovery cannot confirm the test in the source module.
                    unmatched_module = Some(file);
                }
            }
            let Some(file) = project_path(self.root, &test.file).filter(|file| file.is_file())
            else {
                self.trustworthy = false;
                return;
            };
            if !self.job.files.is_empty() && !self.job.files.contains(&file) {
                if !unmatched_module.is_some_and(|module| self.job.files.contains(module)) {
                    return;
                }
                // A file-scoped module run may also report generated tests at
                // the target root. Merge those with the root's other results.
                self.cross_file_fallback = true;
            }
            let failed = status == Status::Failed;
            if self.job.files.is_empty()
                && file != target_file
                && !active.files.contains_key(&file)
                && !target_file.as_os_str().is_empty()
            {
                let _ = self.sender.send(TestEvent::CargoTarget {
                    file: file.clone(),
                    source: target_file.to_owned(),
                    label: active.label.clone(),
                });
            }
            *active.files.entry(file.clone()).or_default() |= failed;
            active
                .tests
                .insert(name, (file.clone(), test.names.clone()));
            let report = TestReport {
                names: test.names,
                status,
                line: test.line,
                duration_ms: None,
                failures: Vec::new(),
                projects: Vec::new(),
            };
            let entry = file_entry(self.files, &file);
            if let Some(previous) = entry
                .tests
                .iter_mut()
                .find(|test| test.names == report.names)
            {
                if previous.status != Status::Failed || failed {
                    *previous = report.clone();
                }
            } else {
                entry.tests.push(report.clone());
            }
            let names = report.names.clone();
            let _ = self.sender.send(TestEvent::Finished {
                file: file.clone(),
                test: report,
            });
            if let Some(text) = ignore_reason {
                let _ = self.sender.send(TestEvent::TestOutput {
                    file,
                    names,
                    stderr: false,
                    text,
                });
            }
        }

        fn finish_target(&mut self, outcome: libtest::Outcome) {
            let cancelled = matches!(*self.state.lock().unwrap(), RunState::Cancelled);
            if matches!(outcome, libtest::Outcome::Incomplete { .. })
                && self.reconcile_incomplete
                && !cancelled
                && let Some(active) = &self.active
                && matches!(active.header, libtest::Target::Executable { .. })
                && let Some(modules) = &active.modules
            {
                let mut missing = Vec::new();
                for (prefix, file) in &modules.files {
                    if (self.job.files.is_empty() || self.job.files.contains(file))
                        && let Some(source) = rust_source(file)
                    {
                        let nodes = crate::list_tests_for(RunnerKind::Cargo, file, &source);
                        missing_tests(
                            &nodes,
                            &mut prefix.clone(),
                            self.job,
                            &active.tests,
                            &mut missing,
                        );
                    }
                }
                for name in missing {
                    self.finish_test(name, Status::Failed, None);
                }
            }
            let Some(mut active) = self.active.take() else {
                return;
            };
            let message = match outcome {
                libtest::Outcome::Incomplete { message } => message,
                _ => None,
            };
            if let Some(modules) = active.modules {
                let (_, file) = &modules.files[0];
                if self.job.files.is_empty() || self.job.files.contains(file) {
                    *active.files.entry(file.clone()).or_default() |= message.is_some();
                }
            }
            for file in &self.job.files {
                *active.files.entry(file.clone()).or_default() |= message.is_some();
            }
            for (file, failed) in active.files {
                let entry = file_entry(self.files, &file);
                entry.failed |= failed;
                if message.is_some() {
                    entry.message.clone_from(&message);
                }
                let _ = self.sender.send(TestEvent::FileFinished {
                    file,
                    failed: entry.failed,
                    message: entry.message.clone(),
                });
            }
        }
    }

    fn missing_tests(
        nodes: &[TestNode],
        names: &mut Vec<String>,
        job: &Job,
        reported: &HashMap<String, (PathBuf, Vec<String>)>,
        missing: &mut Vec<String>,
    ) {
        for node in nodes {
            let Some(name) = &node.name else { continue };
            names.push(name.clone());
            if node.children.is_empty() {
                let name = names.join("::");
                let selected = job.filters.is_empty()
                    || job.filters.iter().any(|filter| {
                        if job.exact {
                            name == *filter
                        } else {
                            name.contains(filter)
                        }
                    });
                if selected && !reported.contains_key(&name) {
                    missing.push(name);
                }
            } else {
                missing_tests(&node.children, names, job, reported, missing);
            }
            names.pop();
        }
    }

    fn file_entry<'a>(
        files: &'a mut BTreeMap<PathBuf, FileReport>,
        file: &Path,
    ) -> &'a mut FileReport {
        files.entry(file.to_owned()).or_insert_with(|| FileReport {
            path: file.to_owned(),
            failed: false,
            message: None,
            tests: Vec::new(),
        })
    }
}

#[cfg(unix)]
pub(crate) use local::run;
