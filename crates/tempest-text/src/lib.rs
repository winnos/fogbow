//! UTF-8 byte-indexed text storage and editing, independent of the window toolkit.

mod buffer;
mod commands;
mod history;
mod position;
mod transaction;

pub use buffer::{Buffer, LineEnding, TextError, TextSlice};
pub use commands::{
    EditCommand, MovedSelection, Movement, edit_transaction, move_selection, select_all,
    word_range_at_offset,
};
pub use history::{EditKind, UndoHistory};
pub use position::{BytePoint, Utf16Point};
pub use transaction::{
    AppliedEdit, AppliedTransaction, Change, Selection, SelectionSet, Transaction, TransactionError,
};
