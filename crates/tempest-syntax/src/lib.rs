//! Language and server definitions shared by parsing and application wiring.
//! Server definitions are plain data; this crate does not launch processes.

use std::{path::Path, sync::LazyLock};
use tree_sitter::Language;

mod parse;
pub use parse::{SyntaxState, TreeSnapshot};
mod highlight;
pub mod structure;
pub use highlight::{Highlighter, Span, Token, shift_spans};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServerDefinition {
    pub id: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug)]
pub struct LanguageConfig {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    pub lsp_language_id: &'static str,
    pub grammar: Language,
    pub highlight_query: String,
    pub servers: &'static [ServerDefinition],
}

const TYPESCRIPT_SERVERS: &[ServerDefinition] = &[ServerDefinition {
    id: "typescript-language-server",
    command: "typescript-language-server",
    args: &["--stdio"],
}];

static LANGUAGES: LazyLock<[LanguageConfig; 4]> = LazyLock::new(|| {
    let javascript = tree_sitter_javascript::HIGHLIGHT_QUERY;
    let jsx = tree_sitter_javascript::JSX_HIGHLIGHT_QUERY;
    let typescript = tree_sitter_typescript::HIGHLIGHTS_QUERY;
    [
        LanguageConfig {
            id: "typescript",
            extensions: &["ts", "mts", "cts"],
            lsp_language_id: "typescript",
            grammar: tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            highlight_query: [javascript, typescript].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "tsx",
            extensions: &["tsx"],
            lsp_language_id: "typescriptreact",
            grammar: tree_sitter_typescript::LANGUAGE_TSX.into(),
            highlight_query: [javascript, jsx, typescript].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "javascript",
            extensions: &["js", "jsx", "mjs", "cjs"],
            lsp_language_id: "javascript",
            grammar: tree_sitter_javascript::LANGUAGE.into(),
            highlight_query: [javascript, jsx].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "json",
            extensions: &["json"],
            lsp_language_id: "json",
            grammar: tree_sitter_json::LANGUAGE.into(),
            highlight_query: tree_sitter_json::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
    ]
});

pub fn languages() -> &'static [LanguageConfig] {
    &*LANGUAGES
}

pub fn language_for_path(path: impl AsRef<Path>) -> Option<&'static LanguageConfig> {
    let extension = path.as_ref().extension()?.to_str()?;
    languages()
        .iter()
        .find(|language| language.extensions.contains(&extension))
}
