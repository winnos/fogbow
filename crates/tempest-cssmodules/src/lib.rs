//! CSS Modules class extraction and source queries.

mod convention;
mod extract;
mod import;

pub use convention::{Completion, Convention};
pub use import::{CssModuleImport, MemberQuery, member_at};

use std::ops::Range;
use std::path::Path;

/// The stylesheet syntax used by a CSS Module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialect {
    Css,
    Scss,
    Less,
}

impl Dialect {
    /// Recognizes the supported CSS Module filename suffixes.
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        [
            (".module.css", Self::Css),
            (".module.scss", Self::Scss),
            (".module.less", Self::Less),
        ]
        .into_iter()
        .find_map(|(suffix, dialect)| name.ends_with(suffix).then_some(dialect))
    }
}

/// A class token in the original stylesheet. Lines and byte columns are zero-based.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Location {
    pub range: Range<usize>,
    pub line: usize,
    pub column: usize,
}

/// The CSS Modules scope of a class occurrence.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ClassMode {
    Local,
    Global,
}

/// The source of the names in a `composes` declaration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ComposesFrom {
    Local,
    Global,
    File(String),
}

/// A declared composition, without following references to other stylesheets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Composition {
    pub names: Vec<String>,
    pub from: ComposesFrom,
}

/// A decoded class name and its occurrences in one mode, in source order.
#[derive(Debug, Eq, PartialEq)]
pub struct Class {
    pub name: String,
    pub mode: ClassMode,
    pub locations: Vec<Location>,
    pub compositions: Vec<Composition>,
}

/// The classes found in caller-supplied stylesheet text.
#[derive(Debug)]
pub struct CssModule {
    classes: Vec<Class>,
}

impl CssModule {
    /// Extracts classes from style rules, including rules in incomplete editor buffers.
    pub fn parse(text: &str, dialect: Dialect) -> Self {
        Self {
            classes: extract::classes(text, dialect),
        }
    }

    /// Returns classes in first-occurrence order, including global classes for inspection.
    /// Only local classes are CSS Module exports.
    pub fn classes(&self) -> &[Class] {
        &self.classes
    }
}
