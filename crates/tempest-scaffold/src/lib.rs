//! Project generation from official templates.

mod catalogue;
#[cfg(unix)]
mod run;
#[cfg(unix)]
mod summary;

pub use catalogue::{Language, Template, TemplateInfo, catalogue};
#[cfg(unix)]
pub use run::{
    Phase, Scaffold, ScaffoldError, ScaffoldEvent, ScaffoldKiller, ScaffoldRequest, start,
};
#[cfg(unix)]
pub use summary::{DebugLaunch, DevRun, Summary};
