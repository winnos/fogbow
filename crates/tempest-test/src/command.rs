use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{Runner, RunnerKind, cypress::Mode, detect::ancestry};

pub const DEBUG_TEST_TIMEOUT_MS: u64 = 86_400_000;
const MAX_DEBUG_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Build a Node entry and arguments for debugging a supported test file.
/// The runner entry must resolve within the project, including through symlinks.
/// Playwright uses a 1-based source line when supplied.
pub fn debug_command(
    project_root: &Path,
    runner: &Runner,
    file: &Path,
    line: Option<u32>,
    chains: &[Vec<String>],
    options: &RunnerOptions,
) -> Option<(PathBuf, Vec<OsString>)> {
    let mut args = match runner.kind {
        RunnerKind::Jest => vec!["--runTestsByPath".into()],
        RunnerKind::Vitest => vec!["run".into()],
        RunnerKind::Mocha => Vec::new(),
        RunnerKind::Playwright => vec!["test".into()],
        RunnerKind::Karma | RunnerKind::Cypress => return None,
        RunnerKind::Pytest => return None,
        RunnerKind::Cargo => return None,
    };
    let root = project_root.canonicalize().ok()?;
    let package_dir = runner.package_dir.canonicalize().ok()?;
    let file = file.canonicalize().ok()?;
    if !file.starts_with(&root) || !file.is_file() {
        return None;
    }
    let entry = runner_entry(&root, &package_dir, runner.kind)?;
    let playwright_line = line.filter(|&line| runner.kind == RunnerKind::Playwright && line > 0);
    if runner.kind == RunnerKind::Playwright {
        let mut pattern = String::new();
        regex_literal(&mut pattern, file.to_str()?);
        if let Some(line) = playwright_line {
            pattern.push(':');
            pattern.push_str(&line.to_string());
        }
        args.push(pattern.into());
    } else {
        args.push(file.into_os_string());
    }
    if !chains.is_empty() {
        let (flag, pattern) = match runner.kind {
            RunnerKind::Mocha => ("--grep", name_filter(runner.kind, chains)),
            RunnerKind::Playwright => ("-g", playwright_grep(chains)),
            _ => ("-t", name_filter(runner.kind, chains)),
        };
        args.extend([flag.into(), pattern.into()]);
    }
    match runner.kind {
        RunnerKind::Jest => args.extend([
            "-i".into(),
            format!("--testTimeout={DEBUG_TEST_TIMEOUT_MS}").into(),
        ]),
        RunnerKind::Vitest => args.push("--testTimeout=0".into()),
        RunnerKind::Mocha => args.extend(["--timeout".into(), "0".into()]),
        RunnerKind::Playwright => {
            args.extend(["--workers=1".into(), "--timeout=0".into()]);
            args.extend(playwright_options(options.headed, &options.projects));
        }
        RunnerKind::Karma | RunnerKind::Cypress => return None,
        RunnerKind::Pytest => return None,
        RunnerKind::Cargo => return None,
    }
    Some((entry, args))
}

/// Locate the in-project Playwright CLI for a package, including hoisted installations.
pub fn playwright_cli(project_root: &Path, package_dir: &Path) -> Option<PathBuf> {
    let root = project_root.canonicalize().ok()?;
    let package_dir = package_dir.canonicalize().ok()?;
    runner_entry(&root, &package_dir, RunnerKind::Playwright)
}

fn runner_entry(root: &Path, package_dir: &Path, kind: RunnerKind) -> Option<PathBuf> {
    ancestry(root, package_dir).find_map(|dir| debug_entry(root, dir, kind))
}

