//! Plugin host core for Tempest.

mod archive;
#[cfg(unix)]
mod host;
mod id;
mod manifest;
#[cfg(unix)]
mod protocol;
mod required;
mod state;
mod store;
mod version;

pub use archive::{ArchiveLimits, InstallError};
#[cfg(unix)]
pub use host::{
    Crash, HostError, HostEvent, HostOptions, Level, PluginHost, PluginState, Refusal,
    RestartPolicy, Timeouts,
};
pub use id::PluginId;
pub use manifest::{
    Capability, Command, Contributes, ContributionKind, Grammar, LanguageServer, MANIFEST_FILE,
    Main, Manifest, ManifestError, Source, Theme,
};
#[cfg(unix)]
pub use protocol::{CAPABILITY_DENIED, PROTOCOL_VERSION};
pub use required::{DisabledReason, Notice, REQUIRED_FILE, RequiredError, suggestions};
pub use store::{DiscoveryError, Enablement, Plugin, Registry, Store, StoreError};
pub use version::Version;
