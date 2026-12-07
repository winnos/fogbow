#[path = "plugins/archive.rs"]
mod archive;
#[cfg(unix)]
#[path = "plugins/crashes.rs"]
mod crashes;
#[path = "plugins/discovery.rs"]
mod discovery;
#[cfg(unix)]
#[path = "plugins/fake.rs"]
mod fake;
#[cfg(unix)]
#[path = "plugins/gating.rs"]
mod gating;
#[path = "plugins/grants.rs"]
mod grants;
#[path = "plugins/manifest.rs"]
mod manifest;
#[path = "plugins/required.rs"]
mod required;
#[cfg(unix)]
#[path = "plugins/restart.rs"]
mod restart;
#[path = "plugins/state.rs"]
mod state;
mod support;
#[cfg(unix)]
#[path = "plugins/teardown.rs"]
mod teardown;

#[path = "plugins/legacy_config.rs"]
mod legacy_config;
#[path = "plugins/legacy_names.rs"]
mod legacy_names;
