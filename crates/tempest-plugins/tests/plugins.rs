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
#[path = "plugins/grants.rs"]
mod grants;
#[path = "plugins/manifest.rs"]
mod manifest;
#[path = "plugins/required.rs"]
mod required;
#[path = "plugins/state.rs"]
mod state;
mod support;
#[cfg(unix)]
#[path = "plugins/teardown.rs"]
mod teardown;
