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

mod regions;
pub mod sticky;
pub use highlight::{Highlighter, Span, Token, shift_spans};
pub use structure::{FoldCandidate, fold_candidates, fold_candidates_all};
mod usage;
pub use usage::{UsageKind, usage_kind, usage_kinds};
pub mod declaration;
pub mod probe;

pub mod members;

pub mod statement;
pub mod top_level;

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

const HASH_COMMENTS: CommentTokens = CommentTokens {
    line: "#",
    block_open: "",
    block_close: "",
};

static LANGUAGES: LazyLock<[LanguageConfig; 17]> = LazyLock::new(|| {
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
        LanguageConfig {
            id: "css",
            comment_tokens: None,
            extensions: &["css"],
            lsp_language_id: "css",
            grammar: tree_sitter_css::LANGUAGE.into(),
            highlight_query: tree_sitter_css::HIGHLIGHTS_QUERY.to_owned(),
            servers: CSS_SERVERS,
        },
        LanguageConfig {
            id: "scss",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["scss"],
            lsp_language_id: "scss",
            grammar: tree_sitter_scss::language(),
            highlight_query: [
                tree_sitter_css::HIGHLIGHTS_QUERY,
                tree_sitter_scss::HIGHLIGHTS_QUERY,
                // The grammar aliases declaration names to property_name.
                r#"((property_name) @variable (#match? @variable "^[$]"))"#,
            ]
            .join("\n"),
            servers: CSS_SERVERS,
        },
        LanguageConfig {
            id: "less",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["less"],
            lsp_language_id: "less",
            grammar: tree_sitter_less::language(),
            highlight_query: [
                tree_sitter_css::HIGHLIGHTS_QUERY,
                tree_sitter_less::HIGHLIGHTS_QUERY,
                // The grammar aliases declaration names to property_name.
                r#"((property_name) @variable (#match? @variable "^@"))"#,
            ]
            .join("\n"),
            servers: CSS_SERVERS,
        },
        LanguageConfig {
            id: "html",
            comment_tokens: None,
            extensions: &["html", "htm"],
            lsp_language_id: "html",
            grammar: tree_sitter_html::LANGUAGE.into(),
            highlight_query: tree_sitter_html::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[ServerDefinition {
                id: "vscode-html-language-server",
                command: "vscode-html-language-server",
                args: &["--stdio"],
            }],
        },
        LanguageConfig {
            id: "vue",
            comment_tokens: None,
            extensions: &["vue"],
            lsp_language_id: "vue",
            grammar: tree_sitter_html::LANGUAGE.into(),
            highlight_query: tree_sitter_html::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "svelte",
            comment_tokens: None,
            extensions: &["svelte"],
            lsp_language_id: "svelte",
            grammar: tree_sitter_html::LANGUAGE.into(),
            highlight_query: tree_sitter_html::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "python",
            comment_tokens: Some(CommentTokens {
                line: "#",
                block_open: "",
                block_close: "",
            }),
            extensions: &["py", "pyi", "pyw"],
            lsp_language_id: "python",
            grammar: tree_sitter_python::LANGUAGE.into(),
            highlight_query: tree_sitter_python::HIGHLIGHTS_QUERY.to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "toml",
            comment_tokens: Some(HASH_COMMENTS),
            extensions: &["toml"],
            lsp_language_id: "toml",
            grammar: tree_sitter_toml_ng::LANGUAGE.into(),
            highlight_query: [
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
                "(boolean) @constant.builtin",
            ]
            .join("\n"),
            servers: &[],
        },
        LanguageConfig {
            id: "yaml",
            comment_tokens: Some(HASH_COMMENTS),
            extensions: &["yaml", "yml"],
            lsp_language_id: "yaml",
            grammar: tree_sitter_yaml::LANGUAGE.into(),
            highlight_query: [
                tree_sitter_yaml::HIGHLIGHTS_QUERY,
                "(boolean_scalar) @constant.builtin",
            ]
            .join("\n"),
            servers: &[],
        },
        LanguageConfig {
            id: "markdown",
            comment_tokens: Some(CommentTokens {
                line: "",
                block_open: "<!--",
                block_close: "-->",
            }),
            extensions: &["md", "markdown"],
            lsp_language_id: "markdown",
            grammar: tree_sitter_md::LANGUAGE.into(),
            highlight_query: include_str!("markdown.scm").to_owned(),
            servers: &[],
        },
        LanguageConfig {
            id: "rust",
            comment_tokens: Some(SCRIPT_COMMENTS),
            extensions: &["rs"],
            lsp_language_id: "rust",
            grammar: tree_sitter_rust::LANGUAGE.into(),
            highlight_query: [
                tree_sitter_rust::HIGHLIGHTS_QUERY,
                // Match the specificity of @constant.builtin so the later pattern wins.
                "[(integer_literal) (float_literal)] @number.literal",
            ]
            .join("\n"),
            servers: &[],
        },
    ]
});

pub fn languages() -> &'static [LanguageConfig] {
    &*LANGUAGES
}

pub fn language_for_path(path: impl AsRef<Path>) -> Option<&'static LanguageConfig> {
    let path = path.as_ref();
    if let Some(dialect) = json_filename_override(path) {
        return languages()
            .iter()
            .find(|language| language.id == dialect.id());
    }
    let extension = path.extension()?.to_str()?;
    if extension == "jsx" {
        return Some(&JSX);
    }
    languages()
        .iter()
        .find(|language| language.extensions.contains(&extension))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonDialect {
    Json,
    Jsonc,
    Json5,
}

impl JsonDialect {
    fn id(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Jsonc => "jsonc",
            Self::Json5 => "json5",
        }
    }
}

