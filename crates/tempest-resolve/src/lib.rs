//! Import alias resolution through TypeScript and bundler configuration.

mod bundler;
mod probe;
mod resolve;
mod tsconfig;

pub use resolve::{Resolution, ResolveError, ResolveRequest, Unsupported, Via, resolve};
pub use tsconfig::no_implicit_override;
