//! Command discovery and execution for Tempest's Run Anything feature.

mod catalog;
mod input;

pub use catalog::{Catalog, CatalogScript};
pub use input::{Input, parse};
