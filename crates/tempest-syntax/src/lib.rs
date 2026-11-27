//! Language and server definitions shared by parsing and application wiring.
//! Server definitions are plain data; this crate does not launch processes.

use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tree_sitter::Language;

mod parse;
pub use parse::{SyntaxState, TreeSnapshot};
mod highlight;
pub mod structure;
pub use highlight::{Highlighter, Span, Token, shift_spans};
pub use structure::{FoldCandidate, fold_candidates, fold_candidates_all};
mod usage;
pub use usage::{UsageKind, usage_kind, usage_kinds};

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

fn javascript_config(lsp_language_id: &'static str) -> LanguageConfig {
    LanguageConfig {
        id: "javascript",
        comment_tokens: Some(SCRIPT_COMMENTS),
        extensions: &["js", "jsx", "mjs", "cjs"],
        lsp_language_id,
        grammar: tree_sitter_javascript::LANGUAGE.into(),
        highlight_query: [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        ]
        .join("\n"),
        servers: TYPESCRIPT_SERVERS,
    }
}

static JSX: LazyLock<LanguageConfig> = LazyLock::new(|| javascript_config("javascriptreact"));

static LANGUAGES: LazyLock<[LanguageConfig; 6]> = LazyLock::new(|| {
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
        javascript_config("javascript"),
        LanguageConfig {
            id: "json",
            comment_tokens: None,
            extensions: &["json"],
            lsp_language_id: "json",
            grammar: tree_sitter_json::LANGUAGE.into(),
            highlight_query: tree_sitter_json::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "jsonc",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["jsonc"],
            lsp_language_id: "jsonc",
            grammar: tree_sitter_json::LANGUAGE.into(),
            highlight_query: tree_sitter_json::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "json5",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["json5"],
            lsp_language_id: "json5",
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
    if extension == "jsx" {
        return Some(&JSX);
    }
    languages()
        .iter()
        .find(|language| language.extensions.contains(&extension))
}

pub fn is_json_family(id: &str) -> bool {
    matches!(id, "json" | "jsonc" | "json5")
}

#[cfg(test)]
#[test]
fn jsx_files_announce_javascriptreact_to_the_server() {
    let jsx = language_for_path("view.jsx").unwrap();
    assert_eq!(jsx.lsp_language_id, "javascriptreact");
    for extension in ["js", "mjs", "cjs"] {
        let js = language_for_path(format!("view.{extension}")).unwrap();
        assert_eq!(js.lsp_language_id, "javascript", "{extension}");
        assert_eq!(jsx.id, js.id);
        assert_eq!(jsx.comment_tokens, js.comment_tokens);
        assert_eq!(jsx.grammar, js.grammar);
        assert_eq!(jsx.highlight_query, js.highlight_query);
        assert_eq!(jsx.servers, js.servers);
    }
}

/// Config identities are resolved on the configuration/document I/O path.
#[derive(Clone, Debug)]
pub struct CommentConfigPaths {
    directory: PathBuf,
    paths: Vec<PathBuf>,
}
impl CommentConfigPaths {
    pub fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
            paths: ["settings.json", "keymap.json"]
                .map(|name| directory.join(name))
                .to_vec(),
        }
    }
    pub fn resolve(directory: &Path) -> Self {
        let mut paths = Self::new(directory);
        // Missing files may be created after this snapshot. Preserve both
        // names through a symlinked parent directory as well as target aliases.
        if let Ok(directory) = config_identity::resolve(directory) {
            paths
                .paths
                .extend(["settings.json", "keymap.json"].map(|name| directory.join(name)));
        }
        for index in 0..2 {
            if let Ok(target) = config_identity::resolve(&paths.paths[index]) {
                paths.paths.push(target);
            }
        }
        paths
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

/// JSONC is enabled only for compiler configs and the two configured user files.
/// Querying a resolved snapshot never accesses the filesystem.
pub fn comment_tokens_for_path(
    path: impl AsRef<Path>,
    config_paths: Option<&CommentConfigPaths>,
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
    let user_config = config_paths.is_some_and(|config| config.paths.iter().any(|p| p == path));
    (compiler_config || user_config).then_some(SCRIPT_COMMENTS)
}

#[cfg(any(test, feature = "test-support"))]
pub use config_identity::reads as config_identity_reads;

mod config_identity {
    use std::path::{Path, PathBuf};

    #[cfg(any(test, feature = "test-support"))]
    thread_local! {
        static CONFIG_IDENTITY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reads() -> usize {
        CONFIG_IDENTITY_READS.with(std::cell::Cell::get)
    }

    pub(super) fn resolve(path: &Path) -> std::io::Result<PathBuf> {
        #[cfg(any(test, feature = "test-support"))]
        CONFIG_IDENTITY_READS.with(|reads| reads.set(reads.get() + 1));
        path.canonicalize()
    }
}
