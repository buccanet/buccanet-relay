//! What the repositories share about MongoDB answers.

use mongodb::error::{Error, ErrorKind, WriteFailure};

/// MongoDB's code for a duplicate key.
const DUPLICATE_KEY: i32 = 11000;

/// True when an insert failed because a unique index already holds its key.
pub fn is_duplicate_key(error: &Error) -> bool {
    matches!(error.kind.as_ref(), ErrorKind::Write(WriteFailure::WriteError(write)) if write.code == DUPLICATE_KEY)
}
