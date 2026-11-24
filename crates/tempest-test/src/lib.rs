//! Jest and Vitest discovery, execution and result tree for Tempest.

mod detect;

pub use detect::{DetectError, Runner, RunnerKind, detect};
