use std::collections::HashMap;
use std::sync::LazyLock;

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

use crate::{Class, ClassMode, CssModule, Location};

/// Controls the keys exposed by a CSS Module for a caller's bundler settings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Convention {
    AsIs,
    #[default]
    CamelCase,
    CamelCaseOnly,
    Dashes,
    DashesOnly,
}

/// One dotted-access completion with its first original class and all definitions.
#[derive(Debug, Eq, PartialEq)]
pub struct Completion {
    pub label: String,
    pub class: String,
    pub locations: Vec<Location>,
}

impl CssModule {
    /// Returns identifier labels matching the caller's typed prefix, in source order.
    pub fn completions(&self, convention: Convention, prefix: &str) -> Vec<Completion> {
        let exports = self.exports(convention);
        let mut matching: Vec<_> = exports
            .into_iter()
            .filter(|(label, _)| label.starts_with(prefix) && is_identifier(label))
            .collect();
        matching.sort_by(|(left, left_classes), (right, right_classes)| {
            let order = |label: &str, indices: &[usize]| {
                let first = indices[0];
                (first, self.classes()[first].name != label)
            };
            order(left, left_classes)
                .cmp(&order(right, right_classes))
                .then_with(|| left.cmp(right))
        });
        matching
            .into_iter()
            .map(|(label, indices)| Completion {
                label,
                class: self.classes()[indices[0]].name.clone(),
                locations: self.locations(&indices),
            })
            .collect()
    }

    /// Returns every local class location for the exact exported name.
    pub fn definitions(&self, name: &str, convention: Convention) -> Vec<Location> {
        self.exports(convention)
            .get(name)
            .map_or_else(Vec::new, |indices| self.locations(indices))
    }

    fn exports(&self, convention: Convention) -> HashMap<String, Vec<usize>> {
        let mut exports: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, class) in self.classes().iter().enumerate() {
            if class.mode == ClassMode::Local {
                for name in convention.names(class).into_iter().flatten() {
                    exports.entry(name).or_default().push(index);
                }
            }
        }
        exports
    }

    fn locations(&self, indices: &[usize]) -> Vec<Location> {
        let mut locations: Vec<_> = indices
            .iter()
            .flat_map(|&index| self.classes()[index].locations.iter().cloned())
            .collect();
        locations.sort_by_key(|location| location.range.start);
        locations
    }
}

impl Convention {
    fn names(self, class: &Class) -> [Option<String>; 2] {
        let name = &class.name;
        match self {
            Self::AsIs => [Some(name.clone()), None],
            Self::CamelCase | Self::Dashes => {
                let variant = variant(name, self == Self::CamelCase);
                [Some(name.clone()), (variant != *name).then_some(variant)]
            }
            Self::CamelCaseOnly | Self::DashesOnly => {
                [Some(variant(name, self == Self::CamelCaseOnly)), None]
            }
        }
    }
}

fn variant(name: &str, underscores: bool) -> String {
    let mut result = String::with_capacity(name.len());
    let mut separators = None;
    for (offset, ch) in name.char_indices() {
        if ch == '-' || (underscores && ch == '_') {
            separators.get_or_insert(offset);
        } else if separators.take().is_some() {
            result.extend(ch.to_uppercase());
        } else {
            result.push(ch);
        }
    }
    if let Some(offset) = separators {
        result.push_str(&name[offset..]);
    }
    result
}

fn is_identifier(name: &str) -> bool {
    if name.is_ascii() {
        let mut bytes = name.bytes();
        return bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'$' | b'_'))
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'$' | b'_'));
    }
    unicode_identifier(name)
}

fn unicode_identifier(name: &str) -> bool {
    // The JS grammar accepts a superset of identifier characters for recovery.
    // Apply the ECMAScript Unicode properties through its query matcher.
    static QUERY: LazyLock<Option<Query>> = LazyLock::new(|| {
        let language = tempest_syntax::language_for_path("identifier.js")?;
        Query::new(
            &language.grammar,
            r#"((property_identifier) @name
                (#match? @name "^[\\p{ID_Start}$_][\\p{ID_Continue}$\\u{200C}\\u{200D}]*$"))"#,
        )
        .ok()
    });
    let Some(query) = QUERY.as_ref() else {
        return false;
    };
    let Some(language) = tempest_syntax::language_for_path("identifier.js") else {
        return false;
    };
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar).is_err() {
        return false;
    }
    let source = format!("x.{name}");
    let Some(tree) = parser.parse(&source, None) else {
        return false;
    };
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.as_bytes());
    matches
        .next()
        .is_some_and(|matched| matched.captures()[0].node.byte_range() == (2..source.len()))
}
