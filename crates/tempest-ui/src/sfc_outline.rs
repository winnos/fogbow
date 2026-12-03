//! Adapter from the syntax block outline to the shared Structure model.

use crate::{state::outline::OutlineData, web_outline::outline_data};
use std::path::Path;
use tempest_syntax::{
    SyntaxState, language_for_path,
    sfc::{self, Flavour},
};
use tempest_text::Buffer;

pub(crate) fn supports(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("vue" | "svelte")
    )
}

pub(crate) fn build(path: &Path, source: &str) -> OutlineData {
    let buffer = Buffer::new(source);
    let result = language_for_path(path).and_then(|language| {
        let flavour = Flavour::for_language(language.id)?;
        let html = SyntaxState::new(language, &buffer).ok()?;
        let blocks = sfc::split(html.tree(), &buffer, flavour);
        Some(sfc::outline(&blocks, html.tree(), &buffer))
    });
    let (symbols, truncated) = result.unwrap_or_default();
    outline_data(symbols, truncated)
}

#[cfg(test)]
#[path = "sfc_outline_tests.rs"]
mod sfc_outline_tests;
