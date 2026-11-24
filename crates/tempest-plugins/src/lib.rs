//! Plugin host core for Tempest.

mod id;
mod manifest;
mod version;

pub use id::PluginId;
pub use manifest::{
    Capability, Command, Contributes, ContributionKind, Grammar, LanguageServer, MANIFEST_FILE,
    Main, Manifest, ManifestError, Source, Theme,
};
pub use version::Version;
