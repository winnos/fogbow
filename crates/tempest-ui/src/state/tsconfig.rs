//! Configuration discovery and ordering for Compile TypeScript.
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    One(PathBuf),
    Choose(Vec<PathBuf>),
    None,
}

pub(crate) fn is_tsconfig(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("tsconfig") && name.ends_with(".json"))
}

pub fn candidates(root: &Path) -> Vec<PathBuf> {
    root.canonicalize()
        .and_then(tempest_project::index_files)
        .unwrap_or_default()
        .into_iter()
        .filter(|path| is_tsconfig(path))
        .collect()
}

pub fn pick(candidates: &[PathBuf], active: Option<&Path>) -> Pick {
    match candidates {
        [] => return Pick::None,
        [one] => return Pick::One(one.clone()),
        _ => {}
    }
    let folder = active.and_then(Path::parent);
    if let Some(folder) = folder {
        for dir in folder.ancestors() {
            let mut nearest = candidates.iter().filter(|path| path.parent() == Some(dir));
            if let Some(first) = nearest.next() {
                if nearest.next().is_none() {
                    return Pick::One(first.clone());
                }
                break;
            }
        }
    }
    let mut choices = candidates.to_vec();
    choices.sort_by(|a, b| {
        let distance = |path: &Path| {
            let Some(folder) = folder else { return 0 };
            let parent = path.parent().unwrap_or(Path::new(""));
            let shared = folder
                .components()
                .zip(parent.components())
                .take_while(|(a, b)| a == b)
                .count();
            folder.components().count() + parent.components().count() - 2 * shared
        };
        distance(a).cmp(&distance(b)).then_with(|| a.cmp(b))
    });
    Pick::Choose(choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn candidates_find_named_configs_and_skip_ignored_and_dependency_folders() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            ".gitignore",
            "tsconfig.json",
            "src/tsconfig.build.json",
            "node_modules/typescript/tsconfig.json",
            "dist/tsconfig.json",
            "src/not-tsconfig.json",
            "tsconfig.json.bak",
        ] {
            let path = root.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, if name == ".gitignore" { "dist/\n" } else { "" }).unwrap();
        }
        assert_eq!(
            candidates(root.path()),
            paths(&["src/tsconfig.build.json", "tsconfig.json"])
        );
    }

    #[test]
    fn a_single_config_in_the_nearest_ancestor_wins() {
        let configs = paths(&["tsconfig.json", "api/tsconfig.build.json"]);
        assert_eq!(
            pick(&configs, Some(Path::new("api/src/main.ts"))),
            Pick::One("api/tsconfig.build.json".into())
        );
    }

    #[test]
    fn a_nearest_folder_with_two_configs_offers_choices_by_distance() {
        let configs = paths(&[
            "tsconfig.json",
            "api/tsconfig.json",
            "api/tsconfig.build.json",
        ]);
        assert_eq!(
            pick(&configs, Some(Path::new("api/src/main.ts"))),
            Pick::Choose(paths(&[
                "api/tsconfig.build.json",
                "api/tsconfig.json",
                "tsconfig.json"
            ]))
        );
    }

    #[test]
    fn remaining_choices_sort_by_path_distance_then_path() {
        let configs = paths(&[
            "web/tsconfig.json",
            "api/tests/tsconfig.json",
            "api/tools/tsconfig.json",
        ]);
        assert_eq!(
            pick(&configs, Some(Path::new("api/src/main.ts"))),
            Pick::Choose(paths(&[
                "api/tests/tsconfig.json",
                "api/tools/tsconfig.json",
                "web/tsconfig.json"
            ]))
        );
    }

    #[test]
    fn without_an_active_file_multiple_configs_are_choices() {
        let configs = paths(&["web/tsconfig.json", "api/tsconfig.json"]);
        assert_eq!(
            pick(&configs, None),
            Pick::Choose(paths(&["api/tsconfig.json", "web/tsconfig.json"]))
        );
    }

    #[test]
    fn without_an_active_file_one_config_is_used_directly() {
        assert_eq!(
            pick(&paths(&["api/tsconfig.json"]), None),
            Pick::One("api/tsconfig.json".into())
        );
    }

    #[test]
    fn without_configs_there_is_no_pick() {
        assert_eq!(pick(&[], Some(Path::new("main.ts"))), Pick::None);
    }
}
