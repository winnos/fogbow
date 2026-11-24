use std::{
    collections::HashSet,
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
        RunnerKind::Jest => " ",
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

/// Construct runner arguments without re-encoding file paths or using a shell.
pub fn arguments(kind: RunnerKind, scope: &Scope, reporter: &Path, output: &Path) -> Vec<OsString> {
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
    };
    if kind == RunnerKind::Jest && !matches!(scope, Scope::All) {
        args.push("--runTestsByPath".into());
    }
    match scope {
        Scope::All => {}
        Scope::File(file) => args.push(file.as_os_str().to_owned()),
        Scope::Test { file, names } => {
            args.push(file.as_os_str().to_owned());
            args.extend([
                "-t".into(),
                name_filter(kind, std::slice::from_ref(names)).into(),
            ]);
        }
        Scope::Failed(tests) => {
            let mut files = HashSet::new();
            for (file, _) in tests {
                if files.insert(file) {
                    args.push(file.as_os_str().to_owned());
                }
            }
            if !tests.is_empty() && tests.iter().all(|(_, names)| !names.is_empty()) {
                let chains: Vec<_> = tests.iter().map(|(_, names)| names.clone()).collect();
                args.extend(["-t".into(), name_filter(kind, &chains).into()]);
            }
        }
    }
    args
}

fn path_option(prefix: &str, path: &Path) -> OsString {
    let mut option = OsString::from(prefix);
    option.push(path);
    option
}
