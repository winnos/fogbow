use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) enum Language {
    Code(Code),
    Markdown,
    Container,
}

#[derive(Clone, Copy)]
pub(crate) struct Code {
    pub line_comment: Option<&'static str>,
    pub block_comments: bool,
    pub jsx: bool,
    pub quotes: &'static [u8],
    pub templates: bool,
    pub single_line_quotes: bool,
}

pub(crate) const CSS: Code = Code {
    line_comment: None,
    block_comments: true,
    jsx: false,
    quotes: b"'\"",
    templates: false,
    single_line_quotes: false,
};
pub(crate) const SCSS: Code = Code {
    line_comment: Some("//"),
    ..CSS
};
pub(crate) const JS: Code = Code {
    templates: true,
    single_line_quotes: true,
    ..SCSS
};
const JSX: Code = Code { jsx: true, ..JS };
const JSONC: Code = Code {
    quotes: b"\"",
    ..SCSS
};
const HASH: Code = Code {
    line_comment: Some("#"),
    block_comments: false,
    single_line_quotes: true,
    ..CSS
};

impl Language {
    pub fn for_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.as_encoded_bytes();
        if matches!(name, b"Dockerfile" | b"Makefile") || name.starts_with(b".env") {
            return Some(Self::Code(HASH));
        }
        let extension = path.extension().and_then(|extension| extension.to_str());
        Some(match extension {
            Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts") => Self::Code(JS),
            Some("jsx" | "tsx") => Self::Code(JSX),
            Some("css") => Self::Code(CSS),
            Some("scss" | "less") => Self::Code(SCSS),
            Some("jsonc") => Self::Code(JSONC),
            Some("json") if name.starts_with(b"tsconfig") || name.starts_with(b"jsconfig") => {
                Self::Code(JSONC)
            }
            Some("md" | "mdx") => Self::Markdown,
            Some("yml" | "yaml" | "toml" | "sh" | "bash" | "zsh" | "env") => Self::Code(HASH),
            Some("html" | "vue" | "svelte" | "astro") => Self::Container,
            _ => return None,
        })
    }
}
