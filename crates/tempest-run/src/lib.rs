//! Project script discovery and execution for Tempest.

mod manager;
mod scripts;

pub use manager::{PackageManager, command_line, detect_package_manager};
pub use scripts::{Package, Script, discover_scripts};