// Match the first rule. A directory pattern refers to the immediate parent.
const LEGACY_CONFIG_DIR: &str = ".tempest";
const JSON_FILENAME_OVERRIDES: &[(&str, JsonDialect)] = &[
    (".fogbow/run.json", JsonDialect::Jsonc),
    ("tsconfig.json", JsonDialect::Jsonc),
    ("tsconfig.*.json", JsonDialect::Jsonc),
    ("jsconfig.json", JsonDialect::Jsonc),
    ("jsconfig.*.json", JsonDialect::Jsonc),
    (".babelrc.json", JsonDialect::Json5),
    ("babel.config.json", JsonDialect::Json5),
    (".fogbow/*.json", JsonDialect::Json),
    (".vscode/*.json", JsonDialect::Jsonc),
    (".devcontainer/devcontainer.json", JsonDialect::Jsonc),
    (".devcontainer.json", JsonDialect::Jsonc),
    (".eslintrc.json", JsonDialect::Jsonc),
    (".eslintrc", JsonDialect::Jsonc),
    (".babelrc", JsonDialect::Json5),
    (".prettierrc", JsonDialect::Json),
];

fn json_filename_override(path: &Path) -> Option<JsonDialect> {
    if path
        .extension()
        .is_some_and(|extension| extension != "json")
    {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let parent = path.parent().and_then(Path::file_name).map(|parent| {
        if parent == LEGACY_CONFIG_DIR {
            std::ffi::OsStr::new(".fogbow")
        } else {
            parent
        }
    });
    JSON_FILENAME_OVERRIDES
        .iter()
        .find_map(|&(pattern, dialect)| {
            let basename = if let Some((directory, basename)) = pattern.split_once('/') {
                if parent? != directory {
                    return None;
                }
                basename
            } else {
                pattern
            };
            let matches = if let Some((prefix, suffix)) = basename.split_once('*') {
                name.strip_prefix(prefix)
                    .is_some_and(|rest| rest.ends_with(suffix))
            } else {
                name == basename
            };
            matches.then_some(dialect)
        })
}

/// Select the parser dialect for a path. Resolved user config identities can
/// allow JSONC without changing the path-only registry entry.
pub fn json_dialect(
    path: impl AsRef<Path>,
    config_paths: Option<&CommentConfigPaths>,
) -> Option<JsonDialect> {
    let path = path.as_ref();
    if is_user_config(path, config_paths) {
        return Some(JsonDialect::Jsonc);
    }
    match language_for_path(path)?.id {
        "json" => Some(JsonDialect::Json),
        "jsonc" => Some(JsonDialect::Jsonc),
        "json5" => Some(JsonDialect::Json5),
        _ => None,
    }
}

pub fn is_json_family(id: &str) -> bool {
    matches!(id, "json" | "jsonc" | "json5")
}

pub fn json_needs_probe(path: impl AsRef<Path>) -> bool {
    matches!(
        path.as_ref().file_name().and_then(|name| name.to_str()),
        Some(".eslintrc" | ".prettierrc")
    )
}

/// Ambiguous extensionless configs use JSON only when their first token opens
/// an object or array. Skip leading whitespace, BOMs and C-style comments.
pub fn looks_like_json(text: &str) -> bool {
    looks_like_json_chunks([text])
}

/// Probe a chunked buffer without flattening it or reading past the first token.
pub fn looks_like_json_chunks<'a>(chunks: impl IntoIterator<Item = &'a str>) -> bool {
    let mut chars = chunks.into_iter().flat_map(str::chars);
    while let Some(ch) = chars.next() {
        match ch {
            '{' | '[' => return true,
            ch if ch.is_whitespace() || ch == '\u{feff}' => {}
            '/' => match chars.next() {
                Some('/') => {
                    chars
                        .by_ref()
                        .find(|ch| matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}'));
                }
                Some('*') => {
                    let mut star = false;
                    if !chars.by_ref().any(|ch| {
                        let end = star && ch == '/';
                        star = ch == '*';
                        end
                    }) {
                        return false;
                    }
                }
                _ => return false,
            },
            _ => return false,
        }
    }
    false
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

fn is_user_config(path: &Path, config_paths: Option<&CommentConfigPaths>) -> bool {
    config_paths.is_some_and(|config| config.paths.iter().any(|candidate| candidate == path))
}

/// Comment tokens for the path's language and the two configured user files.
/// Querying a resolved snapshot never accesses the filesystem.
pub fn comment_tokens_for_path(
    path: impl AsRef<Path>,
    config_paths: Option<&CommentConfigPaths>,
) -> Option<CommentTokens> {
    let path = path.as_ref();
    if let Some(tokens) = language_for_path(path).and_then(|language| language.comment_tokens) {
        return Some(tokens);
    }
    is_user_config(path, config_paths).then_some(SCRIPT_COMMENTS)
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

pub mod surround;
pub mod syntax_errors;

pub mod postfix;

pub mod class_shape;

pub mod scope;

pub mod call_sites;

pub mod removal;

pub mod module_refs;

pub mod react;

const CSS_SERVERS: &[ServerDefinition] = &[ServerDefinition {
    id: "vscode-css-language-server",
    command: "vscode-css-language-server",
    args: &["--stdio"],
}];

pub mod class_tokens;
pub mod color;
pub mod css_index;
pub mod web_symbols;

pub mod angular_templates;
pub mod emmet_context;
pub mod html_tags;
pub mod sfc;

pub mod rust_symbols;

#[cfg(any(test, feature = "test-support"))]
pub use parse::parser_bytes_read;

pub mod format_symbols;
pub mod python_symbols;
