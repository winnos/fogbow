//! Import alias resolution through TypeScript and bundler configuration.

mod bundler;
mod probe;
mod resolve;
mod tsconfig;

pub use resolve::{Resolution, ResolveError, ResolveRequest, Unsupported, Via, resolve};
pub use tsconfig::{no_implicit_override, path_alias_search_terms};

/// Probe a relative module specifier from the importing file's directory.
pub fn probe_relative(importer: &std::path::Path, specifier: &str) -> Option<std::path::PathBuf> {
    use std::path::Component;

    let specifier = std::path::Path::new(specifier);
    match specifier.components().next()? {
        Component::CurDir | Component::ParentDir => {
            probe::probe(&importer.parent()?.join(specifier))
        }
        _ => None,
    }
}
