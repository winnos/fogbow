//! Project generation from official templates.

mod catalogue;
#[cfg(unix)]
mod run;

pub use catalogue::{Language, Template, TemplateInfo, catalogue};
#[cfg(unix)]
pub use run::{
    Phase, Scaffold, ScaffoldError, ScaffoldEvent, ScaffoldKiller, ScaffoldRequest, Summary, start,
};
