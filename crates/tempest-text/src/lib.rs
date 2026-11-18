//! UTF-8 byte-indexed text storage and editing, independent of the window toolkit.

mod buffer;

pub use buffer::{Buffer, LineEnding, TextError, TextSlice};
