#![cfg(unix)]

mod path_map;
#[cfg(test)]
mod script;

pub use path_map::{PathError, PathMap};
