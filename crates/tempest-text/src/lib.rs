//! UTF-8 byte-indexed text storage and editing, independent of the window toolkit.

mod buffer;
mod transaction;

pub use buffer::{Buffer, LineEnding, TextError, TextSlice};
pub use transaction::{
    AppliedEdit, AppliedTransaction, BytePoint, Change, Selection, SelectionSet, Transaction,
    TransactionError,
};
