use std::path::Path;

pub fn is_test_path(path: &Path) -> bool {
    let Some(language) = tempest_syntax::language_for_path(path) else {
        return false;
    };
    language.id != "json"
        && (path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.ends_with(".test") || stem.ends_with(".spec"))
            || path
                .ancestors()
                .skip(1)
                .any(|parent| parent.file_name().is_some_and(|name| name == "__tests__")))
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
}
