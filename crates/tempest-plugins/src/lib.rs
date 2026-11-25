//! Plugin host core for Tempest.

mod archive;
mod id;
mod manifest;
mod required;
mod state;
mod store;
mod version;

pub use archive::{ArchiveLimits, InstallError};
pub use id::PluginId;
pub use manifest::{
    Capability, Command, Contributes, ContributionKind, Grammar, LanguageServer, MANIFEST_FILE,
    Main, Manifest, ManifestError, Source, Theme,
};
pub use required::{DisabledReason, Notice, REQUIRED_FILE, RequiredError, suggestions};
pub use store::{DiscoveryError, Enablement, Plugin, Registry, Store, StoreError};
pub use version::Version;
