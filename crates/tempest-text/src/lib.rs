//! UTF-8 byte-indexed text storage and editing, independent of the window toolkit.

mod buffer;
mod commands;
mod history;
pub mod lines;
mod position;
mod search;
mod transaction;

#[cfg(feature = "test-support")]
pub use search::search_calls;

pub use buffer::{Buffer, LineEnding, TextError, TextSlice};
pub use commands::{
    EditCommand, MovedSelection, Movement, Replacement, edit_selections, edit_transaction,
    move_selection, move_selection_with, move_selections, move_selections_with, replace_each,
    select_all, word_range_at_offset, word_range_at_offset_with_humps,
};
pub use history::{EditKind, UndoGroupToken, UndoHistory};
pub use lines::line_transaction_with;
pub use position::{BytePoint, Utf16Point};
pub use search::{
    Matches, ReplaceTemplate, Replacements, SearchError, SearchOptions, SearchQuery, Seek, escape,
    replace_transaction,
};
pub use transaction::{
    AppliedEdit, AppliedTransaction, Change, Selection, SelectionSet, Transaction, TransactionError,
};
