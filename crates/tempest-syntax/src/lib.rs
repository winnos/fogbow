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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommentTokens {
    pub line: &'static str,
    pub block_open: &'static str,
    pub block_close: &'static str,
}
const SCRIPT_COMMENTS: CommentTokens = CommentTokens {
    line: "//",
    block_open: "/*",
    block_close: "*/",
};

#[derive(Debug)]
pub struct LanguageConfig {
    pub id: &'static str,
    pub comment_tokens: Option<CommentTokens>,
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
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["ts", "mts", "cts"],
            lsp_language_id: "typescript",
            grammar: tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            highlight_query: [javascript, typescript].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "tsx",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["tsx"],
            lsp_language_id: "typescriptreact",
            grammar: tree_sitter_typescript::LANGUAGE_TSX.into(),
            highlight_query: [javascript, jsx, typescript].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "javascript",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["js", "jsx", "mjs", "cjs"],
            lsp_language_id: "javascript",
            grammar: tree_sitter_javascript::LANGUAGE.into(),
            highlight_query: [javascript, jsx].join("\n"),
            servers: TYPESCRIPT_SERVERS,
        },
        LanguageConfig {
            id: "json",
            comment_tokens: None,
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

/// JSONC is enabled only for compiler configs and the two configured user files.
pub fn comment_tokens_for_path(
    path: impl AsRef<Path>,
    config_directory: Option<&Path>,
) -> Option<CommentTokens> {
    let path = path.as_ref();
    if let Some(tokens) = language_for_path(path).and_then(|language| language.comment_tokens) {
        return Some(tokens);
    }
    let compiler_config = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            ["tsconfig", "jsconfig"].iter().any(|stem| {
                name == format!("{stem}.json")
                    || (name.starts_with(&format!("{stem}.")) && name.ends_with(".json"))
            })
        });
    let user_config = config_directory.is_some_and(|directory| {
        ["settings.json", "keymap.json"].iter().any(|name| {
            let configured = directory.join(name);
            configured == path || configured.canonicalize().is_ok_and(|target| target == path)
        })
    });
    (compiler_config || user_config).then_some(SCRIPT_COMMENTS)
}
