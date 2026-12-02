use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub const NAME: &str = "Scratches";
const DIRECTORY: &str = "scratches";

pub fn directory(app_support: &Path) -> PathBuf {
    let root = app_support.join(DIRECTORY);
    root.canonicalize().unwrap_or_else(|_| {
        app_support
            .canonicalize()
            .map_or(root, |support| support.join(DIRECTORY))
    })
}

pub(crate) struct Language {
    pub label: String,
    pub extension: &'static str,
}

pub(crate) fn languages() -> &'static [Language] {
    static LANGUAGES: LazyLock<Vec<Language>> = LazyLock::new(|| {
        tempest_syntax::languages()
            .iter()
            .filter_map(|language| {
                let &extension = language.extensions.first()?;
                let name = match language.id {
                    "typescript" => "TypeScript".into(),
                    "javascript" => "JavaScript".into(),
                    id => id.to_ascii_uppercase(),
                };
                Some(Language {
                    label: format!("{name} (.{extension})"),
                    extension,
                })
            })
            .chain([Language {
                label: "Plain Text (.txt)".into(),
                extension: "txt",
            }])
            .collect()
    });
    &LANGUAGES
}

pub(crate) fn create(app_support: &Path, language: &Language) -> io::Result<PathBuf> {
    let root = app_support.join(DIRECTORY);
    fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let extension = language.extension;
    for number in 0_u64.. {
        let name = if number == 0 {
            format!("scratch.{extension}")
        } else {
            format!("scratch_{number}.{extension}")
        };
        let path = root.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

pub(crate) fn relative<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    let name = path.strip_prefix(root).ok()?;
    (name.components().count() == 1).then_some(Path::new(name.file_name()?))
}

pub fn display(root: &Path, path: &Path) -> Option<String> {
    Some(format!("{NAME}/{}", relative(root, path)?.display()))
}

pub(crate) fn list_files(root: &Path) -> io::Result<Vec<tempest_project::DirectoryEntry>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(tempest_project::DirectoryEntry {
                name: entry.file_name(),
                path: entry.path(),
                is_dir: false,
            });
        }
    }
    files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_names_fill_gaps_without_replacing_files() {
        let support = tempfile::tempdir().unwrap();
        let language = languages()
            .iter()
            .find(|row| row.extension == "ts")
            .unwrap();
        let first = create(support.path(), language).unwrap();
        assert!(first.ends_with("scratches/scratch.ts"));
        fs::write(&first, "keep this").unwrap();
        fs::write(first.with_file_name("scratch_2.ts"), "keep this too").unwrap();
        let gap = create(support.path(), language).unwrap();
        assert!(gap.ends_with("scratches/scratch_1.ts"));
        assert!(
            create(support.path(), language)
                .unwrap()
                .ends_with("scratches/scratch_3.ts")
        );
        assert_eq!(fs::read_to_string(first).unwrap(), "keep this");
    }

    #[test]
    fn scratch_display_matches_only_files_at_the_resolved_root() {
        let support = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(target.path(), support.path().join(DIRECTORY)).unwrap();
        let root = directory(support.path());
        assert_eq!(root, target.path().canonicalize().unwrap());
        assert_eq!(
            display(&root, &root.join("scratch.ts")).as_deref(),
            Some("Scratches/scratch.ts")
        );
        assert_eq!(display(&root, &root), None);
        assert_eq!(display(&root, &root.join("nested/scratch.ts")), None);
        assert_eq!(
            display(&root, &root.with_file_name("other").join("scratch.ts")),
            None
        );
    }

    #[test]
    fn scratch_languages_follow_syntax_and_include_plain_text() {
        let (plain, syntax) = languages().split_last().unwrap();
        assert_eq!(plain.label, "Plain Text (.txt)");
        assert_eq!(plain.extension, "txt");
        assert_eq!(syntax.len(), tempest_syntax::languages().len());
        for (row, language) in syntax.iter().zip(tempest_syntax::languages()) {
            assert_eq!(row.extension, language.extensions[0]);
            let path = PathBuf::from("scratch").with_extension(row.extension);
            assert_eq!(
                tempest_syntax::language_for_path(path).unwrap().id,
                language.id
            );
        }
    }

    #[test]
    fn scratch_listing_contains_only_regular_files_in_name_order() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("z.txt"), "").unwrap();
        fs::write(root.join("a.txt"), "").unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        std::os::unix::fs::symlink(root.join("a.txt"), root.join("alias.txt")).unwrap();
        let entries = list_files(root).unwrap();
        let names: Vec<_> = entries
            .iter()
            .map(|entry| entry.name.to_str().unwrap())
            .collect();
        assert_eq!(names, ["a.txt", "z.txt"]);
    }
}
