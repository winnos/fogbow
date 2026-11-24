use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::RunnerKind;

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    All,
    File(PathBuf),
    Test { file: PathBuf, names: Vec<String> },
    Failed(Vec<(PathBuf, Vec<String>)>),
}

/// Build the runner's anchored name pattern for the supplied chains.
pub fn name_filter(kind: RunnerKind, chains: &[Vec<String>]) -> String {
    let joiner = match kind {
        RunnerKind::Jest | RunnerKind::Mocha => " ",
        RunnerKind::Vitest => " > ",
    };
    let mut patterns = Vec::new();
    for names in chains {
        let mut pattern = String::new();
        for (index, name) in names.iter().enumerate() {
            if index != 0 {
                pattern.push_str(joiner);
            }
            for ch in name.chars() {
                if r"\^$.|?*+()[]{}".contains(ch) {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
        }
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }
    match patterns.as_slice() {
        [] => "^$".into(),
        [one] => format!("^{one}$"),
        several => format!("^({})$", several.join("|")),
    }
}

pub(crate) struct Invocation {
    pub(crate) file: Option<PathBuf>,
    pub(crate) names: Vec<Vec<String>>,
}

pub(crate) fn invocations(scope: &Scope) -> Vec<Invocation> {
    match scope {
        Scope::All => vec![Invocation {
            file: None,
            names: Vec::new(),
        }],
        Scope::File(file) => vec![Invocation {
            file: Some(file.clone()),
            names: Vec::new(),
        }],
        Scope::Test { file, names } => vec![Invocation {
            file: Some(file.clone()),
            names: vec![names.clone()],
        }],
        Scope::Failed(tests) => {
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
                    }
                })
                .collect()
        }
    }
}

/// Construct argument lists for sequential runner invocations without using a shell.
pub fn arguments(
    kind: RunnerKind,
    scope: &Scope,
    reporter: &Path,
    output: &Path,
) -> Vec<Vec<OsString>> {
    invocations(scope)
        .into_iter()
        .map(|invocation| invocation.arguments(kind, reporter, output))
        .collect()
}

impl Invocation {
    pub(crate) fn arguments(
        &self,
        kind: RunnerKind,
        reporter: &Path,
        output: &Path,
    ) -> Vec<OsString> {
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
        args
    }
}

fn path_option(prefix: &str, path: &Path) -> OsString {
    let mut option = OsString::from(prefix);
    option.push(path);
    option
}
