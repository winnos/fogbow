//! Project script discovery and execution for Tempest.

mod manager;
#[cfg(unix)]
mod run;
mod scripts;

pub use manager::{PackageManager, command_line, detect_package_manager};
#[cfg(unix)]
pub use run::{RunError, RunRequest, run_script};
pub use scripts::{Package, Script, discover_scripts};
