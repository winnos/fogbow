//! Import alias resolution through TypeScript and bundler configuration.

mod bundler;
mod probe;
mod resolve;
mod tsconfig;

pub use resolve::{Resolution, ResolveError, ResolveRequest, Unsupported, Via, resolve};
pub use tsconfig::{CompilerOptions, compiler_options, path_alias_search_terms};

/// Probe a relative module specifier from the importing file's directory.
pub fn probe_relative(importer: &std::path::Path, specifier: &str) -> Option<std::path::PathBuf> {
    use std::path::Component;

    let specifier = std::path::Path::new(specifier);
    match specifier.components().next()? {
        Component::CurDir | Component::ParentDir => {
            let candidate = importer.parent()?.join(specifier);
            let typescript = matches!(
                importer
                    .extension()
                    .and_then(|extension| extension.to_str()),
                Some("ts" | "tsx" | "mts" | "cts")
            );
            if typescript {
                probe::probe_typescript(&candidate)
            } else {
                probe::probe(&candidate)
            }
        }
        _ => None,
    }
}

mod manual;
mod table;

pub use manual::{ManualConfig, manual_config, manual_selection, write_manual_config};
pub use table::{AliasRule, AliasTable, ConfigInput, enumerate, load_table};
pub use table::{PathsOverlay, paths_overlay, reverse_terms};
