//! UTF-8 byte-indexed text storage and editing, independent of the window toolkit.

mod buffer;
mod history;
mod position;
mod transaction;

pub use buffer::{Buffer, LineEnding, TextError, TextSlice};
pub use history::{EditKind, UndoHistory};
pub use position::{BytePoint, Utf16Point};
pub use transaction::{
    AppliedEdit, AppliedTransaction, Change, Selection, SelectionSet, Transaction, TransactionError,
};
