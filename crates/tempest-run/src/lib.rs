//! Project script discovery and execution for Tempest.

mod config;
mod manager;
#[cfg(unix)]
mod remote;
#[cfg(unix)]
mod run;
mod scripts;

pub use config::{
    Browser, BrowserDebug, CONFIG_PATH, ConfigurationFile, ConfigurationsError, DEFAULT_DEBUG_PORT,
    DebugRequest, RunConfiguration, Target, load_configurations, save_configurations,
};
pub use manager::{
    Detected, PackageManager, YarnFlavor, command_line, detect, detect_package_manager,
};
#[cfg(unix)]
pub use remote::{CommandRequest, RemoteRunError, run_command_on, run_script_on};
#[cfg(unix)]
pub use run::{RunError, RunRequest, run_script, run_script_with_env};
pub use scripts::{Package, Script, discover_scripts};

pub mod typescript;

pub mod install;

mod angular;
pub use angular::{AngularTarget, angular_cli_missing, discover_angular_targets};

mod python;
pub use config::project_relative as configuration_relative_path;
#[cfg(unix)]
pub use python::run_python;
pub use python::valid_module as valid_python_module;
pub use python::{PythonEntry, PythonLauncher, PythonRun};
#[cfg(unix)]
mod cargo;
#[cfg(unix)]
pub use cargo::{CargoPackage, CargoTarget, CargoWorkspace, discover_cargo};
