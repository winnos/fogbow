use std::path::Path;

pub(crate) fn builder(root: &Path, include_node_modules: bool) -> ignore::WalkBuilder {
    let mut walker = ignore::WalkBuilder::new(root);
    walker
        .hidden(false)
        .parents(false)
        .ignore(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(move |entry| {
            entry.depth() == 0
                || (entry.file_name() != ".git"
                    && (include_node_modules || entry.file_name() != "node_modules"))
        });
    walker
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_modules_is_walked_only_on_request() {
        let project = tempfile::Builder::new()
            .prefix("Tempest Dự án thử ")
            .tempdir()
            .unwrap();
        let root = project.path();
        for path in ["src/a.ts", "src/node_modules/pkg/a.ts", "src/.git/a.ts"] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        for (include, expected) in [
            (false, vec!["src/a.ts"]),
            (true, vec!["src/a.ts", "src/node_modules/pkg/a.ts"]),
        ] {
            let mut paths: Vec<_> = builder(root, include)
                .build()
                .map(Result::unwrap)
                .filter(|entry| entry.file_type().unwrap().is_file())
                .map(|entry| entry.path().strip_prefix(root).unwrap().to_owned())
                .collect();
            paths.sort();
            assert_eq!(
                paths,
                expected
                    .into_iter()
                    .map(std::path::PathBuf::from)
                    .collect::<Vec<_>>()
            );
        }
    }
}
