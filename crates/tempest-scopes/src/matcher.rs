use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use globset::{Candidate, GlobBuilder, GlobSet, GlobSetBuilder};
use regex::{Regex, RegexBuilder};
use unicode_normalization::UnicodeNormalization;

use crate::{Expr, PatternError, parse};

#[derive(Debug)]
pub struct Matcher {
    globs: GlobSet,
    scalar_globs: Vec<ScalarGlob>,
    expr: CompiledExpr,
}

#[derive(Debug)]
struct ScalarGlob {
    regex: Regex,
    file_name_only: bool,
}

struct AtomBuilder {
    globs: GlobSetBuilder,
    glob_count: usize,
    scalar_globs: Vec<ScalarGlob>,
}

#[derive(Clone, Copy, Debug)]
enum Atom {
    Glob(usize),
    Scalar(usize),
}

impl Atom {
    fn slot(self, glob_count: usize) -> usize {
        match self {
            Self::Glob(index) => index,
            Self::Scalar(index) => glob_count + index,
        }
    }
}

#[derive(Debug)]
enum CompiledExpr {
    Atom(Atom),
    Not(Box<CompiledExpr>),
    And(Vec<CompiledExpr>),
    Or(Vec<CompiledExpr>),
}

#[derive(Default)]
struct Scratch {
    hits: Vec<usize>,
    wide: Vec<bool>,
}

thread_local! {
    // GlobSet reports hits into a Vec. Reuse its capacity across paths.
    static SCRATCH: RefCell<Scratch> = const {
        RefCell::new(Scratch { hits: Vec::new(), wide: Vec::new() })
    };
}

impl Matcher {
    pub fn new(pattern: &str) -> Result<Self, PatternError> {
        let mut builder = AtomBuilder {
            globs: GlobSetBuilder::new(),
            glob_count: 0,
            scalar_globs: Vec::new(),
        };
        let expr = CompiledExpr::compile(parse(pattern)?, &mut builder)?;
        let globs = builder.globs.build().map_err(|error| PatternError {
            offset: 0,
            len: pattern.chars().count(),
            message: error.to_string(),
        })?;
        Ok(Self {
            globs,
            scalar_globs: builder.scalar_globs,
            expr,
        })
    }

    /// Match a project-relative file path.
    pub fn is_match(&self, relative: &Path) -> bool {
        let normalized = normalized_path(relative);
        let path = normalized.as_deref().map_or(relative, Path::new);
        let candidate = Candidate::new(path);

        SCRATCH.with_borrow_mut(|Scratch { hits, wide }| {
            let glob_count = self.globs.len();
            let atom_count = glob_count + self.scalar_globs.len();
            self.globs.matches_candidate_into(&candidate, hits);
            if !self.scalar_globs.is_empty() {
                let relative = path.to_str();
                #[cfg(windows)]
                let normalized_separators = relative.map(|path| path.replace('\\', "/"));
                #[cfg(windows)]
                let relative = normalized_separators.as_deref();
                let file_name = path.file_name().and_then(std::ffi::OsStr::to_str);
                hits.extend(
                    self.scalar_globs
                        .iter()
                        .enumerate()
                        .filter_map(|(index, glob)| {
                            let input = if glob.file_name_only {
                                file_name
                            } else {
                                relative
                            };
                            input
                                .is_some_and(|path| glob.regex.is_match(path))
                                .then_some(glob_count + index)
                        }),
                );
            }
            if atom_count <= u64::BITS as usize {
                let mask = hits.iter().fold(0_u64, |mask, &index| mask | (1 << index));
                self.expr
                    .evaluate(&|atom| mask & (1 << atom.slot(glob_count)) != 0)
            } else {
                wide.clear();
                wide.resize(atom_count, false);
                for &index in hits.iter() {
                    wide[index] = true;
                }
                self.expr.evaluate(&|atom| wide[atom.slot(glob_count)])
            }
        })
    }
}

fn normalized_path(path: &Path) -> Option<String> {
    path.to_str()
        .filter(|path| !path.is_ascii())
        .map(|path| path.nfc().collect())
}

