//! Find's comma-separated mask and project-relative directory scope.
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Masks {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub directory: Option<PathBuf>,
}

pub fn parse(text: &str) -> Masks {
    let mut masks = Masks::default();
    let mut start = 0;
    let mut braces = 0usize;
    let mut class = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            '{' if !class => braces += 1,
            '}' if !class => braces = braces.saturating_sub(1),
            ',' if braces == 0 && !class => {
                masks.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    masks.push(&text[start..]);
    masks
}

impl Masks {
    fn push(&mut self, text: &str) {
        let text = text.trim();
        let (target, glob) = if let Some(excluded) = text.strip_prefix('!') {
            (&mut self.exclude, excluded.trim())
        } else {
            (&mut self.include, text)
        };
        if !glob.is_empty() {
            target.push(glob.to_owned());
        }
    }
}

/// Keep the root fixed so the walker still sees project-level ignore rules.
pub fn scoped(mut masks: Masks, directory: Option<&str>) -> Result<Masks, &'static str> {
    let Some(directory) = directory
        .map(|text| text.trim().trim_matches('/'))
        .filter(|d| !d.is_empty())
    else {
        return Ok(masks);
    };
    let mut prefix = String::new();
    let mut scope = PathBuf::new();
    for component in Path::new(directory).components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                scope.push(part);
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                for ch in part.to_string_lossy().chars() {
                    if matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '\\' | '!' | '#') {
                        prefix.push('\\');
                    }
                    prefix.push(ch);
                }
            }
            _ => return Err("Use a directory inside the project"),
        }
    }
    if prefix.is_empty() {
        return Ok(masks);
    }
    masks.directory = Some(scope);
    if masks.include.is_empty() {
        masks.include.push(format!("{prefix}/**"));
    } else {
        for glob in &mut masks.include {
            if !glob.starts_with('/') {
                *glob = format!("{prefix}/**/{glob}");
            }
        }
    }
    Ok(masks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_list_splits_into_includes() {
        assert_eq!(parse("*.ts,*.tsx").include, ["*.ts", "*.tsx"]);
    }

    #[test]
    fn a_bang_prefix_makes_an_exclude() {
        let masks = parse("*.ts,!*.spec.ts");
        assert_eq!(masks.include, ["*.ts"]);
        assert_eq!(masks.exclude, ["*.spec.ts"]);
    }

    #[test]
    fn braces_keep_their_commas() {
        let masks = parse("*.{js,ts},**/[a,b].tsx,!*.{spec,test}.ts");
        assert_eq!(masks.include, ["*.{js,ts}", "**/[a,b].tsx"]);
        assert_eq!(masks.exclude, ["*.{spec,test}.ts"]);
        assert_eq!(parse(r"a\,b.ts,*.md").include, [r"a\,b.ts", "*.md"]);
    }

    #[test]
    fn spaces_and_empty_pieces_are_dropped() {
        let masks = parse("   *.ts , , ! *.spec.ts, !,");
        assert_eq!(masks, parse("*.ts,!*.spec.ts"));
    }

    #[test]
    fn an_empty_mask_has_no_globs() {
        assert_eq!(parse(""), Masks::default());
    }

    #[test]
    fn a_directory_scopes_each_include() {
        let masks = scoped(parse("*.ts,*.md"), Some(" /src/core/ ")).unwrap();
        assert_eq!(masks.include, ["src/core/**/*.ts", "src/core/**/*.md"]);
    }

    #[test]
    fn a_directory_without_includes_scopes_everything_under_it() {
        let masks = scoped(Masks::default(), Some("src")).unwrap();
        assert_eq!(masks.include, ["src/**"]);
    }

    #[test]
    fn rooted_masks_are_not_prefixed_by_the_directory() {
        let masks = scoped(parse("/src/**/*.ts,*.md,!/src/**/*.spec.ts"), Some("src")).unwrap();
        assert_eq!(masks.include, ["/src/**/*.ts", "src/**/*.md"]);
        assert_eq!(masks.exclude, ["/src/**/*.spec.ts"]);
    }

    #[test]
    fn excludes_are_not_scoped() {
        let masks = scoped(parse("!*.spec.ts"), Some("src")).unwrap();
        assert_eq!(masks.exclude, ["*.spec.ts"]);
    }

    #[test]
    fn directory_names_are_literal_and_cannot_escape_the_project() {
        let masks = scoped(Masks::default(), Some("src/[test]")).unwrap();
        assert_eq!(masks.include, [r"src/\[test\]/**"]);
        assert!(scoped(Masks::default(), Some("src/../..")).is_err());
    }
}
