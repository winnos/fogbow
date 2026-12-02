//! The local Tailwind diagnostic and its stylesheet lookup.
use super::{
    css_definitions::Index,
    diagnostics::{Diagnostic, Severity},
};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use tempest_lsp::lifecycle::ServerId;

pub(crate) const SERVER: ServerId = ServerId(u64::MAX - 4);
pub(crate) const CODE: &str = "unknownClass";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lint {
    Hint,
    Off,
}

pub(crate) fn diagnostic(token: &str, range: Range<usize>) -> Diagnostic {
    Diagnostic::local(
        SERVER,
        range,
        Severity::Hint,
        "tailwindcss",
        Some(CODE.into()),
        format!("Unknown class `{token}`"),
    )
}

pub(crate) fn defined(index: Option<&Index>, token: &str) -> bool {
    index.is_some_and(|index| index.contains_class(token) || index.contains_class(base(token)))
}

fn base(token: &str) -> &str {
    let mut depth = 0usize;
    let mut offset = 0;
    let mut escaped = false;
    let mut quote = None;
    for (index, ch) in token.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if let Some(delimiter) = quote {
            if delimiter == ch {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' if depth != 0 => quote = Some(ch),
                '[' | '(' => depth += 1,
                ']' | ')' => depth = depth.saturating_sub(1),
                ':' if depth == 0 => offset = index + 1,
                _ => {}
            }
        }
    }
    &token[offset..]
}

#[cfg(test)]
mod tests {
    use super::base;

    #[test]
    fn variants_ignore_colons_in_arbitrary_values_and_modifiers() {
        assert_eq!(base("[&:nth-child(2)]:md:card"), "card");
        assert_eq!(
            base("md:content-['right]:left']"),
            "content-['right]:left']"
        );
        assert_eq!(
            base("hover:bg-(color:--accent)/50"),
            "bg-(color:--accent)/50"
        );
        assert_eq!(base("bg-red-500/50"), "bg-red-500/50");
    }
}