// Reuse globset's translation for escapes, braces and recursive stars. Its byte
// regex escapes each UTF-8 byte, so restore those bytes before enabling Unicode.
fn scalar_regex(regex: &str) -> Option<String> {
    let mut bytes = regex.strip_prefix("(?-u)")?.bytes().peekable();
    let mut unicode = Vec::new();
    let mut in_class = false;
    let mut needs_scalars = false;
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => {
                let escaped = bytes.next().expect("globset emits complete escapes");
                if escaped == b'x' {
                    let digits = [bytes.next().unwrap(), bytes.next().unwrap()];
                    let hex = std::str::from_utf8(&digits).unwrap();
                    unicode.push(u8::from_str_radix(hex, 16).unwrap());
                } else {
                    unicode.extend([byte, escaped]);
                }
            }
            b'[' => {
                in_class = true;
                unicode.extend_from_slice(b"[[");
            }
            b']' if in_class => {
                in_class = false;
                // The only quantified class globset emits is `[^/]*` for `*`.
                needs_scalars |= bytes.peek() != Some(&b'*');
                unicode.extend_from_slice(b"]&&[^/]]");
            }
            _ => unicode.push(byte),
        }
    }
    needs_scalars.then(|| String::from_utf8(unicode).expect("globset encodes UTF-8 literals"))
}

impl CompiledExpr {
    fn compile(expr: Expr, builder: &mut AtomBuilder) -> Result<Self, PatternError> {
        let compiled = match expr {
            Expr::Glob {
                pattern,
                offset,
                len,
            } => {
                let mut normalized = String::new();
                let file_name_only = !pattern.contains('/');
                if file_name_only {
                    normalized.push_str("**/");
                }
                normalized.extend(pattern.strip_prefix('/').unwrap_or(&pattern).nfc());
                if pattern.ends_with('/') {
                    normalized.push_str("**");
                }
                let glob = GlobBuilder::new(&normalized)
                    .literal_separator(true)
                    .build()
                    .map_err(|error| PatternError {
                        offset,
                        len,
                        message: error.to_string(),
                    })?;
                if pattern.contains(['?', '['])
                    && let Some(regex) = scalar_regex(glob.regex())
                {
                    let regex = RegexBuilder::new(&regex)
                        .dot_matches_new_line(true)
                        .build()
                        .map_err(|error| PatternError {
                            offset,
                            len,
                            message: error.to_string(),
                        })?;
                    let index = builder.scalar_globs.len();
                    builder.scalar_globs.push(ScalarGlob {
                        regex,
                        file_name_only,
                    });
                    Self::Atom(Atom::Scalar(index))
                } else {
                    builder.globs.add(glob);
                    let index = builder.glob_count;
                    builder.glob_count += 1;
                    Self::Atom(Atom::Glob(index))
                }
            }
            Expr::Not(expr) => Self::Not(Box::new(Self::compile(*expr, builder)?)),
            Expr::And(terms) => Self::And(Self::compile_terms(terms, builder)?),
            Expr::Or(terms) => Self::Or(Self::compile_terms(terms, builder)?),
        };
        Ok(compiled)
    }

    fn compile_terms(
        terms: Vec<Expr>,
        builder: &mut AtomBuilder,
    ) -> Result<Vec<Self>, PatternError> {
        terms
            .into_iter()
            .map(|term| Self::compile(term, builder))
            .collect()
    }