fn debug_entry(root: &Path, dir: &Path, kind: RunnerKind) -> Option<PathBuf> {
    let package = dir.join("node_modules").join(kind.package());
    let manifest = package.join("package.json").canonicalize().ok()?;
    if !manifest.starts_with(root) {
        return None;
    }
    let bytes = tempest_project::read_bounded(&manifest, MAX_DEBUG_MANIFEST_BYTES).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let bin = manifest.get("bin")?;
    let relative = bin.as_str().or_else(|| bin.get(kind.name())?.as_str())?;
    let entry = package.join(relative).canonicalize().ok()?;
    (entry.starts_with(root) && entry.is_file()).then_some(entry)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    All,
    File(PathBuf),
    Test { file: PathBuf, names: Vec<String> },
    Failed(Vec<(PathBuf, Vec<String>)>),
    PlaywrightFailed(Vec<PlaywrightFailureGroup>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaywrightFailureGroup {
    pub projects: Vec<String>,
    pub tests: Vec<(PathBuf, Vec<String>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunnerOptions {
    pub headed: bool,
    pub projects: Vec<String>,
    pub cargo_targets: Vec<crate::CargoTarget>,
    pub cargo_features: Vec<String>,
    pub cargo_workspace_root: Option<PathBuf>,
}

/// Build the runner's anchored name pattern for the supplied chains.
pub fn name_filter(kind: RunnerKind, chains: &[Vec<String>]) -> String {
    let joiner = match kind {
        RunnerKind::Jest | RunnerKind::Karma | RunnerKind::Mocha | RunnerKind::Cypress => " ",
        RunnerKind::Vitest => " > ",
        RunnerKind::Playwright => " › ",
        RunnerKind::Pytest => "::",
        RunnerKind::Cargo => "::",
    };
    let patterns = name_patterns(chains, joiner);
    match patterns.as_slice() {
        [] => "^$".into(),
        [one] => format!("^{one}$"),
        several => format!("^({})$", several.join("|")),
    }
}

fn playwright_grep(chains: &[Vec<String>]) -> String {
    let titles = name_patterns(chains, " ").join("|");
    format!(r"(^| )({titles})( @\S+)*$")
}

fn name_patterns(chains: &[Vec<String>], joiner: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for names in chains {
        let mut pattern = String::new();
        for (index, name) in names.iter().enumerate() {
            if index != 0 {
                pattern.push_str(joiner);
            }
            regex_literal(&mut pattern, name);
        }
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }
    patterns
}

pub(crate) struct Invocation {
    pub(crate) file: Option<PathBuf>,
    pub(crate) names: Vec<Vec<String>>,
    pub(crate) projects: Option<Vec<String>>,
}

pub(crate) fn invocations(scope: &Scope) -> Vec<Invocation> {
    match scope {
        Scope::All => vec![Invocation {
            file: None,
            names: Vec::new(),
            projects: None,
        }],
        Scope::File(file) => vec![Invocation {
            file: Some(file.clone()),
            names: Vec::new(),
            projects: None,
        }],
        Scope::Test { file, names } => vec![Invocation {
            file: Some(file.clone()),
            names: vec![names.clone()],
            projects: None,
        }],
        Scope::Failed(tests) => failed_invocations(tests, None),
        Scope::PlaywrightFailed(groups) => groups
            .iter()
            .flat_map(|group| failed_invocations(&group.tests, Some(group.projects.clone())))
            .collect(),
    }
}

fn failed_invocations(
    tests: &[(PathBuf, Vec<String>)],
    projects: Option<Vec<String>>,
) -> Vec<Invocation> {
    let mut order = Vec::new();
    let mut by_file = HashMap::<_, Vec<_>>::new();
    for (file, names) in tests {
        by_file
            .entry(file)
            .or_insert_with(|| {
                order.push(file);
                Vec::new()
            })
            .push(names.clone());
    }
    order
        .into_iter()
        .map(|file| {
            let mut names = by_file.remove(file).expect("file was grouped");
            if names.iter().any(Vec::is_empty) {
                names.clear();
            }
            Invocation {
                file: Some(file.clone()),
                names,
                projects: projects.clone(),
            }
        })
        .collect()
}

/// Construct argument lists for sequential runner invocations without using a shell.
/// Scoped Playwright arguments use the report path with a `test-list` extension.
/// Cypress arguments use e2e mode. `run` selects the mode from the project config.
/// Cargo currently has no invocations.
pub fn arguments(
    kind: RunnerKind,
    scope: &Scope,
    reporter: &Path,
    output: &Path,
    coverage: Option<&Path>,
) -> Vec<Vec<OsString>> {
    if kind == RunnerKind::Pytest {
        return vec![crate::pytest::arguments(scope)];
    }
    if kind == RunnerKind::Karma {
        return vec![karma_arguments(reporter)];
    }
    if kind == RunnerKind::Cargo {
        return Vec::new();
    }
    invocations(scope)
        .into_iter()
        .map(|invocation| {
            let list = (kind == RunnerKind::Playwright && invocation.file.is_some())
                .then(|| output.with_extension("test-list"));
            invocation.arguments(
                kind,
                reporter,
                output,
                list.as_deref(),
                coverage,
                &RunnerOptions::default(),
            )
        })
        .collect()
}

impl Invocation {
    pub(crate) fn arguments(
        &self,
        kind: RunnerKind,
        reporter: &Path,
        output: &Path,
        test_list: Option<&Path>,
        coverage: Option<&Path>,
        options: &RunnerOptions,
    ) -> Vec<OsString> {
        if kind == RunnerKind::Playwright {
            let projects = self.projects.as_deref().unwrap_or(&options.projects);
            let mut args = playwright_arguments(reporter, options.headed, projects);
            if let Some(list) = test_list {
                args.push(path_option("--test-list=", list));
            } else if let Some(pattern) = self.playwright_file_pattern() {
                args.push(pattern.into());
            }
            return args;
        }
        let mut args = match kind {
            RunnerKind::Jest => vec![
                "--json".into(),
                path_option("--outputFile=", output),
                "--testLocationInResults".into(),
                path_option("--reporters=", reporter),
            ],
            RunnerKind::Vitest => vec![
                "run".into(),
                path_option("--reporter=", reporter),
                "--reporter=json".into(),
                path_option("--outputFile.json=", output),
                "--includeTaskLocation".into(),
            ],
            RunnerKind::Mocha => vec!["--reporter".into(), reporter.as_os_str().to_owned()],
            RunnerKind::Karma => return karma_arguments(reporter),
            RunnerKind::Playwright => unreachable!("Playwright uses test lists"),
            RunnerKind::Cypress => return self.cypress_arguments(reporter, Mode::E2e),
            RunnerKind::Pytest => unreachable!("pytest uses exact nodeids"),
            RunnerKind::Cargo => unreachable!("Cargo does not use JavaScript runner arguments"),
        };
        if let Some(file) = &self.file {
            if kind == RunnerKind::Jest {
                args.push("--runTestsByPath".into());
            }
            args.push(file.as_os_str().to_owned());
        }
        if !self.names.is_empty() {
            let flag = if kind == RunnerKind::Mocha {
                "--grep"
            } else {
                "-t"
            };
            args.extend([flag.into(), name_filter(kind, &self.names).into()]);
        }
        if let Some(directory) = coverage {
            match kind {
                RunnerKind::Jest => args.extend([
                    "--coverage".into(),
                    "--coverageReporters=json".into(),
                    path_option("--coverageDirectory=", directory),
                ]),
                RunnerKind::Vitest => args.extend([
                    "--coverage.enabled=true".into(),
                    "--coverage.reporter=json".into(),
                    path_option("--coverage.reportsDirectory=", directory),
                    "--coverage.reportOnFailure=true".into(),
                ]),
                RunnerKind::Karma
                | RunnerKind::Mocha
                | RunnerKind::Playwright
                | RunnerKind::Cypress => {}
                RunnerKind::Pytest => {}
                RunnerKind::Cargo => {}
            }
        }
        args
    }

    pub(crate) fn cypress_arguments(&self, reporter: &Path, mode: Mode) -> Vec<OsString> {
        let mut args = vec![
            "run".into(),
            mode.flag().into(),
            "--reporter".into(),
            reporter.as_os_str().to_owned(),
        ];
        if let Some(file) = &self.file {
            args.extend(["--spec".into(), file.as_os_str().to_owned()]);
        }
        args
    }

    pub(crate) fn playwright_file_pattern(&self) -> Option<String> {
        let file = self.file.as_deref()?.to_str()?;
        if file.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return None;
        }
        let mut pattern = String::from("/^");
        regex_literal(&mut pattern, file);
        pattern.push_str("$(?![\\s\\S])/");
        Some(pattern)
    }

    pub(crate) fn playwright_list(&self, root: &Path) -> Option<String> {
        let relative = self.file.as_ref()?.strip_prefix(root).ok()?.to_str()?;
        let location_suffix = relative.rsplit_once(':').is_some_and(|(_, digits)| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        });
        if relative.is_empty()
            || relative.trim() != relative
            || relative.starts_with(['[', '#'])
            || relative.contains(['\n', '\r', '›', '>'])
            || location_suffix
        {
            return None;
        }

        if self.names.is_empty() {
            return Some(format!("{relative}\n"));
        }
        if self
            .names
            .iter()
            .flatten()
            .any(|name| name.is_empty() || name.trim() != name || name.contains(['›', '\n', '\r']))
        {
            return self.projects.is_none().then(|| format!("{relative}\n"));
        }

        let mut list = String::new();
        for names in &self.names {
            list.push_str(relative);
            for name in names {
                list.push_str(" › ");
                list.push_str(name);
            }
            list.push('\n');
        }
        Some(list)
    }
}

fn karma_arguments(reporter: &Path) -> Vec<OsString> {
    vec![
        "start".into(),
        reporter.with_file_name("karma.conf.cjs").into_os_string(),
        "--single-run".into(),
        "--no-auto-watch".into(),
    ]
}

pub(crate) fn playwright_arguments(
    reporter: &Path,
    headed: bool,
    projects: &[String],
) -> Vec<OsString> {
    let mut args = vec!["test".into(), path_option("--reporter=", reporter)];
    args.extend(playwright_options(headed, projects));
    args
}

fn playwright_options(headed: bool, projects: &[String]) -> Vec<OsString> {
    let mut args = Vec::new();
    if headed {
        args.push("--headed".into());
    }
    args.extend(
        projects
            .iter()
            .filter(|project| !project.is_empty())
            .map(|project| format!("--project={project}").into()),
    );
    args
}

#[derive(Clone, Copy)]
pub(crate) enum MochaCoverage {
    C8,
    Nyc,
}

impl MochaCoverage {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::C8 => "c8",
            Self::Nyc => "nyc",
        }
    }

    pub(crate) fn wrap(
        self,
        mocha: &Path,
        directory: &Path,
        args: impl IntoIterator<Item = OsString>,
    ) -> Vec<OsString> {
        let raw_option = match self {
            Self::C8 => "--temp-directory=",
            Self::Nyc => "--temp-dir=",
        };
        [
            "--reporter=json".into(),
            path_option("--report-dir=", directory),
            path_option(raw_option, &directory.join("raw")),
            mocha.as_os_str().to_owned(),
        ]
        .into_iter()
        .chain(args)
        .collect()
    }
}

fn regex_literal(pattern: &mut String, literal: &str) {
    for ch in literal.chars() {
        if r"\^$.|?*+()[]{}".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
}

fn path_option(prefix: &str, path: &Path) -> OsString {
    let mut option = OsString::from(prefix);
    option.push(path);
    option
}
