use std::path::{Path, PathBuf};

pub fn is_test_path(path: &Path) -> bool {
    is_script_path(path)
        && (path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(subject_stem)
            .is_some()
            || tests_directory(path).is_some())
}

fn is_script_language(language: &tempest_syntax::LanguageConfig) -> bool {
    matches!(language.id, "javascript" | "typescript" | "tsx")
}

pub(crate) fn is_script_path(path: &Path) -> bool {
    tempest_syntax::language_for_path(path).is_some_and(is_script_language)
}

fn subject_stem(stem: &str) -> Option<&str> {
    stem.strip_suffix(".test")
        .or_else(|| stem.strip_suffix(".spec"))
}

fn tests_directory(path: &Path) -> Option<&Path> {
    path.ancestors()
        .skip(1)
        .find(|parent| parent.file_name().is_some_and(|name| name == "__tests__"))
}

pub fn counterparts(
    root: &Path,
    path: &Path,
    resolve: impl Fn(&Path) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    if !path.starts_with(root) || !is_script_path(path) {
        return Vec::new();
    }
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Vec::new();
    };
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap();
    let siblings = tempest_syntax::languages()
        .iter()
        .filter(|language| is_script_language(language))
        .flat_map(|language| language.extensions.iter().copied())
        .filter(|sibling| *sibling != extension);
    let test_directory = tests_directory(path).filter(|dir| dir.starts_with(root) && *dir != root);
    let subject_stem = subject_stem(stem);
    let subject_dir = test_directory
        .map(|directory| {
            directory
                .parent()
                .unwrap()
                .join(parent.strip_prefix(directory).unwrap())
        })
        .unwrap_or_else(|| parent.to_owned());
    let mut found = Vec::new();
    let mut add_candidate = |candidate: PathBuf| {
        if candidate.starts_with(root)
            && let Some(resolved) = resolve(&candidate)
            && resolved.starts_with(root)
        {
            found.push(resolved);
        }
    };
    for extension in std::iter::once(extension).chain(siblings) {
        if test_directory.is_some() || subject_stem.is_some() {
            let name = subject_stem.unwrap_or(stem);
            add_candidate(subject_dir.join(format!("{name}.{extension}")));
        } else {
            let sibling_names = [
                format!("{stem}.test.{extension}"),
                format!("{stem}.spec.{extension}"),
            ];
            for name in &sibling_names {
                add_candidate(parent.join(name));
            }
            let plain_name = format!("{stem}.{extension}");
            for ancestor in parent.ancestors().take_while(|dir| dir.starts_with(root)) {
                let relative = parent.strip_prefix(ancestor).expect("ancestor of parent");
                let directory = ancestor.join("__tests__").join(relative);
                for name in std::iter::once(&plain_name).chain(&sibling_names) {
                    add_candidate(directory.join(name));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spec_and_tests_directory_paths_match() {
        for path in [
            "src/math.test.js",
            "src/math.spec.tsx",
            "src/math.spec.mts",
            "src/__tests__/nested/math.cjs",
        ] {
            assert!(is_test_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn plain_sources_and_other_extensions_do_not_match() {
        for path in [
            "src/math.ts",
            "src/math.test.data.ts",
            "src/math.example.test.json",
            "src/__tests__/math.txt",
            "src/not__tests__/math.js",
        ] {
            assert!(!is_test_path(Path::new(path)), "{path}");
        }
    }

    fn matches(path: &str, files: &[&str]) -> Vec<PathBuf> {
        counterparts(Path::new(""), Path::new(path), |candidate| {
            files
                .iter()
                .any(|file| candidate == Path::new(file))
                .then(|| candidate.to_owned())
        })
    }

    #[test]
    fn a_subject_finds_its_test_and_spec_siblings() {
        let expected = ["src/math.cost.test.ts", "src/math.cost.spec.ts"];
        assert_eq!(
            matches("src/math.cost.ts", &expected),
            expected.map(PathBuf::from)
        );
    }

    #[test]
    fn a_subject_finds_tests_in_the_tests_directory() {
        let expected = ["src/__tests__/math.js", "src/__tests__/math.test.js"];
        assert_eq!(
            matches("src/math.js", &expected),
            expected.map(PathBuf::from)
        );
    }

    #[test]
    fn nested_tests_and_subjects_find_each_other_through_ancestor_tests_directories() {
        let subject = "src/nested/deep/math.ts";
        for test in [
            "src/__tests__/nested/deep/math.spec.ts",
            "src/nested/__tests__/deep/math.test.ts",
        ] {
            assert_eq!(matches(test, &[subject]), [PathBuf::from(subject)]);
            assert_eq!(matches(subject, &[test]), [PathBuf::from(test)]);
        }
    }

    #[test]
    fn a_test_strips_its_infix() {
        for test in ["src/math.cost.test.ts", "src/math.cost.spec.ts"] {
            assert_eq!(
                matches(test, &["src/math.cost.ts"]),
                [PathBuf::from("src/math.cost.ts")]
            );
        }
    }

    #[test]
    fn a_test_in_the_tests_directory_maps_to_the_parent() {
        for (test, subject) in [
            ("src/__tests__/math.ts", "src/math.ts"),
            ("src/__tests__/math.test.ts", "src/math.ts"),
            ("src/__tests__/nested/math.spec.ts", "src/nested/math.ts"),
        ] {
            assert_eq!(matches(test, &[subject]), [PathBuf::from(subject)]);
        }
    }

    #[test]
    fn sibling_extensions_are_tried_after_the_exact_one() {
        let tests = [
            "src/__tests__/math.mjs",
            "src/math.test.ts",
            "src/math.spec.cjs",
        ];
        assert_eq!(matches("src/math.mjs", &tests), tests.map(PathBuf::from));
        let subjects = ["src/math.mjs", "src/math.ts", "src/math.cjs"];
        assert_eq!(
            matches("src/math.test.mjs", &subjects),
            subjects.map(PathBuf::from)
        );
    }

    #[test]
    fn no_counterpart_is_empty() {
        assert!(matches("src/math.ts", &["src/other.test.ts"]).is_empty());
        assert!(matches("src/math.test.ts", &["src/math.json"]).is_empty());
        assert!(matches("src/math.json", &["src/math.test.ts"]).is_empty());
    }
}