    fn evaluate(&self, matched: &impl Fn(Atom) -> bool) -> bool {
        match self {
            Self::Atom(index) => matched(*index),
            Self::Not(expr) => !expr.evaluate(matched),
            Self::And(terms) => terms.iter().all(|term| term.evaluate(matched)),
            Self::Or(terms) => terms.iter().any(|term| term.evaluate(matched)),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Membership {
    All,
    Pattern(Arc<Matcher>),
    Paths(Arc<HashSet<PathBuf>>),
}

impl Membership {
    pub fn contains(&self, relative: &Path) -> bool {
        match self {
            Self::All => true,
            Self::Pattern(matcher) => matcher.is_match(relative),
            Self::Paths(paths) => {
                paths.contains(relative)
                    || normalized_path(relative)
                        .is_some_and(|path| paths.contains(Path::new(&path)))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BuiltIn {
    ProjectFiles,
    OpenFiles,
    CurrentFile,
    ChangedFiles,
    Tests,
}

impl BuiltIn {
    pub const ALL: [Self; 5] = [
        Self::ProjectFiles,
        Self::OpenFiles,
        Self::CurrentFile,
        Self::ChangedFiles,
        Self::Tests,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ProjectFiles => "Project Files",
            Self::OpenFiles => "Open Files",
            Self::CurrentFile => "Current File",
            Self::ChangedFiles => "Changed Files",
            Self::Tests => "Tests",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ScopeRef {
    BuiltIn(BuiltIn),
    User(String),
}

pub const TESTS_PATTERN: &str =
    "*.test.* || *.spec.* || *.cy.* || **/__tests__/** || **/test/** || **/tests/**";

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(matcher: &Matcher, path: &str) -> bool {
        matcher.is_match(Path::new(path))
    }

    #[test]
    fn an_atom_without_a_slash_matches_the_file_name_at_any_depth() {
        let matcher = Matcher::new("main.ts").unwrap();
        assert!(matches(&matcher, "main.ts"));
        assert!(matches(&matcher, "src/deep/main.ts"));
        assert!(!matches(&matcher, "main.ts/helper"));
        assert!(!matches(&matcher, "src/not_main.ts"));
    }

    #[test]
    fn an_atom_with_a_slash_is_anchored_at_the_root_and_a_leading_slash_is_optional() {
        for pattern in ["src/main.ts", "/src/main.ts"] {
            let matcher = Matcher::new(pattern).unwrap();
            assert!(matches(&matcher, "src/main.ts"));
            assert!(!matches(&matcher, "pkg/src/main.ts"));
        }
        let matcher = Matcher::new("/main.ts").unwrap();
        assert!(matches(&matcher, "main.ts"));
        assert!(!matches(&matcher, "src/main.ts"));
    }

    #[test]
    fn a_trailing_slash_means_everything_under() {
        let matcher = Matcher::new("src/").unwrap();
        assert!(matches(&matcher, "src/main.ts"));
        assert!(matches(&matcher, "src/deep/main.ts"));
        assert!(!matches(&matcher, "src"));
        assert!(!matches(&matcher, "pkg/src/main.ts"));
    }

    #[test]
    fn star_stays_in_one_segment_and_double_star_crosses() {
        let one = Matcher::new("src/*.ts").unwrap();
        let many = Matcher::new("src/**/*.ts").unwrap();
        for matcher in [&one, &many] {
            assert!(matches(matcher, "src/main.ts"));
        }
        assert!(!matches(&one, "src/deep/main.ts"));
        assert!(matches(&many, "src/deep/main.ts"));
    }

    #[test]
    fn matching_is_case_sensitive() {
        let matcher = Matcher::new("*.ts").unwrap();
        assert!(matches(&matcher, "main.ts"));
        assert!(!matches(&matcher, "main.TS"));
    }

    #[test]
    fn the_request_example_excludes_test_files() {
        let matcher = Matcher::new("src/**/*.ts && !**/*.test.ts").unwrap();
        assert!(matches(&matcher, "src/deep/file.ts"));
        assert!(!matches(&matcher, "src/deep/file.test.ts"));
        assert!(!matches(&matcher, "file.ts"));
    }

    #[test]
    fn nfd_paths_match_nfc_patterns() {
        let folder = "tiếng";
        let decomposed: String = folder.nfd().collect();
        assert_ne!(folder, decomposed);
        let matcher = Matcher::new(&format!("{folder}/**")).unwrap();
        assert!(matches(&matcher, &format!("{decomposed}/main.ts")));
        let matcher = Matcher::new(&format!("{decomposed}/**")).unwrap();
        assert!(matches(&matcher, &format!("{folder}/main.ts")));
    }

    #[test]
    fn an_invalid_glob_is_positioned_at_its_atom() {
        let error = Matcher::new("tiếng/** || [").unwrap_err();
        assert_eq!((error.offset, error.len), (12, 1));
        let glob_error = GlobBuilder::new("**/[")
            .literal_separator(true)
            .build()
            .unwrap_err();
        assert_eq!(error.message, glob_error.to_string());
    }

    #[test]
    fn more_than_64_atoms_still_evaluate() {
        let terms = (0..65).map(|n| format!("file-{n}.ts")).collect::<Vec<_>>();
        let matcher = Matcher::new(&format!("({}) && !file-1.ts", terms.join(" || "))).unwrap();
        assert!(matches(&matcher, "src/file-64.ts"));
        assert!(matches(&matcher, "src/file-0.ts"));
        assert!(!matches(&matcher, "src/file-1.ts"));
        assert!(!matches(&matcher, "src/file-65.ts"));
    }

    #[test]
    fn the_tests_pattern_matches_each_documented_convention() {
        let matcher = Matcher::new(TESTS_PATTERN).unwrap();
        for path in [
            "a.test.ts",
            "src/b.spec.ts",
            "src/c.cy.ts",
            "__tests__/model.ts",
            "src/test/deep/util.ts",
            "tests/helper.ts",
        ] {
            assert!(matches(&matcher, path), "{path}");
        }
        assert!(!matches(&matcher, "src/latest.ts"));
    }

    #[test]
    fn membership_covers_all_pattern_and_paths() {
        let path = Path::new("src/main.ts");
        let other = Path::new("src/helper.ts");
        assert!(Membership::All.contains(path));
        assert!(Membership::All.contains(other));
        let pattern = Membership::Pattern(Arc::new(Matcher::new("main.ts").unwrap()));
        assert!(pattern.contains(path));
        assert!(!pattern.contains(other));
        let paths = Membership::Paths(Arc::new(HashSet::from([path.to_owned()])));
        assert!(paths.contains(path));
        assert!(!paths.contains(other));
    }
}
