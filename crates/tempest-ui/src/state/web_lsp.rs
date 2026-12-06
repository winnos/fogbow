//! Primary web language server routing.
use std::path::Path;
use tempest_lsp::web::ServerKind;

pub(crate) fn primary(path: &Path) -> Option<(ServerKind, &'static str)> {
    let language = tempest_syntax::language_for_path(path)?;
    let kind = match language.id {
        "css" | "scss" | "less" => ServerKind::Css,
        "html" => ServerKind::Html,
        "vue" => ServerKind::Vue,
        "svelte" => ServerKind::Svelte,
        "python" => ServerKind::Python,
        "rust" => ServerKind::Rust,
        _ => return None,
    };
    Some((kind, language.lsp_language_id))
}
